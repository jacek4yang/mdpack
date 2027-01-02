//! `mdpack docx`: Markdown to WordprocessingML, streamed block by block.

pub mod body;
pub mod code;
mod drawing;
pub mod equation;
pub(crate) mod fonts;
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
    pub embed_fonts: Option<bool>,
    pub font_dirs: Vec<PathBuf>,
}

impl Options {
    pub(crate) fn configure(&self, cfg: &mut Config) {
        cfg.toc.enabled |= self.toc;
        cfg.font.embed = self.embed_fonts.unwrap_or(cfg.font.embed);
        cfg.font.paths.clone_from(&self.font_dirs);
    }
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
    options.configure(&mut cfg);

    let source = fs::read(&input).map_err(|e| Error::at(&input, e))?;
    let source = String::from_utf8(source)
        .map_err(|_| Error::at(&input, "is not UTF-8; convert it first (e.g. from GBK) and try again"))?;
    let modified = fs::metadata(&input).and_then(|m| m.modified()).ok();

    let (atomic, file) = AtomicFile::create(&output, options.force)?;
    let writer = BufWriter::with_capacity(256 * 1024, file);
    let extras = Extras { links: LinkBase::for_output(&output)?, ..Default::default() };
    let (writer, pictures) =
        convert_inner(strip_bom(&source), dir, cfg, modified, writer, diag, None, &extras)?;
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
    convert_inner(source, base_dir, cfg, modified, w, diag, None, &Extras::default())
}

/// External files are relative to the document location. A portable build
/// renders from a temporary archive; its paths must never reach the reader.
#[derive(Debug, Default, Clone)]
pub struct LinkBase {
    pub dir: Option<PathBuf>,
    pub originals: std::collections::HashMap<PathBuf, PathBuf>,
    /// Only links actually emitted, never absolute source or temporary paths.
    pub targets: std::cell::RefCell<std::collections::BTreeMap<String, String>>,
}

impl LinkBase {
    pub(crate) fn for_output(output: &Path) -> Result<Self> {
        let dir = output.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        Ok(Self { dir: Some(canonical(dir).map_err(|e| Error::at(dir, e))?), ..Default::default() })
    }

    pub(super) fn target(&self, file: &Path) -> Option<String> {
        let dir = self.dir.as_ref()?;
        let file = if self.originals.is_empty() { file } else { self.originals.get(file)? };
        let common = dir.ancestors().find(|base| file.starts_with(base))?;
        let up = "../".repeat(dir.strip_prefix(common).ok()?.components().count());
        let tail = file
            .strip_prefix(common)
            .ok()?
            .components()
            .map(|s| s.as_os_str().to_str().map(crate::assets::link_escape))
            .collect::<Option<Vec<_>>>()?
            .join("/");
        Some(format!("{up}{tail}"))
    }
}

/// What a project build adds around the converted Markdown.
#[derive(Debug, Clone, Default)]
pub struct Extras {
    pub links: LinkBase,
    /// Block-level XML before the first block (a cover or title page).
    pub prelude: String,
    /// Additional `<w:style>` elements for `styles.xml`.
    pub styles: String,
    /// Document properties that would otherwise come from front matter.
    pub title: Option<String>,
    pub authors: Vec<String>,
    /// The prelude ends a section of its own (a cover): page numbers start at 1 after it.
    pub restart_numbering: bool,
}

/// Converts a resolved project source with a prelude and extra styles; block
/// positions are recorded in `groups` (one private bookmark per block).
#[allow(clippy::too_many_arguments)]
pub fn convert_project<W: Write + std::io::Seek>(
    source: &str,
    base_dir: &Path,
    cfg: Config,
    modified: Option<SystemTime>,
    w: W,
    diag: &mut Diagnostics,
    extras: &Extras,
    groups: &mut Vec<SourceGroup>,
) -> Result<(W, usize)> {
    let mut notes = Vec::new();
    convert_inner(source, base_dir, cfg, modified, w, diag, Some((groups, &mut notes)), extras)
}

/// Source position of a native block and its private bookmark (if rendered).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SourceGroup {
    pub start: usize,
    pub visible: bool,
    pub heading: Option<u8>,
    pub kind: String,
    pub language: String,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn convert_mapped<W: Write + std::io::Seek>(
    source: &str,
    base_dir: &Path,
    cfg: Config,
    modified: Option<SystemTime>,
    w: W,
    diag: &mut Diagnostics,
    groups: &mut Vec<SourceGroup>,
    notes: &mut Vec<String>,
    extras: &Extras,
) -> Result<(W, usize)> {
    convert_inner(source, base_dir, cfg, modified, w, diag, Some((groups, notes)), extras)
}

#[allow(clippy::too_many_arguments)]
fn convert_inner<W: Write + std::io::Seek>(
    source: &str,
    base_dir: &Path,
    mut cfg: Config,
    modified: Option<SystemTime>,
    w: W,
    diag: &mut Diagnostics,
    mapping: Option<(&mut Vec<SourceGroup>, &mut Vec<String>)>,
    extras: &Extras,
) -> Result<(W, usize)> {
    let (groups, notes) = match mapping {
        Some((g, n)) => (Some(g), Some(n)),
        None => (None, None),
    };
    let normalized = normalize::normalize(source, &cfg);
    let outline = outline::outline(&normalized.text, &cfg);
    cfg.zh = match cfg.lang {
        Lang::Auto => outline.cjk,
        Lang::Zh => true,
        Lang::En => false,
    };
    let front = outline.front_matter.clone().unwrap_or_default();
    let info =
        DocInfo {
            title: extras.title.clone().or(front.title).or_else(|| {
                outline.headings.first().filter(|_| outline.leading_title).map(|h| h.text.clone())
            }),
            authors: if extras.authors.is_empty() { front.authors } else { extras.authors.clone() },
            date: front.date,
            keywords: front.keywords,
            summary: front.summary,
            modified,
        };
    let resolver = Resolver::new(base_dir, front.root_url.as_deref());
    let env = body::Env {
        links: &extras.links,
        cfg: &cfg,
        outline: &outline,
        source: &normalized,
        resolver: &resolver,
        info: &info,
    };

    let embedded = fonts::resolve(&cfg.font)?;
    let mut package = package::Package::begin_with_fonts(w, modified, !embedded.is_empty())?;
    let mut body = body::Body::new(env, diag);
    let mut out = String::with_capacity(CHUNK * 2);
    out.push_str(&extras.prelude);
    body.begin(&mut out)?;
    let mut blocks = parse::blocks(&normalized.text, &cfg);
    if let Some(groups) = groups {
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
    if let Some(notes) = notes {
        notes.clone_from(&parts.note_labels);
    }

    let pictures = parts.media.pictures.len();
    let w = package.finish(package::Parts {
        info: &info,
        section: if parts.front_section || extras.restart_numbering {
            page::section(&cfg, page::Numbers::Restart)
        } else {
            page::section_xml(&cfg)
        },
        styles: with_styles(styles::styles_xml(&cfg), &extras.styles),
        settings: styles::settings_xml(&cfg, parts.has_toc),
        font_table: styles::font_table_with_fonts(&cfg, &embedded),
        embedded,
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

fn with_styles(mut xml: String, extra: &str) -> String {
    if !extra.is_empty()
        && let Some(at) = xml.rfind("</w:styles>")
    {
        xml.insert_str(at, extra);
    }
    xml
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::HeadingNumbering;
    use std::io::Read;

    fn document(md: &str, cfg: Config) -> String {
        let mut diag = Diagnostics::default();
        let bytes = convert_to_vec(md, Path::new("."), cfg, &mut diag).unwrap();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut xml = String::new();
        zip.by_name("word/document.xml").unwrap().read_to_string(&mut xml).unwrap();
        roxmltree::Document::parse(&xml).unwrap();
        xml
    }

    /// The `w:pPr` of the first body paragraph (outside the contents) whose text is `text`.
    fn props(xml: &str, text: &str) -> String {
        let doc = roxmltree::Document::parse(xml).unwrap();
        let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        let in_toc = |n: roxmltree::Node<'_, '_>| {
            n.ancestors().any(|a| a.has_tag_name((w, "sdt")) && !text.contains('录'))
        };
        let p = doc
            .descendants()
            .filter(|n| n.has_tag_name((w, "p")) && !in_toc(*n))
            .find(|p| {
                let t: String =
                    p.descendants().filter(|n| n.has_tag_name((w, "t"))).filter_map(|n| n.text()).collect();
                t == text
            })
            .unwrap_or_else(|| panic!("{text} missing"));
        let ppr = p.children().find(|n| n.has_tag_name((w, "pPr"))).unwrap();
        xml[ppr.range()].to_owned()
    }

    const THESIS: &str = "---\ntitle: T\n---\n\n# Abstract\n\nx\n\n[TOC]\n\n# 第1章 绪论\n\n## 1.1 背景\n\ny\n\n\
                          # 参考文献\n\n1. a\n";

    #[test]
    fn hand_numbered_and_back_matter_headings_keep_only_their_own_numbers() {
        let mut cfg = Config::default();
        cfg.heading.numbering = HeadingNumbering::Chapter;
        let xml = document(THESIS, cfg.clone());
        for heading in ["Abstract", "第1章 绪论", "1.1 背景", "参考文献"] {
            assert!(props(&xml, heading).contains("<w:numId w:val=\"0\"/>"), "{heading}");
        }
        let xml = document("# 引言\n\n## 背景\n\n# 致谢\n", cfg);
        assert!(!props(&xml, "背景").contains("numId"));
        assert!(props(&xml, "致谢").contains("<w:numId w:val=\"0\"/>"));
        // The cached contents show the numbers Word will show.
        let xml = document("[TOC]\n\n# 引言\n\n## 背景\n\n# 方法\n", {
            let mut cfg = Config::default();
            cfg.heading.numbering = HeadingNumbering::Decimal;
            cfg
        });
        assert!(xml.contains("<w:t xml:space=\"preserve\">1.1 </w:t><w:t>背景</w:t>"), "{xml}");
    }

    #[test]
    fn front_matter_gets_roman_numbers_and_the_contents_a_page_of_their_own() {
        let mut cfg = Config::default();
        cfg.heading.break_before_h1 = true;
        cfg.toc.new_page = true;
        cfg.page.roman_front_matter = true;
        let xml = document(THESIS, cfg.clone());
        assert!(props(&xml, "目　录").contains("<w:pageBreakBefore/>"));
        assert_eq!(xml.matches("lowerRoman").count(), 1);
        assert!(xml.rfind("<w:sectPr>").is_some_and(|i| xml[i..].contains("w:start=\"1\"")));
        // The first chapter must not add an empty page after the section break.
        assert!(props(&xml, "第1章 绪论").contains("<w:pageBreakBefore w:val=\"0\"/>"));
        assert!(!props(&xml, "参考文献").contains("w:val=\"0\"/>"));
        cfg.page.roman_front_matter = false;
        let xml = document(THESIS, cfg);
        assert!(!xml.contains("pgNumType"));
        assert!(props(&xml, "第1章 绪论").contains("<w:pageBreakBefore/>"));
    }
}
