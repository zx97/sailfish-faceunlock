//! MobileFaceNet embedding (InsightFace `w600k_mbf.onnx`), run by tract.
//!
//! The network takes the aligned 112x112 crop and returns a 512-d ArcFace
//! embedding. Embeddings are L2-normalised so matching is a dot product.

use crate::align::aligned_blob_112;
use crate::image::RgbImage;
use crate::tensor::Runnable;
use std::path::Path;
use tract_onnx::prelude::*;

pub const EMBEDDING_SIZE: usize = 512;

pub struct MobileFaceNet {
    model: Runnable,
}

impl MobileFaceNet {
    pub fn load(path: &Path) -> TractResult<Self> {
        let model = tract_onnx::onnx()
            .model_for_path(path)?
            .with_input_fact(0, f32::fact([1, 3, 112, 112]).into())?
            .into_optimized()?
            .into_runnable()?;
        Ok(Self { model })
    }

    /// Embed a face given its five landmarks in `img`.
    pub fn embed(&mut self, img: &RgbImage, kps: &[[f32; 2]; 5]) -> TractResult<Vec<f32>> {
        let blob = aligned_blob_112(img, kps);
        self.embed_blob(&blob)
    }

    /// Embed from a pre-built 112x112 NCHW blob.
    pub fn embed_blob(&mut self, blob: &[f32]) -> TractResult<Vec<f32>> {
        let input: Tensor = tract_ndarray::Array4::from_shape_vec((1, 3, 112, 112), blob.to_vec())?
            .into();
        let out = self.model.run(tvec!(input.into()))?;
        let view = out[0].to_array_view::<f32>()?;
        let mut emb: Vec<f32> = view.iter().copied().collect();
        if emb.len() != EMBEDDING_SIZE {
            return Err(anyhow::anyhow!(
                "MobileFaceNet: expected {EMBEDDING_SIZE} values, got {}",
                emb.len()
            ));
        }
        l2_normalize(&mut emb);
        Ok(emb)
    }
}

pub fn l2_normalize(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 1e-9 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

/// Cosine similarity of two L2-normalised vectors.
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() {
        return -1.0;
    }
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_and_cosine() {
        let mut a = vec![3.0, 4.0];
        l2_normalize(&mut a);
        assert!((a[0] - 0.6).abs() < 1e-6);
        assert!((a[1] - 0.8).abs() < 1e-6);
        assert!((cosine(&a, &a) - 1.0).abs() < 1e-6);
        let b = vec![-0.8, 0.6];
        assert!(cosine(&a, &b).abs() < 1e-6);
    }
}
