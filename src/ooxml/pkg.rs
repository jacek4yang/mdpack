//! An OOXML package held in memory for inspection and transactional editing.
//!
//! Every entry is read through [`super::Package`] (size, ratio and name
//! limits). Untouched entries are written back with their compressed bytes
//! copied verbatim; a package with no changes is written back byte for byte.

use std::collections::BTreeMap;
use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::xml;

/// A failure with a stable diagnostic code.
#[derive(Debug, Clone)]
pub struct Fault {
    pub code: &'static str,
    pub message: String,
    pub part: Option<String>,
}

impl Fault {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), part: None }
    }
    pub fn part(mut self, part: impl Into<String>) -> Self {
        self.part = Some(part.into());
        self
    }
}

pub type Res<T> = std::result::Result<T, Fault>;

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub data: Vec<u8>,
    /// Index in the source archive, for verbatim copies.
    pub src: Option<usize>,
    pub changed: bool,
}

#[derive(Debug, Clone)]
pub struct Pkg {
    pub original: Vec<u8>,
    pub sha256: String,
    pub entries: Vec<Entry>,
    pub signed: bool,
    removed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rel {
    pub id: String,
    pub kind: String,
    pub target_raw: String,
    /// Resolved part name for internal targets that stay inside the package.
    pub target: Option<String>,
    pub external: bool,
}

impl Rel {
    pub fn short_kind(&self) -> &str {
        self.kind.rsplit('/').next().unwrap_or(&self.kind)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ContentTypes {
    pub defaults: BTreeMap<String, String>,
    pub overrides: BTreeMap<String, String>,
}

pub const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

impl Pkg {
    pub fn open(bytes: Vec<u8>) -> Res<Self> {
        if bytes.starts_with(&OLE_MAGIC) {
            return Err(Fault::new(
                "package.encrypted",
                "this is an encrypted (or legacy binary) Office file; it can only be opened by its owner",
            ));
        }
        let sha256 = super::digest(&bytes);
        let mut pkg = super::Package::open(Cursor::new(bytes.as_slice()))
            .map_err(|e| Fault::new("package.invalid", e.to_string()))?;
        let names = pkg.names().to_vec();
        let mut entries = Vec::with_capacity(names.len());
        for (i, name) in names.into_iter().enumerate() {
            if !name.ends_with('/') {
                super::safe_path(&name).map_err(|e| Fault::new("package.unsafe_path", e.to_string()))?;
            }
            let data = if name.ends_with('/') {
                Vec::new()
            } else {
                pkg.read(&name, u64::MAX)
                    .map_err(|e| Fault::new("package.invalid", e.to_string()).part(&name))?
            };
            entries.push(Entry { name, data, src: Some(i), changed: false });
        }
        let signed = entries.iter().any(|e| e.name.starts_with("_xmlsignatures/"));
        let mut out = Self { original: bytes, sha256, entries, signed, removed: false };
        if !out.signed {
            out.signed = out.rels("").iter().any(|r| r.kind.ends_with("/digital-signature/origin"));
        }
        Ok(out)
    }

    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.name == name)
    }

    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn text(&self, name: &str) -> Res<&str> {
        let e =
            self.get(name).ok_or_else(|| Fault::new("part.missing", format!("no part {name}")).part(name))?;
        let t = std::str::from_utf8(&e.data)
            .map_err(|_| Fault::new("xml.encoding", format!("{name} is not UTF-8")).part(name))?;
        // A byte order mark is legal; positions stay byte offsets into the stored text.
        Ok(t)
    }

    pub fn is_xml(&self, name: &str) -> bool {
        let ct = self.content_type(name).unwrap_or_default();
        name.ends_with(".xml") || name.ends_with(".rels") || ct.ends_with("+xml") || ct.ends_with("/xml")
    }

    pub fn set(&mut self, name: &str, data: Vec<u8>) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.name == name) {
            if e.data != data {
                e.data = data;
                e.changed = true;
            }
        } else {
            self.entries.push(Entry { name: name.to_owned(), data, src: None, changed: true });
        }
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.name != name);
        let gone = self.entries.len() != before;
        self.removed |= gone;
        gone
    }

    pub fn changed(&self) -> bool {
        self.removed || self.entries.iter().any(|e| e.changed)
    }

    pub fn parts(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| !e.name.ends_with('/'))
    }

    pub fn content_types(&self) -> ContentTypes {
        let mut ct = ContentTypes::default();
        let Ok(text) = self.text("[Content_Types].xml") else { return ct };
        let Ok(doc) = xml::parse(text) else { return ct };
        for n in doc.root_element().children().filter(|n| n.is_element()) {
            match n.tag_name().name() {
                "Default" => {
                    if let (Some(e), Some(t)) = (n.attribute("Extension"), n.attribute("ContentType")) {
                        ct.defaults.insert(e.to_ascii_lowercase(), t.to_owned());
                    }
                }
                "Override" => {
                    if let (Some(p), Some(t)) = (n.attribute("PartName"), n.attribute("ContentType")) {
                        ct.overrides.insert(p.trim_start_matches('/').to_ascii_lowercase(), t.to_owned());
                    }
                }
                _ => {}
            }
        }
        ct
    }

    pub fn content_type(&self, name: &str) -> Option<String> {
        self.content_types().of(name)
    }

    /// Relationships whose source is `part` (`""` for the package).
    pub fn rels(&self, part: &str) -> Vec<Rel> {
        let name = super::rels_name(part);
        let name = if part.is_empty() { "_rels/.rels".to_owned() } else { name };
        let Ok(text) = self.text(&name) else { return Vec::new() };
        parse_rels(part, text).unwrap_or_default()
    }

    /// The main document part (`word/document.xml` in most files).
    pub fn main_part(&self) -> Option<String> {
        self.rels("")
            .into_iter()
            .find(|r| r.kind.ends_with("/officeDocument"))
            .and_then(|r| r.target)
            .or_else(|| self.has("word/document.xml").then(|| "word/document.xml".to_owned()))
    }

    /// Parts that are the source of a relationship part in this package.
    pub fn rel_sources(&self) -> Vec<String> {
        let mut out = Vec::new();
        for e in self.parts() {
            if let Some(src) = rels_source(&e.name) {
                out.push(src);
            }
        }
        out
    }

    /// Serialize. Unchanged entries are copied with their compressed bytes.
    pub fn to_bytes(&self) -> Res<Vec<u8>> {
        if !self.changed() {
            return Ok(self.original.clone());
        }
        let io = |e: zip::result::ZipError| Fault::new("package.write", e.to_string());
        let mut src = ZipArchive::new(Cursor::new(self.original.as_slice())).map_err(io)?;
        let mut w = ZipWriter::new(Cursor::new(Vec::new()));
        for e in &self.entries {
            match (e.changed, e.src) {
                (false, Some(i)) => {
                    let f = src.by_index_raw(i).map_err(io)?;
                    w.raw_copy_file(f).map_err(io)?;
                }
                (_, src_index) => {
                    let mut options = SimpleFileOptions::default()
                        .compression_method(CompressionMethod::Deflated)
                        .last_modified_time(zip::DateTime::default());
                    if let Some(i) = src_index
                        && let Ok(f) = src.by_index_raw(i)
                        && let Some(t) = f.last_modified()
                    {
                        options = options.last_modified_time(t);
                    }
                    w.start_file(e.name.as_str(), options).map_err(io)?;
                    w.write_all(&e.data).map_err(|err| Fault::new("package.write", err.to_string()))?;
                }
            }
        }
        Ok(w.finish().map_err(io)?.into_inner())
    }
}

impl ContentTypes {
    pub fn of(&self, name: &str) -> Option<String> {
        let lower = name.to_ascii_lowercase();
        if let Some(t) = self.overrides.get(&lower) {
            return Some(t.clone());
        }
        let ext = lower.rsplit_once('.').map(|x| x.1)?;
        self.defaults.get(ext).cloned()
    }
}

/// `word/_rels/document.xml.rels` → `word/document.xml`; `_rels/.rels` → `""`.
pub fn rels_source(name: &str) -> Option<String> {
    let (dir, file) = name.rsplit_once('/').unwrap_or(("", name));
    let file = file.strip_suffix(".rels")?;
    let dir = dir.strip_suffix("_rels").or_else(|| (dir == "_rels").then_some(""))?;
    let dir = dir.trim_end_matches('/');
    Some(if dir.is_empty() { file.to_owned() } else { format!("{dir}/{file}") })
}

pub fn parse_rels(part: &str, text: &str) -> Res<Vec<Rel>> {
    let doc = xml::parse(text).map_err(|e| Fault::new("xml.malformed", e).part(super::rels_name(part)))?;
    let mut out = Vec::new();
    for n in doc.root_element().children().filter(|n| n.is_element()) {
        let (Some(id), Some(target), Some(kind)) =
            (n.attribute("Id"), n.attribute("Target"), n.attribute("Type"))
        else {
            continue;
        };
        let external = n.attribute("TargetMode").is_some_and(|m| m.eq_ignore_ascii_case("External"));
        let resolved = if external {
            None
        } else if let Some(abs) = target.strip_prefix('/') {
            super::resolve_part("", abs).ok()
        } else {
            super::resolve_part(part, target).ok()
        };
        out.push(Rel {
            id: id.to_owned(),
            kind: kind.to_owned(),
            target_raw: target.to_owned(),
            target: resolved,
            external,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rels_names_round_trip() {
        assert_eq!(rels_source("word/_rels/document.xml.rels").as_deref(), Some("word/document.xml"));
        assert_eq!(rels_source("_rels/.rels").as_deref(), Some(""));
        assert_eq!(rels_source("word/media/a.png"), None);
    }
}
