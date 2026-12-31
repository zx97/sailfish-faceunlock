//! `faced` — face unlock daemon for Sailfish OS.
//!
//! It exposes `org.sailfishos.fingerprint1` on the system bus, the interface
//! `sailfish-devicelock-fpd` uses for the fingerprint daemon, so Sailfish's
//! own device lock, lock screen and fingerprint settings pages drive it.

mod camera;
mod config;
mod daemon;
mod models;

use camera::{Capture, FrameFormat, GstApi};
use config::Config;
use faceunlock_core::{embed::cosine, FaceEngine, RgbImage};
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--camera-test") => camera_test(&args[1..]),
        Some("--daemon") => {
            let mut cfg = Config::load();
            apply_overrides(&mut cfg, &args[1..]);
            if let Err(e) = daemon::run(cfg) {
                eprintln!("faced: {e}");
                std::process::exit(1);
            }
        }
        Some("--enroll-image") => enroll_image(&args[1..]),
        Some("--match-image") => match_image(&args[1..]),
        Some("--fetch-models") => fetch_models(&args[1..]),
        Some("--version") => println!("faced {}", env!("CARGO_PKG_VERSION")),
        _ => {
            eprintln!(
                "usage:\n  faced --daemon [--config PATH] [--fake-camera FILE] [--store PATH] [--device N] [--timeout SECS]\n  faced --camera-test <out.ppm> [--device N] [--size WxH] [--frames N] [--timeout MS]\n  faced --fetch-models [--model-dir DIR]\n  faced --enroll-image <img.ppm> <key> [--store PATH]\n  faced --match-image <img.ppm> [--store PATH]"
            );
            std::process::exit(64);
        }
    }
}

/// Apply `--flag value` overrides on top of the config file.
fn apply_overrides(cfg: &mut Config, args: &[String]) {
    let mut i = 0;
    while i < args.len() {
        let next = args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "--config" => cfg.apply_file(std::path::Path::new(&next)),
            "--fake-camera" => cfg.fake_camera = Some(PathBuf::from(next)),
            "--store" => cfg.store_path = PathBuf::from(next),
            "--device" => cfg.camera_device = next.parse().unwrap_or(cfg.camera_device),
            "--timeout" => {
                let v: u64 = next.parse().unwrap_or(cfg.identify_timeout_secs);
                cfg.identify_timeout_secs = v;
                cfg.enroll_timeout_secs = v;
            }
            "--threshold" => cfg.threshold = next.parse().unwrap_or(cfg.threshold),
            "--no-display-gate" => {
                cfg.display_gate = false;
                i -= 1; // flag without value
            }
            "--model-dir" => cfg.model_dir = PathBuf::from(next),
            _ => {}
        }
        i += 2;
    }
}

/// `--enroll-image <img.ppm> <key>`: build a store entry from a still image.
/// Used by tests and to seed the store without the settings UI.
fn enroll_image(args: &[String]) {
    if args.len() < 2 {
        eprintln!("usage: faced --enroll-image <img.ppm> <key> [--store PATH] [--model-dir DIR]");
        std::process::exit(64);
    }
    let img_path = &args[0];
    let key = &args[1];
    let mut cfg = Config::load();
    apply_overrides(&mut cfg, &args[2..]);
    let bytes = match std::fs::read(img_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("faced: {img_path}: {e}");
            std::process::exit(1);
        }
    };
    let img = match RgbImage::from_ppm(&bytes) {
        Some(i) => i,
        None => {
            eprintln!("faced: {img_path}: not a P6 PPM");
            std::process::exit(1);
        }
    };
    let mut engine = match FaceEngine::new(&cfg.det_model(), &cfg.emb_model()) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("faced: cannot load models: {e}");
            std::process::exit(1);
        }
    };
    let face = match engine.analyze_largest(&img) {
        Ok(Some(f)) => f,
        Ok(None) => {
            eprintln!("faced: no face in {img_path}");
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("faced: {e}");
            std::process::exit(1);
        }
    };
    let mut store = faceunlock_core::Store::load(&cfg.store_path);
    if cfg.threshold > 0.0 {
        store.threshold = cfg.threshold;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    store.insert(key, vec![face.embedding], now);
    if let Err(e) = store.save(&cfg.store_path) {
        eprintln!("faced: cannot save {}: {e}", cfg.store_path.display());
        std::process::exit(1);
    }
    println!(
        "enrolled {key:?} from {img_path} (face {:.0}px, score {:.3}) into {}",
        face.detection.width(),
        face.detection.score,
        cfg.store_path.display()
    );
}

/// `--match-image <img.ppm>`: identify the largest face against the store.
fn match_image(args: &[String]) {
    if args.is_empty() {
        eprintln!("usage: faced --match-image <img.ppm> [--store PATH] [--model-dir DIR]");
        std::process::exit(64);
    }
    let img_path = &args[0];
    let mut cfg = Config::load();
    apply_overrides(&mut cfg, &args[1..]);
    let bytes = match std::fs::read(img_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("faced: {img_path}: {e}");
            std::process::exit(1);
        }
    };
    let img = match RgbImage::from_ppm(&bytes) {
        Some(i) => i,
        None => {
            eprintln!("faced: {img_path}: not a P6 PPM");
            std::process::exit(1);
        }
    };
    let t0 = Instant::now();
    let mut engine = match FaceEngine::new(&cfg.det_model(), &cfg.emb_model()) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("faced: cannot load models: {e}");
            std::process::exit(1);
        }
    };
    let load_ms = t0.elapsed().as_millis();
    let t1 = Instant::now();
    let face = match engine.analyze_largest(&img) {
        Ok(Some(f)) => f,
        Ok(None) => {
            println!("no face detected");
            return;
        }
        Err(e) => {
            eprintln!("faced: {e}");
            std::process::exit(1);
        }
    };
    let infer_ms = t1.elapsed().as_millis();
    println!(
        "models {load_ms} ms, inference {infer_ms} ms, face {:.0}px score {:.3}",
        face.detection.width(),
        face.detection.score
    );
    let store = faceunlock_core::Store::load(&cfg.store_path);
    for t in &store.templates {
        for (i, v) in t.vectors.iter().enumerate() {
            println!("  {}[{}] cosine {:.3}", t.key, i, cosine(v, &face.embedding));
        }
    }
    match store.identify(&face.embedding) {
        Some(m) => println!("MATCH {} score {:.3}", m.key, m.score),
        None => println!("no match above threshold {:.2}", store.threshold()),
    }
}

/// `--fetch-models`: download the InsightFace models into the model directory.
fn fetch_models(args: &[String]) {
    let mut cfg = Config::load();
    apply_overrides(&mut cfg, args);
    eprintln!(
        "downloading {} ({} MB) from {}",
        models::DETECTOR_FILE,
        models::ARCHIVE_BYTES / 1_000_000,
        models::DOWNLOAD_URL
    );
    let mut last = String::new();
    match models::fetch_models(&cfg.model_dir, |state| {
        if state != last {
            println!("{state}");
            last = state.to_string();
        }
    }) {
        Ok(()) => println!("models installed in {}", cfg.model_dir.display()),
        Err(e) => {
            eprintln!("faced: {e}");
            std::process::exit(1);
        }
    }
}

fn camera_test(args: &[String]) {
    let mut out = String::from("/dev/shm/camera-test.ppm");
    let mut cfg = Config::default();
    let mut frames = 5usize;
    let mut timeout_ms = 8000u64;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--device" => {
                cfg.camera_device = args[i + 1].parse().unwrap_or(1);
                i += 2;
            }
            "--size" => {
                if let Some((w, h)) = args[i + 1].split_once('x') {
                    cfg.width = w.parse().unwrap_or(640);
                    cfg.height = h.parse().unwrap_or(480);
                }
                i += 2;
            }
            "--frames" => {
                frames = args[i + 1].parse().unwrap_or(5);
                i += 2;
            }
            "--timeout" => {
                timeout_ms = args[i + 1].parse().unwrap_or(8000);
                i += 2;
            }
            other => {
                out = other.to_string();
                i += 1;
            }
        }
    }
    let api = match GstApi::load() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("faced: cannot load GStreamer: {e}");
            std::process::exit(1);
        }
    };
    let t0 = Instant::now();
    let cap = match Capture::open(&api, cfg.camera_device, cfg.width, cfg.height) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("faced: camera open failed: {e}");
            std::process::exit(1);
        }
    };
    println!("pipeline PLAYING after {} ms", t0.elapsed().as_millis());
    let mut got = 0usize;
    let mut last: Option<RgbImage> = None;
    let start = Instant::now();
    let mut first_frame_ms = None;
    while got < frames {
        let Some(frame) = cap.pull(if got == 0 { timeout_ms } else { 2000 }) else {
            eprintln!("faced: no frame within timeout (got {got}/{frames})");
            break;
        };
        if first_frame_ms.is_none() {
            first_frame_ms = Some(start.elapsed().as_millis());
        }
        if got + 1 == frames || got == 0 {
            println!(
                "frame {got}: {}x{} {:?} {} bytes at {} ms",
                frame.width,
                frame.height,
                frame.format,
                frame.data.len(),
                start.elapsed().as_millis()
            );
        }
        match frame.format {
            FrameFormat::Nv21 => last = Some(RgbImage::from_nv21(&frame.data, frame.width, frame.height)),
            FrameFormat::Rgb => {
                let mut img = RgbImage::new(frame.width, frame.height);
                let need = img.data.len();
                if frame.data.len() >= need {
                    img.data.copy_from_slice(&frame.data[..need]);
                    last = Some(img);
                }
            }
            _ => {}
        }
        got += 1;
    }
    let elapsed = start.elapsed().as_secs_f32();
    println!(
        "got {got} frames in {elapsed:.2} s (first frame {} ms)",
        first_frame_ms.unwrap_or(0)
    );
    if let Some(img) = last {
        let ppm = img.to_ppm();
        if let Err(e) = std::fs::write(&out, ppm) {
            eprintln!("faced: cannot write {out}: {e}");
        } else {
            println!("saved {out} ({}x{})", img.width, img.height);
        }
    }
}
