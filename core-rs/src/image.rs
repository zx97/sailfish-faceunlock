//! Pixel containers and the colour conversions the engine needs.
//!
//! The camera delivers NV21 frames, tests use PPM files, the detector wants
//! NCHW float blobs. Everything in between is plain RGB8.

/// Row-major RGB888 image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RgbImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl RgbImage {
    pub fn new(width: usize, height: usize) -> Self {
        Self { width, height, data: vec![0; width * height * 3] }
    }

    /// Decode a binary PPM (P6) payload, maxval 255.
    pub fn from_ppm(bytes: &[u8]) -> Option<Self> {
        let mut fields = Vec::new();
        let mut pos = 0usize;
        while fields.len() < 4 {
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos < bytes.len() && bytes[pos] == b'#' {
                while pos < bytes.len() && bytes[pos] != b'\n' {
                    pos += 1;
                }
                continue;
            }
            let start = pos;
            while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if start == pos {
                return None;
            }
            fields.push(std::str::from_utf8(&bytes[start..pos]).ok()?);
        }
        if fields[0] != "P6" {
            return None;
        }
        let width: usize = fields[1].parse().ok()?;
        let height: usize = fields[2].parse().ok()?;
        if fields[3] != "255" {
            return None;
        }
        // One whitespace byte separates the header from the raster.
        pos += 1;
        let len = width.checked_mul(height)?.checked_mul(3)?;
        let data = bytes.get(pos..pos + len)?.to_vec();
        Some(Self { width, height, data })
    }

    pub fn to_ppm(&self) -> Vec<u8> {
        let mut out = format!("P6\n{} {}\n255\n", self.width, self.height).into_bytes();
        out.extend_from_slice(&self.data);
        out
    }

    /// Convert a camera NV21 buffer (full-resolution Y plane followed by
    /// interleaved V,U samples) to RGB using the BT.601 limited-range matrix
    /// that Android camera HALs produce.
    pub fn from_nv21(yuv: &[u8], width: usize, height: usize) -> Self {
        let mut img = Self::new(width, height);
        if width == 0 || height == 0 || yuv.len() < width * height * 3 / 2 {
            return img;
        }
        let y_plane = &yuv[..width * height];
        let vu = &yuv[width * height..];
        for row in 0..height {
            for col in 0..width {
                let y = y_plane[row * width + col] as i32;
                let (v, u) = {
                    let idx = ((row >> 1) * (width >> 1) + (col >> 1)) * 2;
                    (vu[idx] as i32, vu[idx + 1] as i32)
                };
                let c = y - 16;
                let d = u - 128;
                let e = v - 128;
                let r = clamp_u8((298 * c + 409 * e + 128) >> 8);
                let g = clamp_u8((298 * c - 100 * d - 208 * e + 128) >> 8);
                let b = clamp_u8((298 * c + 516 * d + 128) >> 8);
                let o = (row * width + col) * 3;
                img.data[o] = r;
                img.data[o + 1] = g;
                img.data[o + 2] = b;
            }
        }
        img
    }

    /// Bilinear resize. Good enough for the 640x480 -> 480x384 detector step.
    pub fn resize_bilinear(&self, new_w: usize, new_h: usize) -> Self {
        let mut out = Self::new(new_w, new_h);
        if self.width == 0 || self.height == 0 || new_w == 0 || new_h == 0 {
            return out;
        }
        let sx = self.width as f32 / new_w as f32;
        let sy = self.height as f32 / new_h as f32;
        for y in 0..new_h {
            let fy = (y as f32 + 0.5) * sy - 0.5;
            let y0 = fy.floor().max(0.0) as usize;
            let y1 = (y0 + 1).min(self.height - 1);
            let wy = (fy - y0 as f32).clamp(0.0, 1.0);
            for x in 0..new_w {
                let fx = (x as f32 + 0.5) * sx - 0.5;
                let x0 = fx.floor().max(0.0) as usize;
                let x1 = (x0 + 1).min(self.width - 1);
                let wx = (fx - x0 as f32).clamp(0.0, 1.0);
                for ch in 0..3 {
                    let p00 = self.data[(y0 * self.width + x0) * 3 + ch] as f32;
                    let p01 = self.data[(y0 * self.width + x1) * 3 + ch] as f32;
                    let p10 = self.data[(y1 * self.width + x0) * 3 + ch] as f32;
                    let p11 = self.data[(y1 * self.width + x1) * 3 + ch] as f32;
                    let top = p00 + (p01 - p00) * wx;
                    let bottom = p10 + (p11 - p10) * wx;
                    out.data[(y * new_w + x) * 3 + ch] =
                        (top + (bottom - top) * wy).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        out
    }

    /// Mean BT.601 luma (0..255) inside `bbox`, clipped to the image. Every
    /// second pixel is enough to judge exposure.
    pub fn mean_luma(&self, bbox: &[f32; 4]) -> f32 {
        if self.width == 0 || self.height == 0 {
            return 0.0;
        }
        let x1 = bbox[0].floor().clamp(0.0, (self.width - 1) as f32) as usize;
        let y1 = bbox[1].floor().clamp(0.0, (self.height - 1) as f32) as usize;
        let x2 = bbox[2].ceil().clamp(0.0, self.width as f32) as usize;
        let y2 = bbox[3].ceil().clamp(0.0, self.height as f32) as usize;
        let (mut sum, mut count) = (0.0f32, 0usize);
        let mut y = y1;
        while y < y2 {
            let mut x = x1;
            while x < x2 {
                let o = (y * self.width + x) * 3;
                let r = self.data[o] as f32;
                let g = self.data[o + 1] as f32;
                let b = self.data[o + 2] as f32;
                sum += 0.299 * r + 0.587 * g + 0.114 * b;
                count += 1;
                x += 2;
            }
            y += 2;
        }
        if count == 0 {
            0.0
        } else {
            sum / count as f32
        }
    }

    /// Sample one pixel as float RGB, clamping out-of-range coordinates.
    pub fn pixel(&self, x: i32, y: i32) -> [f32; 3] {
        let x = x.clamp(0, self.width as i32 - 1) as usize;
        let y = y.clamp(0, self.height as i32 - 1) as usize;
        let o = (y * self.width + x) * 3;
        [self.data[o] as f32, self.data[o + 1] as f32, self.data[o + 2] as f32]
    }
}

fn clamp_u8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// Build the NCHW float blob `(pixel - mean) / scale` in RGB channel order, the
/// layout InsightFace models expect.
pub fn rgb_to_blob_nchw(img: &RgbImage, mean: f32, scale: f32) -> Vec<f32> {
    let plane = img.width * img.height;
    let mut out = vec![0f32; plane * 3];
    for i in 0..plane {
        let o = i * 3;
        out[i] = (img.data[o] as f32 - mean) / scale;
        out[plane + i] = (img.data[o + 1] as f32 - mean) / scale;
        out[2 * plane + i] = (img.data[o + 2] as f32 - mean) / scale;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv21_black_and_white() {
        // 2x2 black: Y=16, VU=128
        let yuv = [16u8, 16, 16, 16, 128, 128];
        let img = RgbImage::from_nv21(&yuv, 2, 2);
        assert_eq!(&img.data[..3], &[0, 0, 0]);
        // 2x2 white: Y=235
        let yuv = [235u8, 235, 235, 235, 128, 128];
        let img = RgbImage::from_nv21(&yuv, 2, 2);
        assert_eq!(&img.data[..3], &[255, 255, 255]);
    }

    #[test]
    fn ppm_roundtrip() {
        let img = RgbImage { width: 2, height: 1, data: vec![10, 20, 30, 40, 50, 60] };
        let ppm = img.to_ppm();
        assert_eq!(RgbImage::from_ppm(&ppm).unwrap(), img);
    }

    #[test]
    fn resize_keeps_constant_colour() {
        let img = RgbImage { width: 4, height: 4, data: vec![7; 4 * 4 * 3] };
        let small = img.resize_bilinear(2, 2);
        assert!(small.data.iter().all(|&v| v == 7));
    }

    #[test]
    fn blob_layout_is_planar_rgb() {
        let img = RgbImage { width: 1, height: 1, data: vec![255, 0, 128] };
        let blob = rgb_to_blob_nchw(&img, 127.5, 127.5);
        assert!((blob[0] - 1.0).abs() < 1e-6);
        assert!((blob[1] + 1.0).abs() < 1e-6);
        assert!((blob[2] - (0.5 / 127.5)).abs() < 1e-5);
    }
}
