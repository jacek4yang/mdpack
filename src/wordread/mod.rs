//! WordprocessingML → Typora Markdown: a best-effort reader for ordinary DOCX
//! files written by Word, WPS Office, LibreOffice, Google Docs and mdpack itself.
//!
//! [`Document::load`] reads the parts that carry meaning (document, styles,
//! numbering, notes, comments, relationships, pictures) through the bounded
//! [`crate::ooxml::Package`]; [`Converter`] turns body elements into Markdown and
//! records every approximation as an [`Issue`]; [`import`] writes a project
//! (`<stem>.md` + `assets/`).
//!
//! Nothing here fetches external resources: linked pictures become links, and
//! external relationships are only ever printed.

mod convert;
mod inline;
mod media;
mod omml;
mod styles;
mod table;

use std::collections::HashMap;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use crate::ooxml::{Package, Relationship, parse_relationships};
use crate::{Error, Result};

pub use convert::Converter;
pub use media::AssetSink;
pub use omml::omml_to_tex;
pub use styles::{Numbering, Role, Styles};

/// How much a conversion step lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// Nothing visible lost (a comment, a dropped table of contents entry).
    Info,
    /// Kept, but not exactly (accepted tracked changes, a text box flattened).
    Approximate,
    /// Not representable in Markdown; a placeholder stands in its place.
    Lossy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub severity: Severity,
    pub message: String,
    /// Where: the paragraph's first words, a part name, a footnote number …
    pub location: Option<String>,
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let level = match self.severity {
            Severity::Info => "info",
            Severity::Approximate => "approximate",
            Severity::Lossy => "lossy",
        };
        write!(f, "{level}: {}", self.message)?;
        if let Some(at) = &self.location {
            write!(f, " (near “{at}”)")?;
        }
        Ok(())
    }
}

/// Metadata from `docProps/core.xml`.
#[derive(Debug, Clone, Default)]
pub struct CoreProps {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub description: Option<String>,
}

/// The parts of a DOCX package that the converter needs, read once.
#[derive(Debug)]
pub struct Document {
    pub(crate) main: String,
    pub(crate) xml: String,
    pub(crate) styles: Styles,
    pub(crate) numbering: Numbering,
    pub(crate) rels: HashMap<String, Vec<Relationship>>,
    pub(crate) media: HashMap<String, Vec<u8>>,
    /// Part name and XML of footnotes, endnotes and comments.
    pub(crate) footnotes: Option<(String, String)>,
    pub(crate) endnotes: Option<(String, String)>,
    pub(crate) comments: Option<(String, String)>,
    pub core: CoreProps,
    /// Width of the text column in points, from the last section.
    pub(crate) text_width: Option<f32>,
}

const XML_LIMIT: u64 = 256 << 20;
/// Pictures read into memory for one document.
const MEDIA_BUDGET: u64 = 1 << 30;

fn core_props(xml: &str) -> CoreProps {
    let Ok(doc) = roxmltree::Document::parse(xml) else { return CoreProps::default() };
    let get = |name: &str| {
        doc.root_element()
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == name)
            .and_then(|n| n.text())
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
    };
    CoreProps {
        title: get("title"),
        author: get("creator"),
        subject: get("subject"),
        keywords: get("keywords"),
        description: get("description"),
    }
}

impl Document {
    pub fn load<R: Read + Seek>(pkg: &mut Package<R>) -> Result<Document> {
        let root_rels = if pkg.contains("_rels/.rels") {
            let raw = pkg.read_xml("_rels/.rels", 4 << 20)?;
            parse_relationships("", &raw).unwrap_or_default()
        } else {
            Vec::new()
        };
        let main = root_rels
            .iter()
            .find(|r| !r.external && r.is("/officeDocument") && pkg.contains(&r.target))
            .map(|r| r.target.clone())
            .unwrap_or_else(|| "word/document.xml".to_owned());
        if !pkg.contains(&main) {
            return Err(Error::failed("not a Word document: word/document.xml is missing"));
        }
        let xml = pkg.read_xml(&main, XML_LIMIT)?;
        roxmltree::Document::parse(&xml).map_err(|e| Error::failed(format!("{main}: {e}")))?;
        let mut rels = HashMap::new();
        let doc_rels = pkg.relationships(&main).unwrap_or_default();
        let read_part = |pkg: &mut Package<R>, suffix: &str| -> Option<(String, String)> {
            let rel = doc_rels.iter().find(|r| !r.external && r.is(suffix))?;
            let text = pkg.read_xml(&rel.target, XML_LIMIT).ok()?;
            Some((rel.target.clone(), text))
        };
        let styles = read_part(pkg, "/styles");
        let numbering = read_part(pkg, "/numbering");
        let footnotes = read_part(pkg, "/footnotes");
        let endnotes = read_part(pkg, "/endnotes");
        let comments = read_part(pkg, "/comments");
        let core = root_rels
            .iter()
            .find(|r| !r.external && r.is("/core-properties"))
            .map(|r| r.target.clone())
            .or_else(|| pkg.contains("docProps/core.xml").then(|| "docProps/core.xml".to_owned()))
            .and_then(|name| pkg.read_xml(&name, 4 << 20).ok())
            .map(|x| core_props(&x))
            .unwrap_or_default();
        let mut media = HashMap::new();
        let mut budget = MEDIA_BUDGET.min(pkg.limits.total);
        let mut parts = vec![(main.clone(), doc_rels.clone())];
        for (part, _) in [&footnotes, &endnotes, &comments].into_iter().flatten() {
            parts.push((part.clone(), pkg.relationships(part).unwrap_or_default()));
        }
        for (part, list) in parts {
            for r in list.iter().filter(|r| !r.external && (r.is("/image") || r.is("/hdphoto"))) {
                if media.contains_key(&r.target) || !pkg.contains(&r.target) {
                    continue;
                }
                if let Ok(bytes) = pkg.read(&r.target, budget) {
                    budget = budget.saturating_sub(bytes.len() as u64);
                    media.insert(r.target.clone(), bytes);
                }
            }
            rels.insert(part, list);
        }
        let text_width = section_width(&xml);
        Ok(Document {
            main,
            styles: Styles::parse(styles.as_ref().map(|s| s.1.as_str())),
            numbering: Numbering::parse(numbering.as_ref().map(|s| s.1.as_str())),
            xml,
            rels,
            media,
            footnotes,
            endnotes,
            comments,
            core,
            text_width,
        })
    }

    /// The main document part's XML.
    pub fn document_xml(&self) -> &str {
        &self.xml
    }

    /// Name of the main document part, normally `word/document.xml`.
    pub fn main_part(&self) -> &str {
        &self.main
    }

    pub fn styles(&self) -> &Styles {
        &self.styles
    }

    pub(crate) fn relationship(&self, part: &str, id: &str) -> Option<&Relationship> {
        self.rels.get(part)?.iter().find(|r| r.id == id)
    }
}

fn section_width(xml: &str) -> Option<f32> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let sect = doc.descendants().filter(|n| styles::is_w(*n, "sectPr")).last()?;
    let w = styles::wchild(sect, "pgSz").and_then(|p| styles::twips(p, "w"))?;
    let m = styles::wchild(sect, "pgMar");
    let l = m.and_then(|m| styles::twips(m, "left")).unwrap_or(1440);
    let r = m.and_then(|m| styles::twips(m, "right")).unwrap_or(1440);
    Some((w - l - r).max(1440) as f32 / 20.0)
}

#[derive(Debug, Clone)]
pub struct ImportOptions {
    /// Keep insertions and drop deletions (the default); otherwise the reverse.
    pub accept_tracked_changes: bool,
    /// Replace an existing `<stem>.md`. Pictures are never replaced.
    pub overwrite: bool,
    /// Metadata as YAML front matter where the document has a title block.
    pub front_matter: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self { accept_tracked_changes: true, overwrite: false, front_matter: true }
    }
}

/// What a conversion produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    pub headings: usize,
    pub paragraphs: usize,
    pub lists: usize,
    pub tables: usize,
    pub html_tables: usize,
    pub images: usize,
    pub equations: usize,
    pub code_blocks: usize,
    pub footnotes: usize,
}

#[derive(Debug, Clone)]
pub struct ImportReport {
    pub markdown: PathBuf,
    /// Distinct picture files written to `assets/`.
    pub assets: usize,
    pub issues: Vec<Issue>,
    pub counts: Counts,
}

impl ImportReport {
    /// The worst severity among the issues.
    pub fn worst(&self) -> Option<Severity> {
        self.issues.iter().map(|i| i.severity).max()
    }
}

/// Convert a whole document into Markdown text, writing pictures to `assets`.
pub fn to_markdown(doc: &Document, assets: AssetSink, opts: &ImportOptions) -> Result<(String, Vec<Issue>, Counts, usize)> {
    let tree = roxmltree::Document::parse(doc.document_xml()).map_err(|e| Error::failed(e.to_string()))?;
    let body = tree
        .root_element()
        .children()
        .find(|n| styles::is_w(*n, "body"))
        .ok_or_else(|| Error::failed("the document has no body"))?;
    let nodes: Vec<roxmltree::Node> = body.children().filter(|n| n.is_element()).collect();
    let mut conv = Converter::new(doc, assets);
    conv.accept_tracked_changes(opts.accept_tracked_changes);
    let mut out = String::new();
    if opts.front_matter {
        if let Some(yaml) = conv.front_matter(&nodes) {
            out.push_str(&yaml);
        }
    }
    let body_md = conv.blocks(&nodes)?;
    out.push_str(&body_md);
    let notes = conv.note_definitions()?;
    if !notes.is_empty() {
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
        }
        out.push_str(&notes);
    }
    let mut text = out.trim_end().to_owned();
    text.push('\n');
    let counts = conv.counts();
    let assets = conv.asset_count();
    Ok((text, conv.take_issues(), counts, assets))
}

/// Write `<project>/<stem>.md` and `<project>/assets/`.
pub fn import<R: Read + Seek>(
    pkg: &mut Package<R>,
    project: &Path,
    stem: &str,
    opts: &ImportOptions,
) -> Result<ImportReport> {
    let doc = Document::load(pkg)?;
    let stem = crate::assets::portable_name(stem);
    std::fs::create_dir_all(project).map_err(|e| Error::at(project, e))?;
    let dest = project.join(format!("{stem}.md"));
    if !opts.overwrite && dest.symlink_metadata().is_ok() {
        return Err(Error::at(&dest, "already exists"));
    }
    let (text, issues, counts, assets) = to_markdown(&doc, AssetSink::new(project), opts)?;
    let (atomic, mut file) = crate::fsutil::AtomicFile::create(&dest, opts.overwrite)?;
    file.write_all(text.as_bytes()).map_err(|e| Error::at(&dest, e))?;
    atomic.commit(file)?;
    Ok(ImportReport { markdown: dest, assets, issues, counts })
}

/// Shorthand for tests and the reconciliation code: read and convert in memory.
pub fn markdown_of<R: Read + Seek>(pkg: &mut Package<R>) -> Result<(String, Vec<Issue>)> {
    let doc = Document::load(pkg)?;
    let (text, issues, ..) = to_markdown(&doc, AssetSink::dry_run(), &ImportOptions::default())?;
    Ok((text, issues))
}
