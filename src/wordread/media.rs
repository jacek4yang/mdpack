//! Pictures: where their bytes go and how they are named.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::ooxml::{copy_new_file, digest, safe_path};
use crate::{Error, Result};

/// Writes pictures into `<project>/assets/`. Identical bytes are stored once
/// (SHA-256), an existing file is never replaced: a different file under the
/// same name gets a new name, an identical one is reused.
#[derive(Debug)]
pub struct AssetSink {
    project: Option<PathBuf>,
    by_digest: HashMap<String, String>,
    used: HashSet<String>,
    /// Bytes still allowed on disk.
    budget: u64,
    written: usize,
}

impl AssetSink {
    pub fn new(project: &Path) -> Self {
        Self { project: Some(project.to_owned()), ..Self::dry_run() }
    }

    /// Computes names but writes nothing.
    pub fn dry_run() -> Self {
        Self { project: None, by_digest: HashMap::new(), used: HashSet::new(), budget: 1 << 30, written: 0 }
    }

    pub fn with_budget(mut self, bytes: u64) -> Self {
        self.budget = bytes;
        self
    }

    /// Number of distinct files stored.
    pub fn count(&self) -> usize {
        self.written
    }

    /// Store `bytes`, preferring the file name `name`; returns the Markdown path
    /// (`assets/…`, forward slashes).
    pub fn store(&mut self, name: &str, bytes: &[u8]) -> Result<String> {
        let hash = digest(bytes);
        if let Some(path) = self.by_digest.get(&hash) {
            return Ok(path.clone());
        }
        if bytes.len() as u64 > self.budget {
            return Err(Error::failed("pictures exceed the size limit for one import"));
        }
        let (stem, ext) = split_name(name, bytes);
        for n in 1..10_000u32 {
            let file = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem}-{n}.{ext}") };
            if !self.used.insert(file.to_lowercase()) {
                continue;
            }
            let rel = format!("assets/{file}");
            safe_path(&rel)?;
            if let Some(project) = &self.project {
                let dir = project.join("assets");
                std::fs::create_dir_all(&dir).map_err(|e| Error::at(&dir, e))?;
                let dest = dir.join(&file);
                if dest.symlink_metadata().is_ok() {
                    // Reuse an identical file from an earlier import, never replace one.
                    let same = std::fs::read(&dest).is_ok_and(|old| old == bytes);
                    if !same {
                        continue;
                    }
                } else {
                    match copy_new_file(bytes, &dest, self.budget) {
                        Ok(_) => {}
                        Err(_) if dest.symlink_metadata().is_ok() => continue,
                        Err(e) => return Err(e),
                    }
                }
            }
            self.budget -= bytes.len() as u64;
            self.written += 1;
            self.by_digest.insert(hash, rel.clone());
            return Ok(rel);
        }
        Err(Error::failed("too many pictures with the same name"))
    }
}

/// Picture format from its first bytes.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    Some(match bytes {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xFF, 0xD8, 0xFF, ..] => "jpg",
        [b'G', b'I', b'F', b'8', ..] => "gif",
        [b'B', b'M', ..] => "bmp",
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => "tiff",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "webp",
        [1, 0, 0, 0, ..] if bytes.get(40..44) == Some(b" EMF") => "emf",
        [0xD7, 0xCD, 0xC6, 0x9A, ..] | [1, 0, 9, 0, ..] | [2, 0, 9, 0, ..] => "wmf",
        _ => {
            let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_lowercase();
            if head.contains("<svg") {
                "svg"
            } else {
                return None;
            }
        }
    })
}

/// Displayable in Typora and browsers.
pub fn web_format(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" | "bmp")
}

fn split_name(name: &str, bytes: &[u8]) -> (String, &'static str) {
    let base = name.rsplit('/').next().unwrap_or(name);
    let (stem, given) = base.rsplit_once('.').unwrap_or((base, ""));
    let ext = sniff(bytes).unwrap_or(match given.to_ascii_lowercase().as_str() {
        "jpeg" | "jpg" => "jpg",
        "svg" => "svg",
        "emf" => "emf",
        "wmf" => "wmf",
        _ => "bin",
    });
    let mut clean: String = stem
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    clean = clean.trim_matches('-').chars().take(60).collect();
    if clean.is_empty() || safe_path(&clean).is_err() {
        clean = "image".into();
    }
    (clean, ext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup_and_no_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("assets")).unwrap();
        std::fs::write(dir.path().join("assets/image1.png"), b"\x89PNGother").unwrap();
        let mut sink = AssetSink::new(dir.path());
        let a = sink.store("word/media/image1.png", b"\x89PNGone").unwrap();
        assert_eq!(a, "assets/image1-2.png");
        assert_eq!(sink.store("word/media/x.png", b"\x89PNGone").unwrap(), a);
        assert_eq!(std::fs::read(dir.path().join("assets/image1.png")).unwrap(), b"\x89PNGother");
        assert_eq!(sink.store("../../evil name?.jpeg", b"\xFF\xD8\xFFx").unwrap(), "assets/evil-name.jpg");
        assert_eq!(sink.store("con.png", b"\x89PNGtwo").unwrap(), "assets/image.png");
        assert_eq!(sink.count(), 3);
    }
}
