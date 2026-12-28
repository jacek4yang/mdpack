//! Defensive reading of Office Open XML packages (DOCX) and nested ZIP archives.
//!
//! Every entry is size-bounded while it is decompressed, not only by the sizes the
//! central directory declares, because those can lie. Part names are checked
//! before use, relationship targets are resolved inside the package, external
//! targets are reported but never fetched, and XML with a document type
//! declaration is refused (no entity expansion of any kind).

pub mod agent;
pub mod diff;
pub mod pkg;
pub mod plan;
pub mod props;
pub mod select;
pub mod semantic;
pub mod validate;
pub mod xml;

use std::collections::HashSet;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::{Error, Result};

/// Resource limits for one package.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub entries: usize,
    /// Largest single decompressed entry.
    pub entry: u64,
    /// Sum of all decompressed entries.
    pub total: u64,
    /// Largest accepted decompressed/compressed ratio for entries over 1 MiB.
    pub ratio: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { entries: 20_000, entry: 512 << 20, total: 1536 << 20, ratio: 400 }
    }
}

fn err(message: impl Into<String>) -> Error {
    Error::failed(message)
}

pub fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// A ZIP archive whose directory has been checked against [`Limits`].
#[derive(Debug)]
pub struct Package<R> {
    pub zip: ZipArchive<R>,
    pub limits: Limits,
    names: Vec<String>,
}

impl<R: Read + Seek> Package<R> {
    pub fn open(reader: R) -> Result<Self> {
        Self::with_limits(reader, Limits::default())
    }

    pub fn with_limits(reader: R, limits: Limits) -> Result<Self> {
        let mut zip =
            ZipArchive::new(reader).map_err(|e| err(format!("not a valid ZIP/DOCX package: {e}")))?;
        if zip.len() > limits.entries {
            return Err(err(format!("package has {} entries (limit {})", zip.len(), limits.entries)));
        }
        let mut seen = HashSet::new();
        let mut names = Vec::with_capacity(zip.len());
        let mut total = 0u64;
        for i in 0..zip.len() {
            let entry = zip.by_index_raw(i)?;
            let name = entry.name()?.into_owned();
            if name.contains('\0') || name.contains('\\') || name.starts_with('/') {
                return Err(err(format!("unsafe package entry name: {name:?}")));
            }
            if !seen.insert(name.to_lowercase()) {
                return Err(err(format!("duplicate package entry: {name}")));
            }
            let size = entry.size();
            if size > limits.entry {
                return Err(err(format!(
                    "package entry {name} declares {size} bytes (limit {})",
                    limits.entry
                )));
            }
            total = total.checked_add(size).ok_or_else(|| err("package size overflow"))?;
            if total > limits.total {
                return Err(err("package expanded size exceeds limit"));
            }
            let compressed = entry.compressed_size().max(1);
            if size > (1 << 20) && size / compressed > limits.ratio {
                return Err(err(format!("package entry {name} has a suspicious compression ratio")));
            }
            names.push(name);
        }
        Ok(Self { zip, limits, names })
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub fn contains(&self, name: &str) -> bool {
        self.zip.index_for_name(name).is_some()
    }

    /// Read a whole entry, enforcing `limit` (and the package limit) on the
    /// actual decompressed stream.
    pub fn read(&mut self, name: &str, limit: u64) -> Result<Vec<u8>> {
        let limit = limit.min(self.limits.entry);
        let f = self.zip.by_name(name).map_err(|e| err(format!("{name}: {e}")))?;
        if f.size() > limit {
            return Err(err(format!("package entry too large: {name}")));
        }
        let mut out = Vec::with_capacity(f.size().min(limit) as usize);
        f.take(limit + 1).read_to_end(&mut out)?;
        if out.len() as u64 > limit {
            return Err(err(format!("package entry {name} exceeds its size limit")));
        }
        Ok(out)
    }

    /// Read a UTF-8 XML part. Document type declarations are refused.
    pub fn read_xml(&mut self, name: &str, limit: u64) -> Result<String> {
        let bytes = self.read(name, limit)?;
        let text = String::from_utf8(bytes).map_err(|_| err(format!("{name} is not UTF-8 XML")))?;
        check_xml(name, &text)?;
        Ok(text)
    }

    /// Relationships of `part` (empty if it has none).
    pub fn relationships(&mut self, part: &str) -> Result<Vec<Relationship>> {
        let name = rels_name(part);
        if !self.contains(&name) {
            return Ok(Vec::new());
        }
        let raw = self.read_xml(&name, 32 << 20)?;
        parse_relationships(part, &raw)
    }
}

/// Refuse XML that could expand entities or reference external DTDs.
pub fn check_xml(name: &str, text: &str) -> Result<()> {
    if text.contains("<!DOCTYPE") || text.contains("<!ENTITY") {
        return Err(err(format!("{name}: XML document type declarations are not accepted")));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relationship {
    pub id: String,
    pub kind: String,
    /// Resolved package part name, or the raw URI for external targets.
    pub target: String,
    pub external: bool,
}

impl Relationship {
    pub fn is(&self, suffix: &str) -> bool {
        self.kind.ends_with(suffix)
    }
}

pub fn parse_relationships(part: &str, raw: &str) -> Result<Vec<Relationship>> {
    let doc = roxmltree::Document::parse(raw).map_err(|e| err(format!("relationships of {part}: {e}")))?;
    let mut out = Vec::new();
    for n in doc.root_element().children().filter(|n| n.is_element()) {
        let (Some(id), Some(target), Some(kind)) =
            (n.attribute("Id"), n.attribute("Target"), n.attribute("Type"))
        else {
            continue;
        };
        let external = n.attribute("TargetMode").is_some_and(|m| m.eq_ignore_ascii_case("External"));
        let target = if external {
            target.to_owned()
        } else {
            match resolve_part(part, target) {
                Ok(t) => t,
                // An unresolvable internal target is skipped, not followed.
                Err(_) => continue,
            }
        };
        out.push(Relationship { id: id.to_owned(), kind: kind.to_owned(), target, external });
    }
    Ok(out)
}

/// `word/document.xml` → `word/_rels/document.xml.rels`.
pub fn rels_name(part: &str) -> String {
    match part.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None => format!("_rels/{part}.rels"),
    }
}

/// Resolve a relationship target relative to its source part, refusing to
/// leave the package.
pub fn resolve_part(base: &str, target: &str) -> Result<String> {
    let target = target.split(['#', '?']).next().unwrap_or("");
    let target = crate::assets::percent_decode(target).unwrap_or_else(|| target.to_owned());
    if target.contains(['\\', ':', '\0']) {
        return Err(err("invalid package relationship target"));
    }
    let mut out: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        base.rsplit_once('/').map(|(dir, _)| dir.split('/').collect()).unwrap_or_default()
    };
    for p in target.trim_start_matches('/').split('/') {
        match p {
            "" | "." => {}
            ".." => {
                if out.pop().is_none() {
                    return Err(err("relationship escapes package"));
                }
            }
            p => out.push(p),
        }
    }
    if out.is_empty() {
        return Err(err("empty relationship target"));
    }
    Ok(out.join("/"))
}

/// A relative path that is safe to create on Windows, macOS and Linux.
pub fn safe_path(name: &str) -> Result<PathBuf> {
    if name.is_empty() || name.starts_with('/') || name.contains(['\\', ':', '\0']) {
        return Err(err(format!("unsafe archive path: {name}")));
    }
    let mut result = PathBuf::new();
    for c in name.trim_end_matches('/').split('/') {
        if c.is_empty() || c == "." || c == ".." || c.ends_with(['.', ' ']) || c.chars().any(char::is_control)
        {
            return Err(err(format!("unsafe archive path: {name}")));
        }
        if c.contains(['<', '>', '"', '|', '?', '*']) {
            return Err(err(format!("archive path not portable to Windows: {name}")));
        }
        let stem = c.split('.').next().unwrap_or("").to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit())
        {
            return Err(err(format!("unsafe reserved device name: {name}")));
        }
        result.push(c);
    }
    Ok(result)
}

/// Copy at most `budget` bytes from `from` into a newly created file `dest`;
/// never follows or replaces an existing file. Returns the bytes written.
pub fn copy_new_file(mut from: impl Read, dest: &Path, budget: u64) -> Result<u64> {
    let mut out = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(dest)
        .map_err(|e| Error::at(dest, e))?;
    let n = std::io::copy(&mut (&mut from).take(budget + 1), &mut out)?;
    if n > budget {
        drop(out);
        let _ = std::fs::remove_file(dest);
        return Err(err("archive entry exceeds the expanded size limit"));
    }
    out.flush()?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_stay_inside_the_package() {
        assert_eq!(resolve_part("word/document.xml", "media/a.png").unwrap(), "word/media/a.png");
        assert_eq!(
            resolve_part("word/document.xml", "../customXml/item1.xml").unwrap(),
            "customXml/item1.xml"
        );
        assert_eq!(resolve_part("word/document.xml", "/word/x.xml").unwrap(), "word/x.xml");
        assert!(resolve_part("word/document.xml", "../../x").is_err());
        assert!(resolve_part("word/document.xml", "C:/x").is_err());
        assert_eq!(rels_name("word/document.xml"), "word/_rels/document.xml.rels");
    }

    #[test]
    fn unsafe_names() {
        for bad in ["../a", "a/../b", "/abs", "a\\b", "c:x", "con.txt", "a/LPT1", "a./b", "x|y", "a\u{1}"] {
            assert!(safe_path(bad).is_err(), "{bad}");
        }
        assert_eq!(safe_path("p/assets/图 1.png").unwrap(), PathBuf::from("p/assets/图 1.png"));
    }

    #[test]
    fn doctype_is_refused() {
        assert!(check_xml("x", "<!DOCTYPE x [<!ENTITY a \"b\">]><x>&a;</x>").is_err());
        assert!(check_xml("x", "<x/>").is_ok());
    }
}
