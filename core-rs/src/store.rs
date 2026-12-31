//! Template store: named faces, each with one or more L2-normalised
//! embeddings captured at enrolment time.
//!
//! The file is JSON so it can be inspected on the device. It holds biometric
//! templates: the daemon keeps it root-owned, mode 0600.

use crate::embed::cosine;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const DEFAULT_THRESHOLD: f32 = 0.45;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Template {
    pub key: String,
    pub vectors: Vec<Vec<f32>>,
    #[serde(default)]
    pub created: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Store {
    pub version: u32,
    #[serde(default)]
    pub threshold: f32,
    #[serde(default)]
    pub templates: Vec<Template>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub key: String,
    pub score: f32,
}

impl Default for Store {
    fn default() -> Self {
        Self { version: 1, threshold: DEFAULT_THRESHOLD, templates: Vec::new() }
    }
}

impl Store {
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_else(|e| {
                eprintln!("faceunlock: ignoring unreadable store {}: {e}", path.display());
                Store::default()
            }),
            Err(_) => Store::default(),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(&tmp, json)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    pub fn keys(&self) -> Vec<String> {
        self.templates.iter().map(|t| t.key.clone()).collect()
    }

    pub fn contains(&self, key: &str) -> bool {
        self.templates.iter().any(|t| t.key == key)
    }

    pub fn threshold(&self) -> f32 {
        if self.threshold <= 0.0 {
            DEFAULT_THRESHOLD
        } else {
            self.threshold
        }
    }

    pub fn insert(&mut self, key: &str, vectors: Vec<Vec<f32>>, created: u64) {
        if let Some(t) = self.templates.iter_mut().find(|t| t.key == key) {
            t.vectors = vectors;
        } else {
            self.templates.push(Template { key: key.to_string(), vectors, created });
        }
    }

    /// Remove every template whose key matches the glob pattern (`*` and `?`).
    /// Returns the removed keys.
    pub fn remove_matching(&mut self, pattern: &str) -> Vec<String> {
        let mut removed = Vec::new();
        self.templates.retain(|t| {
            if glob_match(pattern, &t.key) {
                removed.push(t.key.clone());
                false
            } else {
                true
            }
        });
        removed
    }

    /// Best template for an embedding regardless of the threshold.
    pub fn best(&self, embedding: &[f32]) -> Option<Match> {
        let mut best: Option<Match> = None;
        for t in &self.templates {
            for v in &t.vectors {
                let score = cosine(v, embedding);
                if best.as_ref().map_or(true, |b| score > b.score) {
                    best = Some(Match { key: t.key.clone(), score });
                }
            }
        }
        best
    }

    /// Best matching template for an embedding, if it reaches `threshold`.
    pub fn identify(&self, embedding: &[f32]) -> Option<Match> {
        let threshold = self.threshold();
        let mut best: Option<Match> = None;
        for t in &self.templates {
            for v in &t.vectors {
                let score = cosine(v, embedding);
                if score >= threshold && best.as_ref().map_or(true, |b| score > b.score) {
                    best = Some(Match { key: t.key.clone(), score });
                }
            }
        }
        best
    }
}

/// Shell-style glob: `*` matches any run, `?` one character.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store_with_two() -> Store {
        let mut s = Store::default();
        s.insert("visage1", vec![vec![1.0, 0.0, 0.0, 0.0]], 1);
        s.insert("visage2", vec![vec![0.0, 1.0, 0.0, 0.0]], 2);
        s
    }

    #[test]
    fn identify_picks_the_closest_above_threshold() {
        let s = store_with_two();
        let m = s.identify(&[0.98, 0.2, 0.0, 0.0]).unwrap();
        assert_eq!(m.key, "visage1");
        assert!(s.identify(&[0.0, 0.0, 1.0, 0.0]).is_none());
    }

    #[test]
    fn glob_patterns() {
        assert!(glob_match("visage*", "visage1"));
        assert!(glob_match("*", "anything"));
        assert!(glob_match("v?sage1", "visage1"));
        assert!(!glob_match("visage2", "visage1"));
        assert!(!glob_match("x*", "visage1"));
    }

    #[test]
    fn remove_matching_returns_removed_keys() {
        let mut s = store_with_two();
        let removed = s.remove_matching("visage*");
        assert_eq!(removed.len(), 2);
        assert!(s.templates.is_empty());
    }

    #[test]
    fn save_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!("faceunlock-store-{}", std::process::id()));
        let path = dir.join("faces.json");
        let s = store_with_two();
        s.save(&path).unwrap();
        let loaded = Store::load(&path);
        assert_eq!(loaded, s);
        std::fs::remove_dir_all(&dir).ok();
    }
}
