//! Daemon settings: defaults, `/etc/sailfish-faceunlock.conf`, command line.

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct Config {
    /// Camera index for `droidcamsrc` (0 back, 1 front on the Jolla Phone).
    pub camera_device: i32,
    /// Viewfinder resolution requested from the HAL.
    pub width: usize,
    pub height: usize,
    /// Directory holding the two ONNX models.
    pub model_dir: PathBuf,
    /// Biometric template store (root-only, mode 0600).
    pub store_path: PathBuf,
    /// Cosine similarity threshold; 0 keeps the value stored in the store file.
    pub threshold: f32,
    /// Number of face samples averaged into one template at enrolment.
    pub enroll_samples: usize,
    /// How long an Identify/Enroll request stays active without success
    /// before the daemon reports Failed. 0 means "until Abort".
    pub identify_timeout_secs: u64,
    pub enroll_timeout_secs: u64,
    /// Detector score threshold.
    pub detection_score: f32,
    /// Minimum face width (pixels in the camera frame) accepted.
    pub min_face_px: usize,
    /// Test hook: read a PPM file instead of the camera (`--fake-camera`).
    pub fake_camera: Option<PathBuf>,
    /// Only process camera frames while the display is on (asked to MCE).
    pub display_gate: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            camera_device: 1,
            width: 640,
            height: 480,
            model_dir: PathBuf::from("/var/lib/sailfish-faceunlock/models"),
            store_path: PathBuf::from("/var/lib/sailfish-faceunlock/faces.json"),
            threshold: 0.0,
            enroll_samples: 5,
            identify_timeout_secs: 25,
            enroll_timeout_secs: 40,
            detection_score: 0.6,
            min_face_px: 70,
            fake_camera: None,
            display_gate: true,
        }
    }
}

impl Config {
    pub fn det_model(&self) -> PathBuf {
        crate::models::detector_path(&self.model_dir)
    }

    pub fn emb_model(&self) -> PathBuf {
        crate::models::embedder_path(&self.model_dir)
    }

    /// Read `key = value` pairs, ignoring blanks and `#` comments.
    pub fn apply_file(&mut self, path: &std::path::Path) {
        let Ok(text) = std::fs::read_to_string(path) else {
            return;
        };
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            match key {
                "camera_device" => self.camera_device = value.parse().unwrap_or(self.camera_device),
                "width" => self.width = value.parse().unwrap_or(self.width),
                "height" => self.height = value.parse().unwrap_or(self.height),
                "model_dir" => self.model_dir = PathBuf::from(value),
                "store_path" => self.store_path = PathBuf::from(value),
                "threshold" => self.threshold = value.parse().unwrap_or(self.threshold),
                "enroll_samples" => self.enroll_samples = value.parse().unwrap_or(self.enroll_samples),
                "identify_timeout_secs" => {
                    self.identify_timeout_secs = value.parse().unwrap_or(self.identify_timeout_secs)
                }
                "enroll_timeout_secs" => {
                    self.enroll_timeout_secs = value.parse().unwrap_or(self.enroll_timeout_secs)
                }
                "detection_score" => {
                    self.detection_score = value.parse().unwrap_or(self.detection_score)
                }
                "min_face_px" => self.min_face_px = value.parse().unwrap_or(self.min_face_px),
                "display_gate" => {
                    self.display_gate = matches!(value, "1" | "true" | "yes" | "on")
                }
                _ => {}
            }
        }
    }

    pub fn load() -> Self {
        let mut cfg = Config::default();
        cfg.apply_file(std::path::Path::new("/etc/sailfish-faceunlock.conf"));
        cfg
    }
}
