//! `mdpack inspect`: what a DOCX holds, whether its embedded source is intact,
//! whether it was edited, and how much of it would come back as Markdown.
use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;

use roxmltree::Node;
use serde::Serialize;
use zip::ZipArchive;

use super::{Finding, Level, Recovery, UnpackOptions, W, digest, find_payload, read_text, unpack, word};
use crate::{Error, Result};

#[derive(Debug, Serialize)]
pub struct Inspection {
    pub file: String,
    pub bytes: u64,
    pub package: PackageInfo,
    /// The application that last saved the document, from its properties.
    pub producer: Option<String>,
    pub title: Option<String>,
    pub author: Option<String>,
    pub modified: Option<String>,
    pub content: Content,
    /// Targets of external relationships other than hyperlinks (linked
    /// pictures, templates, data sources). mdpack never follows them.
    pub external: Vec<String>,
    pub hyperlinks: usize,
    pub macros: bool,
    pub source: Option<Source>,
    pub recovery: RecoveryInfo,
    pub notes: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct PackageInfo {
    pub entries: usize,
    pub expanded_bytes: u64,
    pub largest_ratio: f64,
}

#[derive(Debug, Default, Serialize)]
pub struct Content {
    pub paragraphs: usize,
    pub headings: usize,
    pub tables: usize,
    pub merged_cells: usize,
    pub pictures: usize,
    pub embedded_font_parts: usize,
    pub equations: usize,
    pub footnotes: usize,
    pub endnotes: usize,
    pub comments: usize,
    pub tracked_changes: usize,
    pub content_controls: usize,
    pub text_boxes: usize,
    pub charts: usize,
    pub embedded_objects: usize,
    pub fields: usize,
    pub sections: usize,
}

/// The embedded mdpack project.
#[derive(Debug, Serialize)]
pub struct Source {
    pub part: String,
    pub markdown: String,
    pub generator: Option<String>,
    pub archive_bytes: usize,
    pub files: usize,
    pub source_digest_ok: bool,
    /// Source blocks in the document, and how many still carry their bookmark.
    pub blocks: usize,
    pub bookmarked: usize,
    pub edited: bool,
    pub body_edited: bool,
    /// Footnotes, headers, footers, comments or styles changed.
    pub other_parts_edited: bool,
}

#[derive(Debug, Serialize)]
pub struct RecoveryInfo {
    /// exact, reconciled, reconstructed, or blocked (strict unpack would fail).
    pub mode: &'static str,
    pub summary: String,
    pub best_effort_works: bool,
    pub findings: Vec<Finding>,
}

pub fn inspect(path: &Path) -> Result<Inspection> {
    let bytes = std::fs::metadata(path).map_err(|e| Error::at(path, e))?.len();
    let mut zip = super::checked_zip(File::open(path).map_err(|e| Error::at(path, e))?)?;
    let mut package = PackageInfo { entries: zip.len(), expanded_bytes: 0, largest_ratio: 0.0 };
    let mut macros = false;
    for i in 0..zip.len() {
        let e = zip.by_index_raw(i)?;
        package.expanded_bytes += e.size();
        if e.compressed_size() > 0 {
            package.largest_ratio = package.largest_ratio.max(e.size() as f64 / e.compressed_size() as f64);
        }
        let name = e.name().unwrap_or_default().to_ascii_lowercase();
        macros |= name.ends_with("vbaproject.bin") || name.contains("activex");
    }
    let props = |zip: &mut ZipArchive<File>, part: &str, tags: &[&str]| -> Vec<Option<String>> {
        let Ok(xml) = read_text(zip, part, 4 << 20) else { return vec![None; tags.len()] };
        let Ok(doc) = roxmltree::Document::parse(&xml) else { return vec![None; tags.len()] };
        tags.iter()
            .map(|t| {
                doc.descendants()
                    .find(|n| n.tag_name().name() == *t)
                    .and_then(|n| n.text())
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
            })
            .collect()
    };
    let app = props(&mut zip, "docProps/app.xml", &["Application", "AppVersion"]);
    let producer = match (&app[0], &app[1]) {
        (Some(a), Some(v)) => Some(format!("{a} {v}")),
        (a, _) => a.clone(),
    };
    let core = props(&mut zip, "docProps/core.xml", &["title", "creator", "modified"]);
    let document = read_text(&mut zip, W, super::LIMIT)?;
    let doc = roxmltree::Document::parse_with_options(
        &document,
        roxmltree::ParsingOptions { allow_dtd: false, ..Default::default() },
    )
    .map_err(|e| Error::failed(format!("{W}: {e}")))?;
    let mut content = scan(&doc);
    content.embedded_font_parts = zip
        .file_names()
        .filter_map(|n| n.ok())
        .filter(|n| n.starts_with("word/fonts/") && n.to_ascii_lowercase().ends_with(".odttf"))
        .count();
    let count_in = |zip: &mut ZipArchive<File>, part: &str, tag: &str| -> usize {
        let Ok(xml) = read_text(zip, part, super::LIMIT) else { return 0 };
        let Ok(d) = roxmltree::Document::parse(&xml) else { return 0 };
        d.descendants()
            .filter(|n| n.tag_name().name() == tag)
            .filter(|n| n.attribute((WNS, "id")).and_then(|i| i.parse::<i64>().ok()).is_none_or(|i| i > 0))
            .count()
    };
    content.comments = count_in(&mut zip, "word/comments.xml", "comment");
    content.endnotes = count_in(&mut zip, "word/endnotes.xml", "endnote");

    let (mut external, mut hyperlinks) = (Vec::new(), 0);
    let rel_parts: Vec<String> = zip
        .file_names()
        .filter_map(|n| n.ok())
        .filter(|n| n.ends_with(".rels"))
        .map(|n| n.into_owned())
        .collect();
    for part in rel_parts {
        let Ok(xml) = read_text(&mut zip, &part, 8 << 20) else { continue };
        let Ok(d) = roxmltree::Document::parse(&xml) else { continue };
        for n in d.descendants().filter(|n| n.attribute("TargetMode") == Some("External")) {
            if n.attribute("Type").is_some_and(|t| t.ends_with("/hyperlink")) {
                hyperlinks += 1;
            } else if let Some(t) = n.attribute("Target") {
                external.push(t.to_owned());
            }
        }
    }

    let found = find_payload(&mut zip)?;
    let source = match &found {
        None => None,
        Some((part, manifest, archive)) => {
            let mut files = 0;
            let mut source_digest_ok = false;
            if let Ok(mut a) = ZipArchive::new(Cursor::new(archive.as_slice())) {
                files = a.len();
                let name = (0..a.len())
                    .filter_map(|i| a.name_for_index(i).and_then(|r| r.ok()).map(|n| n.into_owned()))
                    .find(|n| {
                        n.split('/').count() == 2 && n.split('/').nth(1) == Some(manifest.markdown.as_str())
                    });
                if let Some(name) = name
                    && let Ok(f) = a.by_name(&name)
                {
                    let mut text = Vec::new();
                    if f.take(super::LIMIT).read_to_end(&mut text).is_ok() {
                        source_digest_ok = digest(&text) == manifest.source_sha256;
                    }
                }
            }
            let marked: HashSet<usize> = doc
                .descendants()
                .filter(|n| n.tag_name().name() == "bookmarkStart")
                .filter_map(|n| n.attribute((WNS, "name"))?.strip_prefix("mdpack_b")?.parse().ok())
                .collect();
            let visible: Vec<usize> =
                manifest.groups.iter().enumerate().filter(|(_, g)| g.visible).map(|(i, _)| i).collect();
            let current = word::inspect(&mut zip).ok();
            let body_edited = current.as_ref().is_none_or(|c| c.body_hash != manifest.body_hash);
            let other_parts_edited =
                current.as_ref().is_some_and(|c| c.auxiliary_hash != manifest.auxiliary_hash);
            Some(Source {
                part: part.clone(),
                markdown: manifest.markdown.clone(),
                generator: Some(manifest.generator.clone()).filter(|g| !g.is_empty()),
                archive_bytes: archive.len(),
                files,
                source_digest_ok,
                blocks: visible.len(),
                bookmarked: visible.iter().filter(|i| marked.contains(i)).count(),
                edited: body_edited || other_parts_edited,
                body_edited,
                other_parts_edited,
            })
        }
    };
    drop(zip);

    let recovery = trial(path, found.is_some())?;
    let mut notes = Vec::new();
    if macros {
        notes.push(
            "contains macros or ActiveX controls; mdpack never runs them and drops them on import".into(),
        );
    }
    if !external.is_empty() {
        notes.push(format!(
            "{} external link(s) other than hyperlinks; mdpack never fetches them",
            external.len()
        ));
    }
    if content.charts + content.embedded_objects > 0 {
        notes.push("charts and embedded objects become placeholders when rebuilt from Word content".into());
    }
    if content.tracked_changes > 0 {
        notes.push("tracked changes are accepted on import; accept or reject them in Word to choose".into());
    }
    if let Some(s) = &source
        && s.bookmarked < s.blocks
    {
        notes.push(format!(
            "{} of {} source block bookmarks were removed by an editor; blocks are matched by content",
            s.blocks - s.bookmarked,
            s.blocks
        ));
    }
    Ok(Inspection {
        file: path.display().to_string(),
        bytes,
        package,
        producer,
        title: core[0].clone(),
        author: core[1].clone(),
        modified: core[2].clone(),
        content,
        external,
        hyperlinks,
        macros,
        source,
        recovery,
        notes,
    })
}

const WNS: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

fn scan(doc: &roxmltree::Document) -> Content {
    let mut c = Content::default();
    let body = doc.descendants().find(|n| n.has_tag_name((WNS, "body")));
    let Some(body) = body else { return c };
    for n in body.descendants().filter(Node::is_element) {
        let name = n.tag_name().name();
        let w = n.tag_name().namespace() == Some(WNS);
        match name {
            "p" if w => {
                c.paragraphs += 1;
                let style = n
                    .children()
                    .find(|x| x.has_tag_name((WNS, "pPr")))
                    .and_then(|p| p.children().find(|x| x.has_tag_name((WNS, "pStyle"))))
                    .and_then(|s| s.attribute((WNS, "val")))
                    .unwrap_or("");
                let outline = n.descendants().any(|x| {
                    x.has_tag_name((WNS, "outlineLvl"))
                        && x.parent().is_some_and(|p| p.has_tag_name((WNS, "pPr")))
                });
                if style.to_ascii_lowercase().starts_with("heading") || style == "Title" || outline {
                    c.headings += 1;
                }
            }
            "tbl" if w => c.tables += 1,
            "gridSpan" | "vMerge" if w => c.merged_cells += 1,
            "drawing" | "pict" if w => {
                let chart = n.descendants().any(|x| {
                    x.tag_name().name() == "graphicData"
                        && x.attribute("uri").is_some_and(|u| u.contains("chart") || u.contains("diagram"))
                });
                if chart {
                    c.charts += 1;
                } else if !n.descendants().any(|x| x.tag_name().name() == "txbxContent") {
                    c.pictures += 1;
                }
            }
            "oMath" if n.parent().is_none_or(|p| p.tag_name().name() != "oMathPara") => c.equations += 1,
            "oMathPara" => c.equations += 1,
            "footnoteReference" if w => c.footnotes += 1,
            "ins" | "del" | "moveFrom" | "moveTo" if w => c.tracked_changes += 1,
            "sdt" if w => c.content_controls += 1,
            "txbxContent" => c.text_boxes += 1,
            "object" if w => c.embedded_objects += 1,
            "fldSimple" if w => c.fields += 1,
            "fldChar" if w && n.attribute((WNS, "fldCharType")) == Some("begin") => c.fields += 1,
            "sectPr" if w => c.sections += 1,
            _ => {}
        }
    }
    c
}

/// Unpack into a throwaway directory, strictly and then best effort.
fn trial(path: &Path, has_source: bool) -> Result<RecoveryInfo> {
    let temp = tempfile::tempdir()?;
    let mut options = UnpackOptions {
        input: path.to_owned(),
        output: Some(temp.path().join("strict")),
        ..Default::default()
    };
    match unpack(&options) {
        Ok(s) => {
            let (mode, summary) = match s.recovery {
                Recovery::Exact | Recovery::Original => (
                    "exact",
                    "unchanged since mdpack wrote it; unpack restores the project byte for byte".into(),
                ),
                Recovery::Reconciled => (
                    "reconciled",
                    format!(
                        "Word edits carried into the source: {} blocks kept, {} edited in place, {} rewritten, {} new, {} deleted",
                        s.reused, s.patched, s.rewritten, s.inserted, s.deleted
                    ),
                ),
                Recovery::Reconstructed => {
                    let (c, pictures) = s.reconstructed.clone().unwrap_or_default();
                    (
                        "reconstructed",
                        format!(
                            "no mdpack source: best-effort Markdown from the Word content ({} headings, {} paragraphs, {} tables, {} equations, {} pictures)",
                            c.headings, c.paragraphs, c.tables, c.equations, pictures
                        ),
                    )
                }
            };
            Ok(RecoveryInfo { mode, summary, best_effort_works: true, findings: s.findings })
        }
        Err(strict) if has_source => {
            options.output = Some(temp.path().join("best"));
            options.best_effort = true;
            let best = unpack(&options);
            let findings = match &best {
                Ok(s) => s.findings.clone(),
                Err(e) => vec![Finding { level: Level::Lossy, message: e.to_string() }],
            };
            Ok(RecoveryInfo {
                mode: "blocked",
                summary: format!("strict unpack refuses: {strict}"),
                best_effort_works: best.is_ok(),
                findings,
            })
        }
        Err(e) => Err(e),
    }
}

impl Inspection {
    pub fn text(&self) -> String {
        let mut o = String::new();
        let yes = |b: bool| if b { "yes" } else { "no" };
        let _ = writeln!(o, "{} ({} KiB)", self.file, self.bytes.div_ceil(1024));
        if let Some(p) = &self.producer {
            let _ = writeln!(o, "  application  {p} (as the document declares it)");
        }
        if let Some(t) = &self.title {
            let _ = writeln!(o, "  title        {t}");
        }
        if let Some(a) = &self.author {
            let _ = writeln!(o, "  author       {a}");
        }
        if let Some(m) = &self.modified {
            let _ = writeln!(o, "  modified     {m}");
        }
        let p = &self.package;
        let _ = writeln!(
            o,
            "  package      {} parts, {} KiB expanded, worst compression ratio {:.0}:1",
            p.entries,
            p.expanded_bytes.div_ceil(1024),
            p.largest_ratio
        );
        let c = &self.content;
        let _ = writeln!(
            o,
            "  content      {} paragraphs ({} headings), {} tables, {} pictures, {} equations, {} footnotes",
            c.paragraphs, c.headings, c.tables, c.pictures, c.equations, c.footnotes
        );
        let extra: Vec<String> = [
            (c.embedded_font_parts, "embedded font parts"),
            (c.comments, "comments"),
            (c.tracked_changes, "tracked changes"),
            (c.merged_cells, "merged cells"),
            (c.content_controls, "content controls"),
            (c.text_boxes, "text boxes"),
            (c.charts, "charts or diagrams"),
            (c.embedded_objects, "embedded objects"),
            (c.endnotes, "endnotes"),
            (c.fields, "fields"),
        ]
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
        if !extra.is_empty() {
            let _ = writeln!(o, "               {}", extra.join(", "));
        }
        let _ = writeln!(
            o,
            "  links        {} hyperlinks, {} other external",
            self.hyperlinks,
            self.external.len()
        );
        match &self.source {
            None => {
                let _ =
                    writeln!(o, "  source       none embedded (not a portable mdpack document, or stripped)");
            }
            Some(s) => {
                let _ = writeln!(
                    o,
                    "  source       {} in {} ({} files, {} KiB){}",
                    s.markdown,
                    s.part,
                    s.files,
                    s.archive_bytes.div_ceil(1024),
                    s.generator.as_ref().map(|g| format!(", written by {g}")).unwrap_or_default()
                );
                let _ = writeln!(
                    o,
                    "  integrity    archive digest ok, source digest {}",
                    if s.source_digest_ok { "ok" } else { "MISMATCH" }
                );
                let _ = writeln!(
                    o,
                    "  edited       {} (body {}, notes/headers/styles {}); {} of {} block bookmarks present",
                    yes(s.edited),
                    yes(s.body_edited),
                    yes(s.other_parts_edited),
                    s.bookmarked,
                    s.blocks
                );
            }
        }
        let r = &self.recovery;
        let _ = writeln!(o, "  recovery     {}: {}", r.mode, r.summary);
        if r.mode == "blocked" {
            let _ = writeln!(
                o,
                "               {}",
                if r.best_effort_works {
                    "`mdpack unpack --best-effort` recovers it with a report"
                } else {
                    "best effort fails too; `mdpack unpack --original` restores the packed snapshot"
                }
            );
        }
        for f in r.findings.iter().filter(|f| f.level > Level::Info).take(12) {
            let _ = writeln!(o, "    {:?}: {}", f.level, f.message);
        }
        for n in &self.notes {
            let _ = writeln!(o, "  note         {n}");
        }
        o
    }
}
