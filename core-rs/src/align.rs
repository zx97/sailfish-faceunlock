//! Face alignment: the similarity transform that maps the five detected
//! landmarks onto the 112x112 ArcFace template, and the bilinear warp.
//!
//! The template is the one InsightFace uses (`arcface_dst`), and the warp
//! samples the source image at sub-pixel positions so the embedding sees the
//! same geometry as during model training.

use crate::image::RgbImage;

/// ArcFace reference landmarks for a 112x112 crop.
pub const ARCFACE_TEMPLATE: [[f32; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

/// Affine 2x3 matrix mapping template pixels to source-image pixels.
pub type Affine = [[f32; 3]; 2];

/// Least-squares similarity transform (`dst` -> `src`), Umeyama's method with
/// the scale term kept: a face photographed from further away must still fill
/// the template.
pub fn similarity_transform(src: &[[f32; 2]; 5], dst: &[[f32; 2]; 5]) -> Affine {
    let n = 5.0f32;
    let mut src_mean = [0f32; 2];
    let mut dst_mean = [0f32; 2];
    for i in 0..5 {
        src_mean[0] += src[i][0] / n;
        src_mean[1] += src[i][1] / n;
        dst_mean[0] += dst[i][0] / n;
        dst_mean[1] += dst[i][1] / n;
    }
    let mut src_var = 0f32;
    let mut cov = [[0f32; 2]; 2];
    for i in 0..5 {
        let s = [src[i][0] - src_mean[0], src[i][1] - src_mean[1]];
        let d = [dst[i][0] - dst_mean[0], dst[i][1] - dst_mean[1]];
        src_var += (s[0] * s[0] + s[1] * s[1]) / n;
        cov[0][0] += d[0] * s[0] / n;
        cov[0][1] += d[0] * s[1] / n;
        cov[1][0] += d[1] * s[0] / n;
        cov[1][1] += d[1] * s[1] / n;
    }
    // 2D similarity: the rotation is a complex ratio, no SVD needed.
    // cov = R * scale in complex form: (a + bi) = (cov00 + cov11) + i(cov10 - cov01)
    let a = cov[0][0] + cov[1][1];
    let b = cov[1][0] - cov[0][1];
    let denom = src_var.max(1e-6);
    let scale = (a * a + b * b).sqrt() / denom;
    // Recover the rotation from cov * scale. If src_var vanished (all points
    // identical) the face is unusable; the caller checks for that.
    let (sin, cos) = if (a * a + b * b).sqrt() > 1e-6 {
        (b / (a * a + b * b).sqrt(), a / (a * a + b * b).sqrt())
    } else {
        (0.0, 1.0)
    };
    let r00 = cos * scale;
    let r01 = -sin * scale;
    let r10 = sin * scale;
    let r11 = cos * scale;
    let tx = dst_mean[0] - (r00 * src_mean[0] + r01 * src_mean[1]);
    let ty = dst_mean[1] - (r10 * src_mean[0] + r11 * src_mean[1]);
    [[r00, r01, tx], [r10, r11, ty]]
}

/// Warp `img` into a `size`x`size` crop, sampling bilinearly. `m` maps crop
/// coordinates to source coordinates.
pub fn warp_affine(img: &RgbImage, m: &Affine, size: usize) -> Vec<[f32; 3]> {
    let mut out = vec![[0f32; 3]; size * size];
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32;
            let fy = y as f32;
            let sx = m[0][0] * fx + m[0][1] * fy + m[0][2];
            let sy = m[1][0] * fx + m[1][1] * fy + m[1][2];
            out[y * size + x] = bilinear(img, sx, sy);
        }
    }
    out
}

fn bilinear(img: &RgbImage, x: f32, y: f32) -> [f32; 3] {
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let wx = x - x0 as f32;
    let wy = y - y0 as f32;
    let p00 = img.pixel(x0, y0);
    let p01 = img.pixel(x0 + 1, y0);
    let p10 = img.pixel(x0, y0 + 1);
    let p11 = img.pixel(x0 + 1, y0 + 1);
    let mut out = [0f32; 3];
    for c in 0..3 {
        let top = p00[c] + (p01[c] - p00[c]) * wx;
        let bottom = p10[c] + (p11[c] - p10[c]) * wx;
        out[c] = top + (bottom - top) * wy;
    }
    out
}

/// Align a face for the embedding model: returns the 112x112 crop as an NCHW
/// float blob normalised like InsightFace (`(pixel - 127.5) / 127.5`, RGB).
pub fn aligned_blob_112(img: &RgbImage, kps: &[[f32; 2]; 5]) -> Vec<f32> {
    // Warping inverse-maps every template pixel into the source image, so the
    // transform goes from the template landmarks to the detected landmarks.
    let m = similarity_transform(&ARCFACE_TEMPLATE, kps);
    let pixels = warp_affine(img, &m, 112);
    let plane = 112 * 112;
    let mut blob = vec![0f32; plane * 3];
    for (i, p) in pixels.iter().enumerate() {
        blob[i] = (p[0] - 127.5) / 127.5;
        blob[plane + i] = (p[1] - 127.5) / 127.5;
        blob[2 * plane + i] = (p[2] - 127.5) / 127.5;
    }
    blob
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_maps_onto_itself() {
        let m = similarity_transform(&ARCFACE_TEMPLATE, &ARCFACE_TEMPLATE);
        assert!((m[0][0] - 1.0).abs() < 1e-4);
        assert!(m[0][1].abs() < 1e-4);
        assert!(m[1][0].abs() < 1e-4);
        assert!((m[1][1] - 1.0).abs() < 1e-4);
        assert!(m[0][2].abs() < 1e-3);
        assert!(m[1][2].abs() < 1e-3);
    }

    #[test]
    fn translation_and_scale_are_recovered() {
        let mut src = ARCFACE_TEMPLATE;
        for p in &mut src {
            p[0] = p[0] * 2.0 + 50.0;
            p[1] = p[1] * 2.0 + 30.0;
        }
        // src = 2*template + (50, 30)  =>  template = (src - (50,30)) / 2
        let m = similarity_transform(&src, &ARCFACE_TEMPLATE);
        assert!((m[0][0] - 0.5).abs() < 1e-4, "{m:?}");
        assert!((m[1][1] - 0.5).abs() < 1e-4, "{m:?}");
        assert!((m[0][2] + 25.0).abs() < 1e-3, "{m:?}");
        assert!((m[1][2] + 15.0).abs() < 1e-3, "{m:?}");
    }

    #[test]
    fn warp_identity_copies_pixels() {
        let mut img = RgbImage::new(112, 112);
        for (i, px) in img.data.iter_mut().enumerate() {
            *px = (i % 251) as u8;
        }
        let m = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let out = warp_affine(&img, &m, 112);
        let p = img.pixel(37, 91);
        assert_eq!(out[91 * 112 + 37], p);
    }
}
