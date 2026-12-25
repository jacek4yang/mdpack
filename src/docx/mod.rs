//! `mdpack docx`: Markdown to WordprocessingML, streamed block by block.

pub mod body;
pub mod code;
mod drawing;
pub mod equation;
mod highlight;
mod inline;
pub mod numbering;
pub mod package;
pub mod page;
pub mod runs;
pub mod styles;
pub mod table;
pub mod xml;

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::assets::Resolver;
use crate::config::{Config, Lang};
use crate::diag::Diagnostics;
use crate::fsutil::{AtomicFile, canonical};
use crate::markdown::{normalize, outline, parse, strip_bom};
use crate::{Error, Result};

/// Document properties for the title block, headers and docProps/core.xml.
#[derive(Debug, Clone, Default)]
pub struct DocInfo {
    pub title: Option<String>,
    pub authors: Vec<String>,
    pub date: Option<String>,
    pub keywords: Vec<String>,
    pub summary: Option<String>,
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub input: PathBuf,
    pub output: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub force: bool,
    pub toc: bool,
    pub strict: bool,
    pub portable: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub output: PathBuf,
    pub bytes: u64,
    pub pictures: usize,
    /// Configuration file that was applied, if any.
    pub config: Option<PathBuf>,
}

/// Body XML is handed to the compressor in chunks of about this size.
const CHUNK: usize = 64 * 1024;

pub fn run(options: &Options, diag: &mut Diagnostics) -> Result<Summary> {
    if options.portable {
        return crate::portable::create(options, diag);
    }
    let input = canonical(&options.input).map_err(|e| Error::at(&options.input, e))?;
    let dir = input.parent().unwrap_or(Path::new("."));
    let output = options.output.clone().unwrap_or_else(|| input.with_extension("docx"));
    if output.exists() {
        if !options.force {
            return Err(Error::at(&output, "already exists (use --force to overwrite)"));
        }
        if canonical(&output).is_ok_and(|p| p == input) {
            return Err(Error::at(&output, "is the input file"));
        }
    }

    let config_path = options.config.clone().or_else(|| Config::discover(dir));
    let mut cfg = config_path.as_deref().map(Config::load).transpose()?.unwrap_or_default();
    cfg.toc.enabled |= options.toc;

    let source = fs::read(&input).map_err(|e| Error::at(&input, e))?;
    let source = String::from_utf8(source)
        .map_err(|_| Error::at(&input, "is not UTF-8; convert it first (e.g. from GBK) and try again"))?;
    let modified = fs::metadata(&input).and_then(|m| m.modified()).ok();

    let (atomic, file) = AtomicFile::create(&output, options.force)?;
    let writer = BufWriter::with_capacity(256 * 1024, file);
    let (writer, pictures) = convert(strip_bom(&source), dir, cfg, modified, writer, diag)?;
    if options.strict && !diag.is_empty() {
        return Err(Error::failed("--strict: there were warnings, nothing was written"));
    }
    let file = writer.into_inner().map_err(|e| Error::at(&output, e.error()))?;
    let bytes = file.metadata()?.len();
    atomic.commit(file)?;
    Ok(Summary { output, bytes, pictures, config: config_path })
}

/// Convert `source` and write the package to `w`. Returns the number of embedded pictures.
pub fn convert<W: Write + std::io::Seek>(
    source: &str,
    base_dir: &Path,
    cfg: Config,
    modified: Option<SystemTime>,
    w: W,
    diag: &mut Diagnostics,
) -> Result<(W, usize)> {
    convert_inner(source, base_dir, cfg, modified, w, diag, None)
}

/// Source position of a native block and its private bookmark (if rendered).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct SourceGroup {
    pub start: usize,
    pub visible: bool,
    pub heading: Option<u8>,
    pub kind: String,
    pub language: String,
}

pub(crate) fn convert_mapped<W: Write + std::io::Seek>(
    source: &str,
    base_dir: &Path,
    cfg: Config,
    modified: Option<SystemTime>,
    w: W,
    diag: &mut Diagnostics,
    groups: &mut Vec<SourceGroup>,
) -> Result<(W, usize)> {
    convert_inner(source, base_dir, cfg, modified, w, diag, Some(groups))
}

fn convert_inner<W: Write + std::io::Seek>(
    source: &str,
    base_dir: &Path,
    mut cfg: Config,
    modified: Option<SystemTime>,
    w: W,
    diag: &mut Diagnostics,
    mut groups: Option<&mut Vec<SourceGroup>>,
) -> Result<(W, usize)> {
    let normalized = normalize::normalize(source, &cfg);
    let outline = outline::outline(&normalized.text, &cfg);
    cfg.zh = match cfg.lang {
        Lang::Auto => outline.cjk,
        Lang::Zh => true,
        Lang::En => false,
    };
    let front = outline.front_matter.clone().unwrap_or_default();
    let info = DocInfo {
        title: front
            .title
            .or_else(|| outline.headings.first().filter(|_| outline.leading_title).map(|h| h.text.clone())),
        authors: front.authors,
        date: front.date,
        keywords: front.keywords,
        summary: front.summary,
        modified,
    };
    let resolver = Resolver::new(base_dir, front.root_url.as_deref());
    let env =
        body::Env { cfg: &cfg, outline: &outline, source: &normalized, resolver: &resolver, info: &info };

    let mut package = package::Package::begin(w, modified)?;
    let mut body = body::Body::new(env, diag);
    let mut out = String::with_capacity(CHUNK * 2);
    body.begin(&mut out)?;
    let mut blocks = parse::blocks(&normalized.text, &cfg);
    if let Some(groups) = groups.as_deref_mut() {
        package.write_body(&out)?;
        out.clear();
        let mut index = None;
        // The prior group is only finalized after a delayed figure/caption is released.
        while let Some(block) = blocks.next() {
            for (offset, message) in blocks.take_problems() {
                body.warn_at(offset, message);
            }
            body.release_before(&block, &mut out);
            if let Some(i) = index {
                mapped_xml(&mut package, &mut out, &mut groups[i], i)?;
            } else if !out.is_empty() {
                package.write_body(&out)?;
                out.clear();
            }
            let heading = match &block.kind {
                crate::markdown::ast::BlockKind::Heading { level, .. } => Some(*level),
                _ => None,
            };
            use crate::markdown::ast::BlockKind::*;
            let (kind, language) = match &block.kind {
                Heading { .. } => ("heading", ""),
                Paragraph(_) => ("paragraph", ""),
                Table(_) => ("table", ""),
                List(_) => ("list", ""),
                Quote { .. } => ("quote", ""),
                Code { lang, .. } => ("code", lang.as_ref()),
                Math(_) => ("math", ""),
                Aligned { .. } => ("aligned", ""),
                FootnoteDefinition { .. } => ("footnote", ""),
                Rule => ("rule", ""),
                PageBreak => ("break", ""),
                Toc => ("toc", ""),
            };
            groups.push(SourceGroup {
                start: normalized.source_offset(block.offset),
                visible: false,
                heading,
                kind: kind.to_owned(),
                language: language.to_owned(),
            });
            index = Some(groups.len() - 1);
            body.block(&block, &mut out)?;
        }
        body.release_end(&mut out);
        if let Some(i) = index {
            mapped_xml(&mut package, &mut out, &mut groups[i], i)?;
        }
    } else {
        while let Some(block) = blocks.next() {
            for (offset, message) in blocks.take_problems() {
                body.warn_at(offset, message);
            }
            body.block(&block, &mut out)?;
            if out.len() >= CHUNK {
                package.write_body(&out)?;
                out.clear();
            }
        }
    }
    let parts = body.finish(&mut out)?;
    package.write_body(&out)?;

    let pictures = parts.media.pictures.len();
    let w = package.finish(package::Parts {
        info: &info,
        section: page::section_xml(&cfg),
        styles: styles::styles_xml(&cfg),
        settings: styles::settings_xml(&cfg, parts.has_toc),
        font_table: styles::font_table_xml(&cfg),
        numbering: parts.numbering.xml(&cfg),
        header: page::header_xml(&cfg, &info),
        footer: page::footer_xml(&cfg, &info),
        footnotes: parts.footnotes,
        document_relations: parts.document_relations,
        footnote_relations: parts.footnote_relations,
        media: parts.media,
    })?;
    Ok((w, pictures))
}

fn mapped_xml<W: Write + std::io::Seek>(
    package: &mut package::Package<W>,
    xml: &mut String,
    group: &mut SourceGroup,
    index: usize,
) -> Result<()> {
    if !xml.is_empty() {
        // Block-level bookmarks are legal children of w:body and do not change layout.
        let id = 1_000_000_000usize + index;
        if id > 2_000_000_000 {
            return Err(Error::failed("too many source blocks"));
        }
        package.write_body(&format!("<w:bookmarkStart w:id=\"{id}\" w:name=\"mdpack_b{index}\"/>"))?;
        package.write_body(xml)?;
        package.write_body(&format!("<w:bookmarkEnd w:id=\"{id}\"/>"))?;
        xml.clear();
        group.visible = true;
    }
    Ok(())
}

/// Read the whole input for benchmarks and tests without touching the disk.
pub fn convert_to_vec(source: &str, base_dir: &Path, cfg: Config, diag: &mut Diagnostics) -> Result<Vec<u8>> {
    let w = std::io::Cursor::new(Vec::new());
    Ok(convert(source, base_dir, cfg, None, w, diag)?.0.into_inner())
}
