//! Download and install the two InsightFace ONNX models on the device.
//!
//! The model weights are published by InsightFace for non-commercial research
//! use only, so the package does not ship them: the user downloads them from
//! the upstream release (buffalo_s.zip, ~127 MB) through the settings page or
//! `faced --fetch-models`. The zip is fetched with the system `curl` and the
//! two needed files are extracted with a tiny ZIP reader (stored/deflate
//! entries only), so no TLS or archive library is linked in.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub const DOWNLOAD_URL: &str =
    "https://github.com/deepinsight/insightface/releases/download/v0.7/buffalo_s.zip";
pub const ARCHIVE_BYTES: u64 = 127_607_557;
pub const DETECTOR_FILE: &str = "det_500m.onnx";
pub const EMBEDDER_FILE: &str = "w600k_mbf.onnx";
const WANTED: [&str; 2] = [DETECTOR_FILE, EMBEDDER_FILE];

/// Where the models live inside `model_dir`.
pub fn detector_path(model_dir: &Path) -> PathBuf {
    model_dir.join(DETECTOR_FILE)
}

pub fn embedder_path(model_dir: &Path) -> PathBuf {
    model_dir.join(EMBEDDER_FILE)
}

/// Both model files present and non-trivial.
pub fn models_ready(model_dir: &Path) -> bool {
    WANTED.iter().all(|name| {
        std::fs::metadata(model_dir.join(name)).map(|m| m.len() > 500_000).unwrap_or(false)
    })
}

/// Download the upstream archive and install the two models in `model_dir`.
///
/// `progress` receives state strings: "downloading NN" (percent), then nothing
/// on success (the caller announces the final state).
pub fn fetch_models<F: FnMut(&str)>(model_dir: &Path, mut progress: F) -> Result<(), String> {
    std::fs::create_dir_all(model_dir)
        .map_err(|e| format!("cannot create {}: {e}", model_dir.display()))?;
    if models_ready(model_dir) {
        return Ok(());
    }
    let zip_path = model_dir.join("buffalo_s.zip.part");
    let _ = std::fs::remove_file(&zip_path);
    let mut child = Command::new("curl")
        .args([
            "--fail",
            "--location",
            "--silent",
            "--show-error",
            "--retry",
            "2",
            "--connect-timeout",
            "30",
            "--output",
        ])
        .arg(&zip_path)
        .arg(DOWNLOAD_URL)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run curl: {e}"))?;

    let mut last_percent = u64::MAX;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    let _ = std::fs::remove_file(&zip_path);
                    return Err(format!("curl failed with {status}"));
                }
                break;
            }
            Ok(None) => {
                if let Ok(meta) = std::fs::metadata(&zip_path) {
                    let percent = (meta.len().saturating_mul(100) / ARCHIVE_BYTES).min(100);
                    if percent != last_percent {
                        last_percent = percent;
                        progress(&format!("downloading {percent}"));
                    }
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            Err(e) => return Err(format!("curl wait failed: {e}")),
        }
    }

    let result = extract_models(&zip_path, model_dir);
    let _ = std::fs::remove_file(&zip_path);
    result
}

/// Minimal ZIP reader: finds the central directory, then inflates the wanted
/// entries into `model_dir` via a temporary file and rename.
fn extract_models(zip_path: &Path, model_dir: &Path) -> Result<(), String> {
    let data = std::fs::read(zip_path).map_err(|e| format!("cannot read archive: {e}"))?;
    let eocd = find_eocd(&data).ok_or("not a zip archive (no end of central directory)")?;
    let total = u16::from_le_bytes([data[eocd + 10], data[eocd + 11]]) as usize;
    let cd_offset = u32::from_le_bytes([
        data[eocd + 16],
        data[eocd + 17],
        data[eocd + 18],
        data[eocd + 19],
    ]) as usize;

    let mut pos = cd_offset;
    let mut extracted = 0usize;
    for _ in 0..total {
        if pos + 46 > data.len() || &data[pos..pos + 4] != b"PK\x01\x02" {
            return Err("corrupt zip central directory".into());
        }
        let method = u16::from_le_bytes([data[pos + 10], data[pos + 11]]);
        let comp_size = u32::from_le_bytes([data[pos + 20], data[pos + 21], data[pos + 22], data[pos + 23]]) as usize;
        let name_len = u16::from_le_bytes([data[pos + 28], data[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([data[pos + 30], data[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([data[pos + 32], data[pos + 33]]) as usize;
        let local_offset = u32::from_le_bytes([data[pos + 42], data[pos + 43], data[pos + 44], data[pos + 45]]) as usize;
        let name_end = pos + 46 + name_len;
        if name_end > data.len() {
            return Err("corrupt zip entry name".into());
        }
        let name = String::from_utf8_lossy(&data[pos + 46..name_end]).into_owned();
        pos = name_end + extra_len + comment_len;

        if !WANTED.contains(&name.as_str()) {
            continue;
        }
        // Local file header gives the actual start of the payload.
        if local_offset + 30 > data.len() || &data[local_offset..local_offset + 4] != b"PK\x03\x04" {
            return Err(format!("corrupt local header for {name}"));
        }
        let l_name = u16::from_le_bytes([data[local_offset + 26], data[local_offset + 27]]) as usize;
        let l_extra = u16::from_le_bytes([data[local_offset + 28], data[local_offset + 29]]) as usize;
        let start = local_offset + 30 + l_name + l_extra;
        let end = start + comp_size;
        if end > data.len() {
            return Err(format!("truncated entry {name}"));
        }
        let raw = &data[start..end];
        let bytes = match method {
            0 => raw.to_vec(),
            8 => {
                let mut out = Vec::new();
                flate2::read::DeflateDecoder::new(raw)
                    .read_to_end(&mut out)
                    .map_err(|e| format!("inflate {name}: {e}"))?;
                out
            }
            other => return Err(format!("unsupported zip method {other} for {name}")),
        };
        if bytes.len() < 500_000 {
            return Err(format!("{name}: extracted size {} is implausible", bytes.len()));
        }
        let target = model_dir.join(&name);
        let tmp = model_dir.join(format!("{name}.tmp"));
        std::fs::write(&tmp, &bytes).map_err(|e| format!("write {tmp:?}: {e}"))?;
        std::fs::rename(&tmp, &target).map_err(|e| format!("rename {name}: {e}"))?;
        extracted += 1;
    }
    if extracted != WANTED.len() {
        return Err(format!("archive contained {extracted} of the {} wanted models", WANTED.len()));
    }
    Ok(())
}

fn find_eocd(data: &[u8]) -> Option<usize> {
    if data.len() < 22 {
        return None;
    }
    let min = data.len().saturating_sub(22 + 65535);
    let mut i = data.len() - 22;
    loop {
        if &data[i..i + 4] == b"PK\x05\x06" {
            return Some(i);
        }
        if i == min {
            return None;
        }
        i -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eocd_is_found_at_the_end_and_with_a_comment() {
        let mut data = vec![0u8; 22];
        data[0..4].copy_from_slice(b"PK\x05\x06");
        assert_eq!(find_eocd(&data), Some(0));
        // 10 bytes of data, then the EOCD (22 bytes), then a 4-byte comment.
        let mut data = vec![0u8; 10 + 22 + 4];
        data[10..14].copy_from_slice(b"PK\x05\x06");
        assert_eq!(find_eocd(&data), Some(10));
    }

    #[test]
    fn missing_models_are_reported() {
        let dir = std::env::temp_dir().join(format!("faceunlock-models-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!models_ready(&dir));
        std::fs::write(dir.join(DETECTOR_FILE), vec![0u8; 600_000]).unwrap();
        assert!(!models_ready(&dir));
        std::fs::write(dir.join(EMBEDDER_FILE), vec![0u8; 600_000]).unwrap();
        assert!(models_ready(&dir));
        std::fs::remove_dir_all(&dir).ok();
    }
}
