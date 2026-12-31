//! SCRFD-500M face detector (InsightFace `det_500m.onnx`), run by tract.
//!
//! The model has nine outputs: scores, box distances and 5 keypoints for each
//! of the strides 8, 16 and 32, two anchors per cell. The scores already come
//! out of a Sigmoid op. Decoding, scaling and non-maximum suppression are done
//! here; the grid maths follows the reference `anchor_centers` /
//! `distance2bbox` / `distance2kps` of InsightFace.
//!
//! The upstream model is exported for a dynamic input shape and uses `Resize`
//! upsamples that tract 0.21 mishandles. `load` therefore reads the upstream
//! file, patches those two nodes in memory (see `onnx_patch`) and pins the
//! input to 640x640; frames are letterboxed into that square.

use crate::image::{rgb_to_blob_nchw, RgbImage};
use crate::tensor::Runnable;
use std::path::Path;
use tract_onnx::prelude::*;

/// Input side expected by the exported model.
pub const INPUT_SIZE: usize = 640;

/// One detected face, coordinates in the source image.
#[derive(Clone, Debug)]
pub struct Detection {
    /// x1, y1, x2, y2
    pub bbox: [f32; 4],
    pub score: f32,
    /// Five landmarks: two eyes, nose tip, two mouth corners.
    pub kps: [[f32; 2]; 5],
}

impl Detection {
    pub fn width(&self) -> f32 {
        (self.bbox[2] - self.bbox[0]).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.bbox[3] - self.bbox[1]).max(0.0)
    }

    pub fn area(&self) -> f32 {
        self.width() * self.height()
    }
}

pub struct Scrfd {
    model: Runnable,
    score_threshold: f32,
    nms_threshold: f32,
}

const STRIDES: [usize; 3] = [8, 16, 32];
const ANCHORS: usize = 2;

impl Scrfd {
    pub fn load(path: &Path) -> TractResult<Self> {
        let raw = std::fs::read(path)?;
        let patched = match crate::onnx_patch::patch_scrfd(&raw) {
            Ok(bytes) => {
                eprintln!("faceunlock: patched the SCRFD Resize nodes in memory");
                bytes
            }
            Err(_) => raw,
        };
        let mut reader: &[u8] = &patched;
        let model = tract_onnx::onnx()
            .model_for_read(&mut reader)?
            .with_input_fact(0, f32::fact([1, 3, INPUT_SIZE, INPUT_SIZE]).into())?
            .into_optimized()?
            .into_runnable()?;
        Ok(Self { model, score_threshold: 0.5, nms_threshold: 0.4 })
    }

    pub fn set_thresholds(&mut self, score: f32, nms: f32) {
        self.score_threshold = score;
        self.nms_threshold = nms;
    }

    pub fn detect(&mut self, img: &RgbImage) -> TractResult<Vec<Detection>> {
        if img.width == 0 || img.height == 0 {
            return Ok(Vec::new());
        }
        let (canvas, geo) = letterbox(img, INPUT_SIZE);
        // InsightFace: blobFromImage(img, 1/128, size, (127.5,)*3, swapRB=True)
        let blob = rgb_to_blob_nchw(&canvas, 127.5, 128.0);
        let input: Tensor =
            tract_ndarray::Array4::from_shape_vec((1, 3, INPUT_SIZE, INPUT_SIZE), blob)?.into();
        let outputs = self.model.run(tvec!(input.into()))?;
        if outputs.len() != 9 {
            return Err(anyhow::anyhow!("SCRFD: expected 9 outputs, got {}", outputs.len()));
        }

        let mut all: Vec<Detection> = Vec::new();
        for (s, &stride) in STRIDES.iter().enumerate() {
            let scores = outputs[s].to_array_view::<f32>()?;
            let boxes = outputs[3 + s].to_array_view::<f32>()?;
            let kps = outputs[6 + s].to_array_view::<f32>()?;
            let fw = INPUT_SIZE / stride;
            let fh = INPUT_SIZE / stride;
            let cells = fw * fh;
            let n = cells * ANCHORS;
            if scores.len() < n || boxes.len() < n * 4 || kps.len() < n * 10 {
                return Err(anyhow::anyhow!("SCRFD: short output for stride {stride}"));
            }
            let s = stride as f32;
            for i in 0..n {
                let score = scores[[i, 0]];
                if score < self.score_threshold {
                    continue;
                }
                // Anchor centres: the bare grid, interleaved per anchor
                // (InsightFace stacks num_anchors copies on axis 1).
                let cell = i / ANCHORS;
                let cx = (cell % fw) as f32 * s;
                let cy = (cell / fw) as f32 * s;
                let l = boxes[[i, 0]] * s;
                let t = boxes[[i, 1]] * s;
                let r = boxes[[i, 2]] * s;
                let b = boxes[[i, 3]] * s;
                let bbox = [
                    geo.to_image_x(cx - l),
                    geo.to_image_y(cy - t),
                    geo.to_image_x(cx + r),
                    geo.to_image_y(cy + b),
                ];
                let mut landmarks = [[0f32; 2]; 5];
                for (k, lm) in landmarks.iter_mut().enumerate() {
                    lm[0] = geo.to_image_x(cx + kps[[i, k * 2]] * s);
                    lm[1] = geo.to_image_y(cy + kps[[i, k * 2 + 1]] * s);
                }
                all.push(Detection { bbox, score, kps: landmarks });
            }
        }
        Ok(nms(all, self.nms_threshold))
    }
}

/// Where the letterboxed frame sits inside the square model input.
#[derive(Clone, Copy, Debug)]
struct Letterbox {
    scale: f32,
    off_x: f32,
    off_y: f32,
}

impl Letterbox {
    fn to_image_x(&self, x: f32) -> f32 {
        (x - self.off_x) / self.scale
    }
    fn to_image_y(&self, y: f32) -> f32 {
        (y - self.off_y) / self.scale
    }
}

/// Scale `img` to fit `size`x`size` keeping its aspect ratio, pad with black,
/// and return the square canvas plus the mapping back to image coordinates.
fn letterbox(img: &RgbImage, size: usize) -> (RgbImage, Letterbox) {
    let scale = (size as f32 / img.width as f32).min(size as f32 / img.height as f32);
    let new_w = ((img.width as f32 * scale).round() as usize).clamp(1, size);
    let new_h = ((img.height as f32 * scale).round() as usize).clamp(1, size);
    let off_x = (size - new_w) / 2;
    let off_y = (size - new_h) / 2;
    let resized = img.resize_bilinear(new_w, new_h);
    let mut canvas = RgbImage::new(size, size);
    for y in 0..new_h {
        let src = y * new_w * 3;
        let dst = ((y + off_y) * size + off_x) * 3;
        canvas.data[dst..dst + new_w * 3].copy_from_slice(&resized.data[src..src + new_w * 3]);
    }
    (canvas, Letterbox { scale, off_x: off_x as f32, off_y: off_y as f32 })
}

fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let x1 = a[0].max(b[0]);
    let y1 = a[1].max(b[1]);
    let x2 = a[2].min(b[2]);
    let y2 = a[3].min(b[3]);
    let inter = (x2 - x1).max(0.0) * (y2 - y1).max(0.0);
    let area_a = (a[2] - a[0]).max(0.0) * (a[3] - a[1]).max(0.0);
    let area_b = (b[2] - b[0]).max(0.0) * (b[3] - b[1]).max(0.0);
    let union = area_a + area_b - inter;
    if union <= 0.0 {
        0.0
    } else {
        inter / union
    }
}

fn nms(mut dets: Vec<Detection>, threshold: f32) -> Vec<Detection> {
    dets.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    let mut kept: Vec<Detection> = Vec::new();
    'outer: for d in dets {
        for k in &kept {
            if iou(&d.bbox, &k.bbox) > threshold {
                continue 'outer;
            }
        }
        kept.push(d);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nms_keeps_the_best_of_overlapping_boxes() {
        let mk = |x: f32, score: f32| Detection {
            bbox: [x, 0.0, x + 100.0, 100.0],
            score,
            kps: [[0.0; 2]; 5],
        };
        let out = nms(vec![mk(0.0, 0.9), mk(5.0, 0.8), mk(300.0, 0.7)], 0.4);
        assert_eq!(out.len(), 2);
        assert!((out[0].score - 0.9).abs() < 1e-6);
    }

    #[test]
    fn letterbox_preserves_aspect_and_maps_back() {
        let img = RgbImage::new(640, 480);
        let (canvas, geo) = letterbox(&img, 640);
        assert_eq!(canvas.width, 640);
        assert!((geo.scale - 1.0).abs() < 1e-6);
        assert_eq!(geo.off_x, 0.0);
        assert_eq!(geo.off_y, 80.0);
        assert!((geo.to_image_y(80.0) - 0.0).abs() < 1e-6);
        assert!((geo.to_image_y(560.0) - 480.0).abs() < 1e-6);
        // 1280x720 -> scale 0.5, centred
        let img = RgbImage::new(1280, 720);
        let (_, geo) = letterbox(&img, 640);
        assert!((geo.scale - 0.5).abs() < 1e-6);
        assert_eq!(geo.off_x, 0.0);
        assert_eq!(geo.off_y, 140.0);
        assert!((geo.to_image_x(320.0) - 640.0).abs() < 1e-3);
        assert!((geo.to_image_y(140.0)).abs() < 1e-3);
    }
}
