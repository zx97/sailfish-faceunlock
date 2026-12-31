//! Integration checks against the upstream ONNX models in `models/`
//! (fetch them with scripts/fetch-models.sh; the detector is patched in
//! memory at load time, see core-rs/src/onnx_patch.rs).
//!
//! Face photographs are not part of the repository. Set these variables to
//! PPM (P6) files to run the similarity checks:
//!
//!   FACEUNLOCK_SAME_A, FACEUNLOCK_SAME_B  two photos of the same person
//!   FACEUNLOCK_OTHER                  a photo of someone else
//!
//! Without them the tests only check that the models load and that a blank
//! frame yields no detection.

use faceunlock_core::{embed::cosine, FaceEngine, RgbImage};
use std::path::{Path, PathBuf};

fn model_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("models")
}

fn engine() -> Option<FaceEngine> {
    let dir = model_dir();
    let det = dir.join("det_500m.onnx");
    let emb = dir.join("w600k_mbf.onnx");
    if !det.exists() || !emb.exists() {
        eprintln!("skipped: no models in {} (scripts/fetch-models.sh)", dir.display());
        return None;
    }
    Some(FaceEngine::new(&det, &emb).expect("models load"))
}

fn ppm(path: &str) -> RgbImage {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    RgbImage::from_ppm(&bytes).unwrap_or_else(|| panic!("{path}: not a P6 PPM"))
}

#[test]
fn models_load_and_blank_frame_has_no_face() {
    let Some(mut engine) = engine() else { return };
    let blank = RgbImage::new(640, 480);
    let faces = engine.analyze(&blank).expect("blank frame analyzes");
    assert!(faces.is_empty(), "a black frame must not contain a face");
}

#[test]
fn same_person_scores_high_other_scores_low() {
    let (Ok(a), Ok(b), Ok(other)) = (
        std::env::var("FACEUNLOCK_SAME_A"),
        std::env::var("FACEUNLOCK_SAME_B"),
        std::env::var("FACEUNLOCK_OTHER"),
    ) else {
        eprintln!("skipped: set FACEUNLOCK_SAME_A, FACEUNLOCK_SAME_B and FACEUNLOCK_OTHER to PPM files");
        return;
    };
    let Some(mut engine) = engine() else { return };
    let face_a = engine.analyze_largest(&ppm(&a)).unwrap().expect("face in A");
    let face_b = engine.analyze_largest(&ppm(&b)).unwrap().expect("face in B");
    let face_o = engine.analyze_largest(&ppm(&other)).unwrap().expect("face in other");
    let same = cosine(&face_a.embedding, &face_b.embedding);
    let diff = cosine(&face_a.embedding, &face_o.embedding);
    eprintln!("same={same:.3} diff={diff:.3}");
    assert!(same > 0.6, "same person cosine {same} too low");
    assert!(diff < 0.3, "different person cosine {diff} too high");
}
