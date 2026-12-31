//! Host probe: run detection + embedding over PPM images and print the
//! embedding similarity matrix.
//!
//!   cargo run --release -p faceunlock-core --example probe -- \
//!       models/det_500m.onnx models/w600k_mbf.onnx 480x384 a.ppm b.ppm ...

use faceunlock_core::{embed::cosine, FaceEngine, RgbImage};
use std::path::Path;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: probe <det.onnx> <emb.onnx> <img.ppm>...");
        std::process::exit(64);
    }
    let det = Path::new(&args[0]);
    let emb = Path::new(&args[1]);
    let t0 = Instant::now();
    let mut engine = FaceEngine::new(det, emb).expect("load models");
    println!("models loaded in {} ms", t0.elapsed().as_millis());

    let mut firsts: Vec<(String, Vec<f32>)> = Vec::new();
    for path in &args[2..] {
        let bytes = std::fs::read(path).expect("read ppm");
        let img = RgbImage::from_ppm(&bytes).expect("parse ppm");
        let t = Instant::now();
        let faces = engine.analyze(&img).expect("analyze");
        println!(
            "{path}: {}x{} -> {} face(s) in {} ms",
            img.width,
            img.height,
            faces.len(),
            t.elapsed().as_millis()
        );
        for (i, f) in faces.iter().enumerate() {
            println!(
                "  face {i}: score={:.3} bbox=[{:.0},{:.0},{:.0},{:.0}] area={:.0}",
                f.detection.score,
                f.detection.bbox[0],
                f.detection.bbox[1],
                f.detection.bbox[2],
                f.detection.bbox[3],
                f.detection.area()
            );
        }
        if let Some(best) = faces.iter().max_by(|a, b| {
            a.detection
                .area()
                .partial_cmp(&b.detection.area())
                .unwrap_or(std::cmp::Ordering::Equal)
        }) {
            firsts.push((format!("{path}#largest"), best.embedding.clone()));
        }
    }
    println!("\nsimilarity matrix (largest face of each image):");
    for (i, (na, va)) in firsts.iter().enumerate() {
        for (j, (nb, vb)) in firsts.iter().enumerate() {
            if j >= i {
                println!("  {:.3}  {} <> {}", cosine(va, vb), na, nb);
            }
        }
    }
}
