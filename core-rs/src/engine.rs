//! The face engine: detector + embedder tied together with the store.

use crate::detect::{Detection, Scrfd};
use crate::embed::MobileFaceNet;
use crate::image::RgbImage;
use crate::store::{Match, Store};
use crate::tensor::Error;
use std::path::Path;

/// A detected face together with its embedding.
#[derive(Clone, Debug)]
pub struct Analyzed {
    pub detection: Detection,
    pub embedding: Vec<f32>,
}

pub struct FaceEngine {
    detector: Scrfd,
    embedder: MobileFaceNet,
}

impl FaceEngine {
    pub fn new(det_model: &Path, emb_model: &Path) -> Result<Self, Error> {
        let detector = Scrfd::load(det_model)?;
        let embedder = MobileFaceNet::load(emb_model)?;
        Ok(Self { detector, embedder })
    }

    pub fn set_detection_thresholds(&mut self, score: f32, nms: f32) {
        self.detector.set_thresholds(score, nms);
    }

    pub fn detect(&mut self, img: &RgbImage) -> Result<Vec<Detection>, Error> {
        Ok(self.detector.detect(img)?)
    }

    /// Detect every face and embed each one.
    pub fn analyze(&mut self, img: &RgbImage) -> Result<Vec<Analyzed>, Error> {
        let faces = self.detector.detect(img)?;
        let mut out = Vec::with_capacity(faces.len());
        for detection in faces {
            let embedding = self.embedder.embed(img, &detection.kps)?;
            out.push(Analyzed { detection, embedding });
        }
        Ok(out)
    }

    /// The face closest to the camera (largest box) with its embedding.
    pub fn analyze_largest(&mut self, img: &RgbImage) -> Result<Option<Analyzed>, Error> {
        let faces = self.detector.detect(img)?;
        let Some(best) = faces.into_iter().max_by(|a, b| {
            a.area().partial_cmp(&b.area()).unwrap_or(std::cmp::Ordering::Equal)
        }) else {
            return Ok(None);
        };
        let embedding = self.embedder.embed(img, &best.kps)?;
        Ok(Some(Analyzed { detection: best, embedding }))
    }
}

/// Match the largest face of a frame against the store.
pub fn identify_frame(
    engine: &mut FaceEngine,
    store: &Store,
    img: &RgbImage,
) -> Result<Option<(Match, Detection)>, Error> {
    let Some(face) = engine.analyze_largest(img)? else {
        return Ok(None);
    };
    Ok(store
        .identify(&face.embedding)
        .map(|m| (m, face.detection)))
}
