//! sailfish-faceunlock core: face detection (SCRFD-500M), alignment, ArcFace
//! embedding (MobileFaceNet `w600k_mbf`) and a template store.
//!
//! No Qt, no D-Bus, no GStreamer: the daemon (`faced`) adds those. Everything
//! here is testable on the host with PPM images.

pub mod align;
pub mod detect;
pub mod embed;
pub mod engine;
pub mod image;
pub mod onnx_patch;
pub mod store;
pub mod tensor;

pub use detect::Detection;
pub use embed::EMBEDDING_SIZE;
pub use engine::{FaceEngine, Analyzed};
pub use image::RgbImage;
pub use store::{Match, Store};
