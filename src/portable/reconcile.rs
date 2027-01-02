//! Source-aware reconciliation of an edited portable DOCX with its embedded Markdown.
//!
//! The embedded snapshot is typeset again, exactly as `mdpack docx --portable` did,
//! which gives the document as it was before anyone edited it, block by block and
//! with every block tied to its source span. The edited document is then aligned
//! with that rendering by content, with the bookmarks only as hints, so blocks that
//! an editor moved, copied, split, merged or stripped of bookmarks are still found.
//!
//! * A source block whose Word rendering is unchanged keeps its source byte for byte.
//! * A changed block is patched in place where the change is plain text: the
//!   characters typed, deleted, split or joined in Word are written into the
//!   original Markdown at the positions they render from, and everything else
//!   (emphasis markers, links, references, comments, math, spacing) stays.
//! * Anything else is written from the Word content, and so are new blocks.
//!
//! The result is typeset once more and compared with the edited document. A patch
//! that does not reproduce the edit is replaced by a rewrite, and whatever still
//! differs is reported block by block.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read, Seek};
use std::ops::Range;
use std::path::Path;
use std::time::{Duration, Instant};

use roxmltree::{Document, Node};
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};
use zip::ZipArchive;

use super::word::{
    self, Format, Piece, WordData, child, inlines, is_ignored, is_marker, numbering, style, val, w,
};
use super::{Manifest, err, read_text};
use crate::Result;
use crate::config::Config;
use crate::diag::Diagnostics;
use crate::docx::{self, SourceGroup};

const DIFF_TIME: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Informational: nothing lost.
    Info,
    /// Recovered, but not in the form the edit had in Word.
    Approximate,
    /// Part of the edit could not be carried into Markdown.
    Lossy,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Finding {
    pub level: Level,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub markdown: String,
    /// Source blocks kept byte for byte.
    pub reused: usize,
    /// Source blocks edited in place.
    pub patched: usize,
    /// Source blocks written again from Word.
    pub rewritten: usize,
    /// New blocks written from Word.
    pub inserted: usize,
    /// Source blocks removed in Word.
    pub deleted: usize,
    /// Edited footnotes.
    pub notes: usize,
    /// Blocks of the edited document that the recovered Markdown reproduces, of all.
    pub verified: (usize, usize),
    pub findings: Vec<Finding>,
}

impl Outcome {
    fn note(&mut self, level: Level, message: impl Into<String>) {
        self.findings.push(Finding { level, message: message.into() });
    }
}

/// The document typeset from a Markdown text, as a zip in memory.
struct Rendering {
    bytes: Vec<u8>,
    groups: Vec<SourceGroup>,
    notes: Vec<String>,
}

fn config(manifest: &Manifest) -> Result<Config> {
    let mut cfg = Config::parse(&manifest.config).map_err(|e| err(format!("embedded configuration: {e}")))?;
    cfg.toc.enabled |= manifest.toc;
    // Recovery compares the document structure, never loads the sender's fonts.
    cfg.font.embed = false;
    Ok(cfg)
}

fn render(source: &str, project: &Path, cfg: &Config, extras: &docx::Extras) -> Result<Rendering> {
    let text = crate::markdown::strip_bom(source);
    let bom = source.len() - text.len();
    let mut groups = Vec::new();
    let mut notes = Vec::new();
    let mut diag = Diagnostics::default();
    let (doc, _) = docx::convert_mapped(
        text,
        project,
        cfg.clone(),
        None,
        Cursor::new(Vec::new()),
        &mut diag,
        &mut groups,
        &mut notes,
        extras,
    )?;
    for g in &mut groups {
        g.start += bom;
    }
    Ok(Rendering { bytes: doc.into_inner(), groups, notes })
}

// ---------------------------------------------------------------- Word side

/// Top-level body blocks with the source group their bookmark names, if any.
struct Blocks<'a, 'i> {
    nodes: Vec<Node<'a, 'i>>,
    hints: Vec<Option<usize>>,
    toc: Vec<bool>,
}

fn is_toc(n: Node<'_, '_>) -> bool {
    if w(n, "sdt") {
        return n.descendants().any(|x| {
            w(x, "docPartGallery") && val(x, "val").is_some_and(|v| v.contains("Table of Contents"))
        });
    }
    w(n, "p") && {
        let s = style(n);
        s.starts_with("TOC") || s.starts_with("Contents") || s.eq_ignore_ascii_case("ContentsHeading")
    }
}

fn blocks<'a, 'i>(doc: &'a Document<'i>) -> Result<Blocks<'a, 'i>> {
    let body = doc.descendants().find(|n| w(*n, "body")).ok_or_else(|| err("Word document has no body"))?;
    let mut out = Blocks { nodes: Vec::new(), hints: Vec::new(), toc: Vec::new() };
    // (group, bookmark id) of the open source range.
    let mut active: Option<(usize, String)> = None;
    for n in body.children().filter(|n| n.is_element()) {
        if let Some(group) = is_marker(n) {
            active = Some((group, val(n, "id").unwrap_or("").to_owned()));
            continue;
        }
        if w(n, "bookmarkEnd") {
            if active.as_ref().is_some_and(|a| Some(a.1.as_str()) == val(n, "id")) {
                active = None;
            }
            continue;
        }
        if is_ignored(n) || w(n, "sectPr") {
            continue;
        }
        let start =
            n.descendants().find_map(|x| is_marker(x).map(|g| (g, val(x, "id").unwrap_or("").to_owned())));
        let ends: Vec<&str> =
            n.descendants().filter(|x| w(*x, "bookmarkEnd")).filter_map(|x| val(x, "id")).collect();
        let hint = start.as_ref().map(|s| s.0).or(active.as_ref().map(|a| a.0));
        out.nodes.push(n);
        out.hints.push(hint);
        out.toc.push(is_toc(n));
        if let Some(s) = start {
            active = (!ends.contains(&s.1.as_str())).then_some(s);
        } else if active.as_ref().is_some_and(|a| ends.contains(&a.1.as_str())) {
            active = None;
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Tok {
    Char(char, u32),
    Atom(String),
    Para(String),
    Open(String),
    Close,
}

#[derive(Default)]
struct Formats(HashMap<Format, u32>);
impl Formats {
    fn id(&mut self, f: Format) -> u32 {
        let next = self.0.len() as u32;
        *self.0.entry(f).or_insert(next)
    }
}

fn para_sig(p: Node<'_, '_>, d: &WordData) -> String {
    format!("{}:{:?}", style(p), numbering(p, d))
}

/// Tokens of one block, with `owner` recording the index of the block each token came from.
fn tokens(n: Node<'_, '_>, d: &WordData, f: &mut Formats, out: &mut Vec<Tok>) -> Result<()> {
    if w(n, "p") {
        out.push(Tok::Para(para_sig(n, d)));
        let mut pieces = Vec::new();
        inlines(n, d, None, &mut pieces)?;
        for piece in pieces {
            match piece {
                Piece::Text(format, s) => {
                    let id = f.id(format);
                    out.extend(s.chars().map(|c| Tok::Char(c, id)));
                }
                Piece::Other { signature, .. } => out.push(Tok::Atom(signature)),
            }
        }
    } else if w(n, "tbl") {
        out.push(Tok::Open("tbl".into()));
        for row in n.children().filter(|x| w(*x, "tr")) {
            out.push(Tok::Open("tr".into()));
            for cell in row.children().filter(|x| w(*x, "tc")) {
                let sig = format!("tc{}", word::cell_merge(cell));
                out.push(Tok::Open(sig));
                for c in cell.children().filter(|x| x.is_element() && !w(*x, "tcPr") && !is_ignored(*x)) {
                    tokens(c, d, f, out)?;
                }
                out.push(Tok::Close);
            }
            out.push(Tok::Close);
        }
        out.push(Tok::Close);
    } else if w(n, "sdt") && !is_toc(n) {
        if let Some(content) = child(n, "sdtContent") {
            for c in content.children().filter(|x| x.is_element() && !is_ignored(*x)) {
                tokens(c, d, f, out)?;
            }
        }
    } else {
        let mut raw = String::new();
        word::canonical(n, &mut raw);
        out.push(Tok::Atom(raw));
    }
    Ok(())
}

/// What a block says, ignoring whitespace runs and the edges of paragraphs.
fn loose(n: Node<'_, '_>, d: &WordData, f: &mut Formats) -> Result<String> {
    let mut toks = Vec::new();
    tokens(n, d, f, &mut toks)?;
    let mut out = String::new();
    let mut space = false;
    for t in toks {
        match t {
            Tok::Char(c, id) if c.is_whitespace() => {
                let _ = id;
                space = true;
            }
            Tok::Char(c, id) => {
                if space && !out.ends_with('\u{1}') {
                    out.push(' ');
                }
                space = false;
                out.push(c);
                out.push_str(&format!("\u{2}{id}\u{3}"));
            }
            Tok::Para(sig) => {
                space = false;
                let (style, rest) = sig.split_once(':').unwrap_or((sig.as_str(), ""));
                let kept = style.starts_with("Heading")
                    || matches!(
                        style,
                        "Title"
                            | "Subtitle"
                            | "Quote"
                            | "SourceCode"
                            | "Caption"
                            | "Equation"
                            | "Figure"
                            | "HorizontalRule"
                            | "Author"
                            | "Abstract"
                    );
                out.push_str(&format!("\u{1}P{}:{rest}\u{1}", if kept { style } else { "text" }));
            }
            other => {
                space = false;
                out.push('\u{1}');
                out.push_str(&format!("{other:?}"));
                out.push('\u{1}');
            }
        }
    }
    Ok(out)
}

/// Whether a block of the edited document reads like the recovered one once
/// the formulas the editor emptied stand for whatever the source has there.
fn emptied_alike(recovered: &str, edited: &str) -> bool {
    let marker = format!("\u{1}{:?}\u{1}", Tok::Atom(word::EMPTY_MATH.into()));
    if !edited.contains(&marker) {
        return false;
    }
    let mut rest = recovered;
    let mut parts = edited.split(marker.as_str()).peekable();
    let first = parts.next().unwrap_or("");
    let Some(r) = rest.strip_prefix(first) else { return false };
    rest = r;
    while let Some(part) = parts.next() {
        // Exactly one formula atom stands in for the emptied one.
        let Some(r) = rest.strip_prefix("\u{1}Atom(\"math:") else { return false };
        let Some(end) = r.find("\")\u{1}") else { return false };
        rest = &r[end + 3..];
        if parts.peek().is_none() {
            return rest == part;
        }
        let Some(r) = rest.strip_prefix(part) else { return false };
        rest = r;
    }
    false
}

fn preview(n: Node<'_, '_>) -> String {
    let text: String = n.descendants().filter(|x| w(*x, "t")).filter_map(|x| x.text()).collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = text.chars().take(48).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    if short.is_empty() { format!("<{}>", n.tag_name().name()) } else { format!("“{short}”") }
}

// ---------------------------------------------------------------- source side

#[derive(Debug, Clone, Copy)]
struct SrcChar {
    c: char,
    start: usize,
    end: usize,
    event: u32,
    /// Inside code, where text is not escaped.
    raw: bool,
}

#[derive(Default)]
struct SourceMap {
    chars: Vec<SrcChar>,
    tasks: Vec<(bool, Range<usize>)>,
}

/// Characters that typesetting or an editor's autocorrection may substitute.
fn class(c: char) -> char {
    match c {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{2032}' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{2033}' => '"',
        '\u{2010}' | '\u{2011}' | '\u{2013}' | '\u{2014}' => '-',
        '\u{00A0}' | '\u{2002}' | '\u{2003}' | '\u{2009}' | '\u{3000}' | '\t' | '\n' => ' ',
        c => c,
    }
}

#[derive(Clone, Copy, Debug)]
struct Fuzzy(char);
impl PartialEq for Fuzzy {
    fn eq(&self, other: &Self) -> bool {
        class(self.0) == class(other.0)
    }
}
impl Eq for Fuzzy {}
impl PartialOrd for Fuzzy {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Fuzzy {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        class(self.0).cmp(&class(other.0))
    }
}
impl std::hash::Hash for Fuzzy {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        class(self.0).hash(state);
    }
}

fn diff<T: Ord + std::hash::Hash>(a: &[T], b: &[T]) -> Vec<DiffOp> {
    capture_diff_slices_deadline(Algorithm::Myers, a, b, Some(Instant::now() + DIFF_TIME))
}

fn source_map(source: &str, cfg: &Config) -> SourceMap {
    use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
    let text = crate::markdown::strip_bom(source);
    let base =
        source.len() - text.len() + crate::markdown::front_matter::split(text).map_or(0, |(_, end)| end);
    let mut options = crate::markdown::options();
    if cfg.syntax.superscript {
        options.insert(Options::ENABLE_SUPERSCRIPT);
    }
    if cfg.syntax.subscript {
        options.insert(Options::ENABLE_SUBSCRIPT);
    }
    let mut map = SourceMap::default();
    let mut code_block = 0usize;
    for (index, (event, range)) in Parser::new_ext(&source[base..], options).into_offset_iter().enumerate() {
        let range = range.start + base..range.end + base;
        let event_id = index as u32;
        match event {
            Event::Start(Tag::CodeBlock(_)) => code_block += 1,
            Event::End(TagEnd::CodeBlock) => code_block = code_block.saturating_sub(1),
            Event::Text(t) => map_text(&mut map, source, &t, range, event_id, code_block > 0),
            Event::Code(t) => {
                if let Some(at) = source[range.clone()].find(&*t) {
                    let start = range.start + at;
                    map_text(&mut map, source, &t, start..start + t.len(), event_id, true);
                }
            }
            Event::SoftBreak => map.chars.push(SrcChar {
                c: ' ',
                start: range.start,
                end: range.end,
                event: event_id,
                raw: false,
            }),
            Event::HardBreak => map.chars.push(SrcChar {
                c: '\n',
                start: range.start,
                end: range.end,
                event: event_id,
                raw: false,
            }),
            Event::TaskListMarker(on) => map.tasks.push((on, range)),
            _ => {}
        }
    }
    map.chars.sort_by_key(|c| c.start);
    map.tasks.sort_by_key(|t| t.1.start);
    map
}

fn map_text(map: &mut SourceMap, source: &str, text: &str, range: Range<usize>, event: u32, raw: bool) {
    let Some(src) = source.get(range.clone()) else { return };
    if src == text {
        for (i, c) in src.char_indices() {
            let start = range.start + i;
            map.chars.push(SrcChar { c, start, end: start + c.len_utf8(), event, raw });
        }
        return;
    }
    // Escapes, entities and the like: align what was rendered with what was written.
    let have: Vec<(usize, char)> = src.char_indices().collect();
    let a: Vec<Fuzzy> = text.chars().map(Fuzzy).collect();
    let b: Vec<Fuzzy> = have.iter().map(|x| Fuzzy(x.1)).collect();
    for op in diff(&a, &b) {
        if let DiffOp::Equal { new_index, len, .. } = op {
            for (i, c) in &have[new_index..new_index + len] {
                let start = range.start + i;
                map.chars.push(SrcChar { c: *c, start, end: start + c.len_utf8(), event, raw });
            }
        }
    }
}

/// Where a block's own source ends: before trailing blank lines, reference
/// definitions and comment lines, which are kept whatever happens to the block.
fn core_end(source: &str, span: Range<usize>) -> usize {
    let text = &source[span.clone()];
    let mut end = text.len();
    loop {
        let body = &text[..end];
        let trimmed = body.trim_end_matches(['\n', '\r']);
        if trimmed.len() != body.len() {
            end = trimmed.len();
            continue;
        }
        let line_start = body.rfind('\n').map_or(0, |i| i + 1);
        let line = &body[line_start..];
        let t = line.trim();
        let indent = line.len() - line.trim_start().len();
        let definition = indent <= 3
            && t.starts_with('[')
            && !t.starts_with("[^")
            && t.find("]:").is_some_and(|i| i > 1 && !t[1..i].contains(']'));
        let comment = t.starts_with("<!--") && t.ends_with("-->");
        if line_start > 0 && (t.is_empty() || definition || comment) {
            end = line_start;
            continue;
        }
        break;
    }
    span.start + end
}

fn line_end(source: &str, at: usize, limit: usize) -> usize {
    source[at..limit].find('\n').map_or(limit, |i| at + i)
}

/// `"  - "`, `"1. "`, `"> "`: what starts the source line holding `at`, for a new line
/// of the same kind. A task box is left out.
fn line_prefix(source: &str, at: usize, floor: usize) -> Option<String> {
    let mut start = source[..at].rfind('\n').map_or(0, |i| i + 1);
    loop {
        let line = &source[start..line_end(source, start, source.len())];
        let lead = line.len() - line.trim_start_matches([' ', '\t', '>']).len();
        let rest = &line[lead..];
        let marker = if rest.starts_with(['-', '*', '+']) {
            1
        } else {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits > 0 && rest[digits..].starts_with(['.', ')']) { digits + 1 } else { 0 }
        };
        if marker > 0 && rest[marker..].starts_with([' ', '\t']) {
            return Some(format!("{} ", &line[..lead + marker]));
        }
        if start <= floor || start == 0 {
            return None;
        }
        start = source[..start - 1].rfind('\n').map_or(0, |i| i + 1);
        if start < floor {
            return None;
        }
    }
}

// ---------------------------------------------------------------- patching

struct Side<'t> {
    toks: &'t [Tok],
    /// Block (index into the side's node list) of every token.
    block: &'t [usize],
}

struct Patcher<'s> {
    source: &'s str,
    map: &'s SourceMap,
    groups: &'s [SourceGroup],
    /// Formulas the editor emptied, kept as in the source.
    emptied: std::cell::RefCell<std::collections::BTreeSet<usize>>,
}

/// Old tokens of a chunk with their source characters.
struct Mapped {
    chars: Vec<Option<usize>>,
    tasks: HashMap<usize, usize>,
    /// Source group of every old token.
    group: Vec<usize>,
}

impl Patcher<'_> {
    fn mapped(&self, old: &[Tok], group: Vec<usize>, span: Range<usize>) -> Mapped {
        let first = self.map.chars.partition_point(|c| c.start < span.start);
        let last = self.map.chars.partition_point(|c| c.start < span.end);
        let src: Vec<Fuzzy> = self.map.chars[first..last].iter().map(|c| Fuzzy(c.c)).collect();
        let (idx, word): (Vec<usize>, Vec<Fuzzy>) = old
            .iter()
            .enumerate()
            .filter_map(|(i, t)| if let Tok::Char(c, _) = t { Some((i, Fuzzy(*c))) } else { None })
            .unzip();
        let mut chars = vec![None; old.len()];
        for op in diff(&word, &src) {
            if let DiffOp::Equal { old_index, new_index, len } = op {
                for k in 0..len {
                    chars[idx[old_index + k]] = Some(first + new_index + k);
                }
            }
        }
        let boxes: Vec<usize> = old
            .iter()
            .enumerate()
            .filter(|(_, t)| matches!(t, Tok::Atom(s) if s.starts_with("checkbox:")))
            .map(|(i, _)| i)
            .collect();
        let tasks: Vec<usize> =
            (0..self.map.tasks.len()).filter(|&i| span.contains(&self.map.tasks[i].1.start)).collect();
        let tasks =
            if boxes.len() == tasks.len() { boxes.into_iter().zip(tasks).collect() } else { HashMap::new() };
        Mapped { chars, tasks, group }
    }

    fn src(&self, m: &Mapped, i: usize) -> Option<SrcChar> {
        m.chars.get(i).copied().flatten().map(|k| self.map.chars[k])
    }

    /// Source edits that turn the old tokens into the new ones, or `None` when a
    /// change is not plain text.
    fn plan(
        &self,
        old: &Side,
        new: &Side,
        m: &Mapped,
        span: Range<usize>,
        render: &mut dyn FnMut(&[usize], usize) -> Option<String>,
    ) -> Option<Vec<(Range<usize>, String)>> {
        let mut edits = Vec::new();
        let ops = diff(old.toks, new.toks);
        let mut i = 0;
        while i < ops.len() {
            if matches!(ops[i], DiffOp::Equal { .. }) {
                i += 1;
                continue;
            }
            let (a, c) = (ops[i].old_range().start, ops[i].new_range().start);
            let (mut b, mut d) = (ops[i].old_range().end, ops[i].new_range().end);
            while i + 1 < ops.len() && !matches!(ops[i + 1], DiffOp::Equal { .. }) {
                i += 1;
                b = ops[i].old_range().end;
                d = ops[i].new_range().end;
            }
            i += 1;
            edits.push(self.hunk(old, new, m, a..b, c..d, span.clone(), render)?);
        }
        edits.sort_by_key(|e| (e.0.start, e.0.end));
        if edits.windows(2).any(|x| x[0].0.end > x[1].0.start) {
            return None;
        }
        Some(edits)
    }

    #[allow(clippy::too_many_arguments)]
    fn hunk(
        &self,
        old: &Side,
        new: &Side,
        m: &Mapped,
        del: Range<usize>,
        ins: Range<usize>,
        span: Range<usize>,
        render: &mut dyn FnMut(&[usize], usize) -> Option<String>,
    ) -> Option<(Range<usize>, String)> {
        let o = &old.toks[del.clone()];
        let n = &new.toks[ins.clone()];
        // A ticked or cleared task box.
        if let ([Tok::Atom(a)], [Tok::Atom(b)]) = (o, n)
            && a.starts_with("checkbox:")
            && b.starts_with("checkbox:")
        {
            let task = *m.tasks.get(&del.start)?;
            let on = b == "checkbox:true";
            return Some((self.map.tasks[task].1.clone(), if on { "[x]" } else { "[ ]" }.into()));
        }
        let prev = del.start.checked_sub(1).and_then(|k| self.src(m, k).map(|s| (k, s)));
        let next = self.src(m, del.end).map(|s| (del.end, s));
        // A formula the editor emptied when it saved: the source keeps it.
        if let ([Tok::Atom(a)], [Tok::Atom(b)]) = (o, n)
            && a.starts_with("math:")
            && b == word::EMPTY_MATH
        {
            let at = prev.map(|(_, p)| p.end).or(next.map(|(_, q)| q.start)).unwrap_or(span.start);
            self.emptied.borrow_mut().insert(at);
            return Some((at..at, String::new()));
        }
        let fmt_of = |k: usize| match old.toks[k] {
            Tok::Char(_, f) => Some(f),
            _ => None,
        };
        // Joined paragraphs: the paragraph break between two characters is gone.
        if n.is_empty()
            && let [Tok::Para(_)] = o
            && let (Some((_, p)), Some((_, q))) = (prev, next)
        {
            let gap = &self.source[p.end..q.start];
            let ok = gap.contains('\n')
                && gap.split('\n').skip(1).all(|l| {
                    let l = l.trim_start_matches([' ', '\t', '>']);
                    l.is_empty() || line_marker(l).is_some_and(|k| l[k..].trim().is_empty())
                });
            return ok.then(|| (p.end..q.start, String::new()));
        }
        // Whole paragraphs removed after a character of the same chunk.
        if n.is_empty()
            && matches!(o.first(), Some(Tok::Para(_)))
            && del.end < old.toks.len() + 1
            && (del.end == old.toks.len() || matches!(old.toks[del.end], Tok::Para(_)))
            && let Some((_, p)) = prev
            && let Some(last) = (del.start..del.end).rev().find_map(|k| self.src(m, k))
        {
            let from = line_end(self.source, p.end, span.end);
            let to = line_end(self.source, last.end, span.end);
            return (from < to).then(|| (from..to, String::new()));
        }
        // Whole paragraphs inserted at a paragraph boundary: written from Word.
        if o.is_empty()
            && matches!(n.first(), Some(Tok::Para(_)))
            && (del.start == old.toks.len() || matches!(old.toks[del.start], Tok::Para(_)))
            && (ins.end == new.toks.len() || matches!(new.toks[ins.end], Tok::Para(_)))
            && let Some((k, p)) = prev
            && !p.raw
        {
            let mut blocks: Vec<usize> = new.block[ins.clone()].to_vec();
            blocks.dedup();
            let g = m.group[k];
            let text = render(&blocks, g)?;
            let at = line_end(self.source, p.end, span.end);
            let sep = match self.groups[g].kind.as_str() {
                "list" => "\n",
                "paragraph" | "heading" | "math" | "table" | "quote" => "\n\n",
                _ => return None,
            };
            if self.groups[g].kind == "quote" {
                return None;
            }
            return Some((at..at, format!("{sep}{text}")));
        }
        // Plain text, possibly with paragraph breaks of the same kind.
        if !o.iter().all(|t| matches!(t, Tok::Char(..)))
            || n.iter().any(|t| matches!(t, Tok::Atom(_) | Tok::Open(_) | Tok::Close))
        {
            return None;
        }
        let (range, anchor_tok, anchor) = if !o.is_empty() {
            let first = self.src(m, del.start)?;
            let last = self.src(m, del.end - 1)?;
            if (del.start..del.end).any(|k| self.src(m, k).is_none_or(|s| s.event != first.event)) {
                return None;
            }
            (first.start..last.end, del.start, first)
        } else {
            let wanted = n.iter().find_map(|t| if let Tok::Char(_, f) = t { Some(*f) } else { None });
            let starts_with_break = matches!(n.first(), Some(Tok::Para(_)));
            match (prev, next) {
                (Some((k, p)), _) if starts_with_break || wanted.is_none() || wanted == fmt_of(k) => {
                    (p.end..p.end, k, p)
                }
                (_, Some((k, q))) if !starts_with_break && wanted == fmt_of(k) => (q.start..q.start, k, q),
                _ => return None,
            }
        };
        let format = fmt_of(anchor_tok);
        if n.iter().any(|t| matches!(t, Tok::Char(_, f) if Some(*f) != format)) {
            return None;
        }
        // The paragraph the anchor sits in: a break must open one of the same kind.
        let para = old.toks[..=anchor_tok].iter().rev().find(|t| matches!(t, Tok::Para(_)));
        let group = &self.groups[m.group[anchor_tok]];
        let mut text = String::new();
        let mut segment = String::new();
        let flush = |text: &mut String, segment: &mut String| {
            if anchor.raw {
                text.push_str(segment);
            } else {
                text.push_str(&word::esc(segment));
            }
            segment.clear();
        };
        for t in n {
            match t {
                Tok::Char(c, _) => {
                    if anchor.raw && *c == '`' && group.kind != "code" {
                        return None;
                    }
                    segment.push(*c);
                }
                Tok::Para(sig) => {
                    if Some(t) != para || sig.starts_with("SourceCode") != (group.kind == "code") {
                        return None;
                    }
                    flush(&mut text, &mut segment);
                    let sep = match group.kind.as_str() {
                        "paragraph" => "\n\n".to_owned(),
                        "code" => "\n".to_owned(),
                        "list" => format!(
                            "\n{}",
                            line_prefix(
                                self.source,
                                anchor.start,
                                self.groups.get(m.group[anchor_tok]).map_or(0, |g| g.start)
                            )?
                        ),
                        _ => return None,
                    };
                    text.push_str(&sep);
                }
                _ => return None,
            }
        }
        if segment.contains('\n') && !anchor.raw {
            // A line break typed in Word is a hard break in Markdown.
            segment = segment.replace('\n', "\\\n");
            text.push_str(&word::esc(&segment).replace("\\\\\n", "\\\n"));
        } else {
            flush(&mut text, &mut segment);
        }
        Some((range, text))
    }
}

fn line_marker(l: &str) -> Option<usize> {
    if l.starts_with(['-', '*', '+']) {
        return Some(1);
    }
    let digits = l.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0 && l[digits..].starts_with(['.', ')'])).then_some(digits + 1)
}

// ---------------------------------------------------------------- reconciliation

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Label {
    Group(usize),
    Generated,
    New,
}

/// One piece of the recovered Markdown, in document order.
#[derive(Debug, Clone)]
enum Item {
    /// A source group, unchanged.
    Keep(usize),
    /// Consecutive source groups, edited: patched in place or written again.
    Edit { groups: Range<usize>, nodes: Vec<usize>, rewrite: bool },
    /// New Word content.
    Insert { nodes: Vec<usize> },
}

struct Notes {
    /// Current Word footnote id -> label, for the edited document.
    current: HashMap<String, String>,
    /// Footnote definitions to append for notes added in Word.
    added: Vec<(String, String)>,
    /// Edits inside footnote definition groups.
    edits: HashMap<usize, Vec<(Range<usize>, String)>>,
}

pub(super) struct Settings {
    pub best_effort: bool,
}

/// `None` when the snapshot does not typeset to what the manifest recorded (another
/// mdpack version wrote it): the caller then falls back to bookmark matching.
pub(super) fn reconcile<Rd: Read + Seek>(
    zip: &mut ZipArchive<Rd>,
    input: &Path,
    manifest: &Manifest,
    source: &str,
    project: &Path,
    settings: &Settings,
) -> Result<Option<Outcome>> {
    let cfg = config(manifest)?;
    let extras = docx::Extras::default();
    extras.links.targets.replace(manifest.link_targets.clone());
    let before = render(source, project, &cfg, &extras)?;
    if before.groups.len() != manifest.groups.len()
        || before
            .groups
            .iter()
            .zip(&manifest.groups)
            .any(|(a, b)| a.start != b.start || a.visible != b.visible)
    {
        if std::env::var_os("MDPACK_DEBUG").is_some() {
            eprintln!("snapshot groups differ; falling back to bookmarks");
        }
        return Ok(None);
    }
    let mut old_zip = ZipArchive::new(Cursor::new(before.bytes.as_slice()))?;
    let mut old_data = WordData::load(&mut old_zip)?;
    let old_xml = std::mem::take(&mut old_data.document);
    let old_doc = word::xml(&old_xml)?;
    // Fingerprints written by an older mdpack cannot be compared; the snapshot is
    // then trusted as typeset, and the final verification catches a difference.
    let older = manifest.fingerprint != word::FINGERPRINT;
    if !older {
        // Without labels, as when the manifest was written.
        for s in word::segments(&old_doc)? {
            if let Some(id) = s.id
                && manifest.group_hashes.get(&id) != Some(&word::fingerprint(&s.nodes, &old_data)?)
            {
                if std::env::var_os("MDPACK_DEBUG").is_some() {
                    eprintln!("snapshot group {id} renders differently; falling back to bookmarks");
                }
                return Ok(None);
            }
        }
    }
    let mut data = WordData::load(zip)?;
    let xml = std::mem::take(&mut data.document);
    let doc = word::xml(&xml)?;
    let mut out = Outcome::default();
    if older {
        out.note(Level::Info, "written by an older mdpack: blocks matched by content");
    }

    // Parts that do not come from the Markdown body.
    let tracked = doc.descendants().any(|n| w(n, "ins") || w(n, "del") || w(n, "moveFrom") || w(n, "moveTo"));
    if tracked {
        if !settings.best_effort {
            return Err(err(
                "the document has unresolved tracked changes: accept or reject them in Word, or unpack with --best-effort to accept them all",
            ));
        }
        out.note(Level::Approximate, "tracked changes were accepted: insertions kept, deletions dropped");
    }
    let aux = |z: &mut ZipArchive<Rd>| -> Result<(Vec<String>, bool)> { auxiliary(z) };
    let (current_aux, comments) = aux(zip)?;
    let (before_aux, _) = auxiliary(&mut old_zip)?;
    if current_aux.iter().any(|k| !k.starts_with("footnotes") && !before_aux.contains(k))
        || before_aux.iter().any(|k| !k.starts_with("footnotes") && !current_aux.contains(k))
    {
        let message = "headers or footers were changed in Word; they come from mdpack.toml and the front matter, so set them there";
        if !settings.best_effort {
            return Err(err(format!("{message} (or unpack with --best-effort to ignore the change)")));
        }
        out.note(Level::Lossy, message);
    }
    if comments {
        out.note(Level::Lossy, "Word comments are not carried into Markdown");
    }

    // Footnotes: labels by order of reference, then text edits.
    let notes = footnotes(
        zip,
        &mut old_zip,
        &doc,
        &old_doc,
        &before,
        source,
        &cfg,
        &data,
        &mut old_data,
        project,
        &mut out,
    )?;
    data.note_labels = notes.current.clone();
    data.assets = project_assets(project)?;
    old_data.assets = data.assets.clone();

    let old_blocks = blocks(&old_doc)?;
    let cur = blocks(&doc)?;
    let groups = &before.groups;
    let old_group: Vec<Option<usize>> = old_blocks.hints.clone();
    let mut group_nodes: HashMap<usize, Range<usize>> = HashMap::new();
    for (i, g) in old_group.iter().enumerate() {
        if let Some(g) = g {
            let r = group_nodes.entry(*g).or_insert(i..i);
            r.end = i + 1;
        }
    }
    let fps = |b: &Blocks, d: &WordData| -> Result<Vec<String>> {
        b.nodes.iter().map(|n| word::fingerprint(&[*n], d)).collect()
    };
    let mut old_fp = fps(&old_blocks, &old_data)?;
    let cur_fp = fps(&cur, &data)?;
    // Where mdpack wrote alternatives (equations for Word and for LibreOffice), the
    // editor kept one of them: match on whichever it kept.
    old_data.fallback.set(true);
    let fallback_fp = fps(&old_blocks, &old_data)?;
    old_data.fallback.set(false);
    {
        let current: HashSet<&str> = cur_fp.iter().map(String::as_str).collect();
        for (fp, alt) in old_fp.iter_mut().zip(&fallback_fp) {
            if fp != alt && !current.contains(fp.as_str()) && current.contains(alt.as_str()) {
                *fp = alt.clone();
            }
        }
    }
    // The contents is regenerated by editors: it never takes part in matching.
    let old_keep: Vec<usize> = (0..old_fp.len()).filter(|&i| !old_blocks.toc[i]).collect();
    let cur_keep: Vec<usize> = (0..cur_fp.len()).filter(|&i| !cur.toc[i]).collect();
    let a: Vec<&String> = old_keep.iter().map(|&i| &old_fp[i]).collect();
    let b: Vec<&String> = cur_keep.iter().map(|&i| &cur_fp[i]).collect();
    let mut matched: Vec<Option<usize>> = vec![None; cur_fp.len()];
    for op in diff(&a, &b) {
        if let DiffOp::Equal { old_index, new_index, len } = op {
            for k in 0..len {
                matched[cur_keep[new_index + k]] = Some(old_keep[old_index + k]);
            }
        }
    }
    // Copies and moves: an unmatched block identical to an original block.
    let mut by_fp: HashMap<&str, usize> = HashMap::new();
    for &i in &old_keep {
        by_fp.entry(old_fp[i].as_str()).or_insert(i);
    }
    for &i in &cur_keep {
        if matched[i].is_none()
            && let Some(&o) = by_fp.get(cur_fp[i].as_str())
            && old_group[o].is_some()
        {
            matched[i] = Some(o);
        }
    }
    if std::env::var_os("MDPACK_DEBUG").is_some() {
        for (i, item) in matched.iter().enumerate() {
            if item.is_none() && !cur.toc[i] {
                let g = cur.hints[i];
                let o = g.and_then(|g| group_nodes.get(&g)).map(|r| r.start);
                let sig = |n: Node, d: &WordData| {
                    if w(n, "p") {
                        word::paragraph_signature(n, d).unwrap_or_default()
                    } else {
                        n.descendants()
                            .filter(|x| w(*x, "p"))
                            .map(|x| word::paragraph_signature(x, d).unwrap_or_default())
                            .collect::<Vec<_>>()
                            .join("\n     | ")
                    }
                };
                eprintln!("UNMATCHED {i} hint {g:?}\n  new {}", sig(cur.nodes[i], &data));
                if let Some(o) = o {
                    eprintln!("  old {}", sig(old_blocks.nodes[o], &old_data));
                }
            }
        }
    }
    let mut labels: Vec<Label> = (0..cur.nodes.len())
        .map(|i| match matched[i] {
            Some(o) => old_group[o].map_or(Label::Generated, Label::Group),
            None => cur.hints[i]
                .filter(|g| groups.get(*g).is_some_and(|g| g.visible))
                .map_or(Label::New, Label::Group),
        })
        .collect();
    for (label, toc) in labels.iter_mut().zip(&cur.toc) {
        if *toc {
            *label = Label::Generated;
        }
    }
    // An unlabelled block between two blocks of one group belongs to it.
    for i in 0..labels.len() {
        if labels[i] != Label::New {
            continue;
        }
        let left = labels[..i].iter().rev().find(|l| matches!(l, Label::Group(_)));
        let right = labels[i + 1..].iter().find(|l| matches!(l, Label::Group(_)));
        if let (Some(Label::Group(x)), Some(Label::Group(y))) = (left, right)
            && x == y
        {
            labels[i] = Label::Group(*x);
        }
    }
    // Front matter: new blocks before the first source block, styled as the
    // generated title page, are edits to it.
    let first_body = labels.iter().position(|l| matches!(l, Label::Group(_))).unwrap_or(labels.len());
    let generated_styles: HashSet<&str> = (0..old_blocks.nodes.len())
        .filter(|&i| old_group[i].is_none() && w(old_blocks.nodes[i], "p"))
        .map(|i| style(old_blocks.nodes[i]))
        .collect();
    let front_edits: Vec<usize> = (0..first_body)
        .filter(|&i| {
            labels[i] == Label::New && w(cur.nodes[i], "p") && generated_styles.contains(style(cur.nodes[i]))
        })
        .collect();
    for &i in &front_edits {
        labels[i] = Label::Generated;
    }

    // Items in document order.
    let clean = |g: usize, nodes: &[usize]| -> bool {
        group_nodes.get(&g).is_some_and(|r| {
            nodes.len() == r.len() && nodes.iter().zip(r.clone()).all(|(&n, o)| matched[n] == Some(o))
        })
    };
    let mut items: Vec<Item> = Vec::new();
    let mut item_of: Vec<Option<usize>> = vec![None; cur.nodes.len()];
    let mut i = 0;
    let mut pending: Vec<usize> = Vec::new();
    let flush_pending =
        |items: &mut Vec<Item>, pending: &mut Vec<usize>, item_of: &mut Vec<Option<usize>>| {
            if pending.is_empty() {
                return;
            }
            let nodes = std::mem::take(pending);
            for &n in &nodes {
                item_of[n] = Some(items.len());
            }
            items.push(Item::Insert { nodes });
        };
    while i < cur.nodes.len() {
        match labels[i] {
            Label::Generated => i += 1,
            Label::New => {
                pending.push(i);
                i += 1;
            }
            Label::Group(g) => {
                let mut j = i;
                while j < cur.nodes.len() && labels[j] == Label::Group(g) {
                    j += 1;
                }
                let run: Vec<usize> = (i..j).collect();
                if clean(g, &run) && pending.is_empty() {
                    for &n in &run {
                        item_of[n] = Some(items.len());
                    }
                    items.push(Item::Keep(g));
                } else if clean(g, &run) {
                    flush_pending(&mut items, &mut pending, &mut item_of);
                    for &n in &run {
                        item_of[n] = Some(items.len());
                    }
                    items.push(Item::Keep(g));
                } else {
                    // New blocks just before an edited group join its edit.
                    let mut nodes = std::mem::take(&mut pending);
                    nodes.extend(run);
                    // Merge with a directly preceding edit of the previous group.
                    let last = items.len().saturating_sub(1);
                    if let Some(Item::Edit { groups: r, nodes: prev, .. }) = items.last_mut()
                        && r.end == g
                        && prev
                            .last()
                            .is_some_and(|&p| nodes.first().is_some_and(|&n| n == p + 1 || nodes[0] > p))
                    {
                        r.end = g + 1;
                        for &n in &nodes {
                            item_of[n] = Some(last);
                        }
                        prev.extend(nodes);
                    } else {
                        for &n in &nodes {
                            item_of[n] = Some(items.len());
                        }
                        items.push(Item::Edit { groups: g..g + 1, nodes, rewrite: false });
                    }
                }
                i = j;
            }
        }
    }
    // New blocks after an edit join it; otherwise they stand alone.
    if !pending.is_empty() {
        if let Some(Item::Edit { nodes, .. }) = items.last_mut()
            && nodes.last().is_some_and(|&p| p + 1 == pending[0])
        {
            let at = items.len() - 1;
            for &n in &pending {
                item_of[n] = Some(at);
            }
            if let Some(Item::Edit { nodes, .. }) = items.last_mut() {
                nodes.extend(std::mem::take(&mut pending));
            }
        } else {
            flush_pending(&mut items, &mut pending, &mut item_of);
        }
    }
    // A new run standing where groups vanished is an edit of those groups.
    let used: HashSet<usize> = items
        .iter()
        .flat_map(|it| match it {
            Item::Keep(g) => *g..*g + 1,
            Item::Edit { groups, .. } => groups.clone(),
            Item::Insert { .. } => 0..0,
        })
        .collect();
    let visible = |g: usize| groups[g].visible && groups[g].kind != "toc";
    for k in 0..items.len() {
        let Item::Insert { nodes } = &items[k] else { continue };
        let left = items[..k].iter().rev().find_map(|it| match it {
            Item::Keep(g) => Some(*g),
            Item::Edit { groups, .. } => Some(groups.end - 1),
            Item::Insert { .. } => None,
        });
        let right = items[k + 1..].iter().find_map(|it| match it {
            Item::Keep(g) => Some(*g),
            Item::Edit { groups, .. } => Some(groups.start),
            Item::Insert { .. } => None,
        });
        let lo = left.map_or(0, |g| g + 1);
        let hi = right.unwrap_or(groups.len());
        if lo >= hi {
            continue;
        }
        let gone: Vec<usize> = (lo..hi).filter(|&g| visible(g)).collect();
        if !gone.is_empty()
            && gone.iter().all(|g| !used.contains(g))
            && (lo..hi).all(|g| !groups[g].visible || visible(g))
        {
            let (first, last) = (gone[0], *gone.last().unwrap());
            items[k] = Item::Edit { groups: first..last + 1, nodes: nodes.clone(), rewrite: false };
        }
    }

    // An edit over several groups whose blocks each still belong to one of them
    // in order is several edits: one group that cannot be patched (a numbered
    // equation) then leaves its neighbours patched in place.
    let mut split: Vec<Item> = Vec::with_capacity(items.len());
    let mut moved: Vec<usize> = Vec::with_capacity(items.len());
    let mut direct: Vec<(usize, usize)> = Vec::new();
    for item in items {
        if let Item::Edit { groups: r, nodes, rewrite: false } = &item
            && r.len() > 1
        {
            let owner: Vec<Option<usize>> = nodes
                .iter()
                .map(|&n| match labels[n] {
                    Label::Group(g) if r.contains(&g) => Some(g),
                    _ => None,
                })
                .collect();
            let ordered = owner.iter().all(Option::is_some) && owner.windows(2).all(|w| w[0] <= w[1]);
            if ordered && r.clone().all(|g| owner.contains(&Some(g))) {
                moved.push(split.len());
                for g in r.clone() {
                    let nodes: Vec<usize> =
                        nodes.iter().zip(&owner).filter(|(_, o)| **o == Some(g)).map(|(n, _)| *n).collect();
                    direct.extend(nodes.iter().map(|&n| (n, split.len())));
                    split.push(Item::Edit { groups: g..g + 1, nodes, rewrite: false });
                }
                continue;
            }
        }
        moved.push(split.len());
        split.push(item);
    }
    let mut items = split;
    for k in item_of.iter_mut() {
        *k = k.map(|i| moved[i]);
    }
    for (n, k) in direct {
        item_of[n] = Some(k);
    }

    let patcher = Patcher { source, map: &source_map(source, &cfg), groups, emptied: Default::default() };
    let span_of = |r: &Range<usize>| -> Range<usize> {
        let start = groups[r.start].start;
        let next = groups.get(r.end).map_or(source.len(), |g| g.start);
        start..core_end(source, groups[r.end - 1].start..next)
    };
    let tail_of = |g: usize| -> String {
        let next = groups.get(g + 1).map_or(source.len(), |x| x.start);
        source[core_end(source, groups[g].start..next)..next].to_owned()
    };

    let mut reader = Fallback::new(input, project);
    let mut rounds = 0;
    let mut text;
    let mut stats;
    loop {
        rounds += 1;
        let mut round = Outcome::default();
        let built = build(
            &items,
            &cur,
            &labels,
            groups,
            source,
            &patcher,
            &old_blocks,
            &old_data,
            &data,
            &group_nodes,
            project,
            &span_of,
            &tail_of,
            &notes,
            &front_edits,
            &mut reader,
            settings,
            &mut round,
        )?;
        text = built.0;
        let patched_items = built.1;
        stats = round;
        // Typeset what was recovered and compare it with the edited document.
        let after = render(&text, project, &cfg, &extras)?;
        let mut after_zip = ZipArchive::new(Cursor::new(after.bytes.as_slice()))?;
        let mut after_data = WordData::load(&mut after_zip)?;
        after_data.note_labels =
            after.notes.iter().enumerate().map(|(k, l)| ((k + 1).to_string(), l.clone())).collect();
        let after_doc = word::xml(&after_data.document)?;
        let after_blocks = blocks(&after_doc)?;
        let mut formats = Formats::default();
        let x: Vec<String> = (0..after_blocks.nodes.len())
            .filter(|&k| !after_blocks.toc[k])
            .map(|k| loose(after_blocks.nodes[k], &after_data, &mut formats))
            .collect::<Result<_>>()?;
        let mut y: Vec<String> =
            cur_keep.iter().map(|&k| loose(cur.nodes[k], &data, &mut formats)).collect::<Result<_>>()?;
        // A block whose formula the editor emptied reads as the recovered block
        // that has the source's formula in its place.
        for k in 0..y.len() {
            let near = |j: usize| j.abs_diff(k * x.len() / y.len().max(1));
            if let Some(j) = (0..x.len()).filter(|&j| emptied_alike(&x[j], &y[k])).min_by_key(|&j| near(j)) {
                y[k] = x[j].clone();
            }
        }
        // Empty paragraphs carry nothing back to Markdown; editors add and drop
        // them around page and section breaks.
        let empty = "\u{1}Ptext:None\u{1}";
        let x: Vec<String> = x.into_iter().filter(|s| s != empty).collect();
        let (keep_y, y): (Vec<usize>, Vec<String>) =
            y.into_iter().enumerate().filter(|(_, s)| s != empty).map(|(k, s)| (cur_keep[k], s)).unzip();
        let cur_keep = keep_y;
        let mut bad: Vec<usize> = Vec::new();
        let mut same_count = 0;
        for op in diff(&x, &y) {
            match op {
                DiffOp::Equal { len, .. } => same_count += len,
                DiffOp::Delete { new_index, .. } => {
                    bad.push(cur_keep[new_index.min(cur_keep.len().saturating_sub(1))])
                }
                _ => bad.extend(op.new_range().map(|k| cur_keep[k])),
            }
        }
        bad.sort_unstable();
        bad.dedup();
        if std::env::var_os("MDPACK_DEBUG").is_some() {
            for op in diff(&x, &y) {
                if !matches!(op, DiffOp::Equal { .. }) {
                    for k in op.old_range() {
                        eprintln!("VERIFY recovered {}", x[k].replace(['\u{1}', '\u{2}', '\u{3}'], "|"));
                    }
                    for k in op.new_range() {
                        eprintln!("VERIFY edited    {}", y[k].replace(['\u{1}', '\u{2}', '\u{3}'], "|"));
                    }
                }
            }
        }
        stats.verified = (same_count, cur_keep.len());
        let retry: HashSet<usize> =
            bad.iter().filter_map(|&n| item_of[n]).filter(|k| patched_items.contains(k)).collect();
        if retry.is_empty() || rounds >= 3 {
            for &n in bad.iter().take(20) {
                stats.note(
                    Level::Lossy,
                    format!("block {} {} does not round-trip exactly", n + 1, preview(cur.nodes[n])),
                );
            }
            if bad.len() > 20 {
                stats.note(Level::Lossy, format!("{} more blocks do not round-trip exactly", bad.len() - 20));
            }
            break;
        }
        for k in retry {
            if let Item::Edit { rewrite, .. } = &mut items[k] {
                *rewrite = true;
            }
        }
    }
    stats.findings.splice(0..0, out.findings);
    let emptied = patcher.emptied.borrow().len();
    if emptied > 0 {
        stats.note(
            Level::Approximate,
            format!(
                "{emptied} inline formula{} came back empty from the editor and {} kept as in the source",
                if emptied == 1 { "" } else { "s" },
                if emptied == 1 { "was" } else { "were" }
            ),
        );
    }
    stats.notes = notes.edits.len() + notes.added.len();
    stats.markdown = text;
    let lossy = stats.findings.iter().filter(|f| f.level == Level::Lossy).count();
    if lossy > 0 && !settings.best_effort {
        let list: Vec<String> = stats
            .findings
            .iter()
            .filter(|f| f.level == Level::Lossy)
            .map(|f| format!("  - {}", f.message))
            .collect();
        return Err(err(format!(
            "the Word edits cannot all be carried into Markdown exactly:\n{}\nUnpack with --best-effort to write what can be recovered with a report, or --original for the unedited project.",
            list.join("\n")
        )));
    }
    Ok(Some(stats))
}

/// The recovered text, and the items that were patched in place.
#[allow(clippy::too_many_arguments)]
fn build(
    items: &[Item],
    cur: &Blocks,
    labels: &[Label],
    groups: &[SourceGroup],
    source: &str,
    patcher: &Patcher,
    old: &Blocks,
    old_data: &WordData,
    data: &WordData,
    group_nodes: &HashMap<usize, Range<usize>>,
    project: &Path,
    span_of: &dyn Fn(&Range<usize>) -> Range<usize>,
    tail_of: &dyn Fn(usize) -> String,
    notes: &Notes,
    front: &[usize],
    reader: &mut Fallback,
    settings: &Settings,
    out: &mut Outcome,
) -> Result<(String, HashSet<usize>)> {
    let mut patched_items = HashSet::new();
    // Where each piece of output came from, to attach hidden groups.
    struct Piece2 {
        text: String,
        /// Source groups covered, for placing hidden groups and kept tails.
        covers: Vec<usize>,
        /// Source byte range it reproduces, when contiguous with the source.
        span: Option<Range<usize>>,
    }
    let mut pieces: Vec<Piece2> = Vec::new();
    let with_note_edits = |range: Range<usize>| -> String {
        let mut edits: Vec<&(Range<usize>, String)> = notes
            .edits
            .values()
            .flat_map(|e| e.iter())
            .filter(|(r, _)| r.start >= range.start && r.end <= range.end)
            .collect();
        edits.sort_by_key(|e| e.0.start);
        apply(source, range, &edits)
    };
    let mut consumed: HashSet<usize> = HashSet::new();
    for (k, item) in items.iter().enumerate() {
        match item {
            Item::Keep(g) => {
                let next = groups.get(g + 1).map_or(source.len(), |x| x.start);
                pieces.push(Piece2 {
                    text: with_note_edits(groups[*g].start..next),
                    covers: vec![*g],
                    span: Some(groups[*g].start..next),
                });
                out.reused += 1;
            }
            Item::Insert { nodes } => {
                let text = rewrite(nodes, cur, labels, groups, source, data, project, reader, settings, out)?;
                if !text.trim().is_empty() {
                    pieces.push(Piece2 { text, covers: Vec::new(), span: None });
                    out.inserted += 1;
                }
            }
            Item::Edit { groups: r, nodes, rewrite: forced } => {
                let span = span_of(r);
                let mut done = None;
                if !forced {
                    // Old tokens of the chunk's groups, new tokens of its blocks.
                    let mut f = Formats::default();
                    let (mut ot, mut ob, mut og) = (Vec::new(), Vec::new(), Vec::new());
                    for g in r.clone() {
                        if let Some(range) = group_nodes.get(&g) {
                            for o in range.clone() {
                                let before = ot.len();
                                tokens(old.nodes[o], old_data, &mut f, &mut ot)?;
                                ob.extend(std::iter::repeat_n(o, ot.len() - before));
                                og.extend(std::iter::repeat_n(g, ot.len() - before));
                            }
                        }
                    }
                    let (mut nt, mut nb) = (Vec::new(), Vec::new());
                    for &n in nodes {
                        let before = nt.len();
                        tokens(cur.nodes[n], data, &mut f, &mut nt)?;
                        nb.extend(std::iter::repeat_n(n, nt.len() - before));
                    }
                    let mapped = patcher.mapped(&ot, og, span.clone());
                    let mut render = |blocks: &[usize], g: usize| -> Option<String> {
                        let nodes: Vec<Node> = blocks.iter().map(|&b| cur.nodes[b]).collect();
                        word::render_nodes(&nodes, data, project, Some(&groups[g])).ok()
                    };
                    let old_side = Side { toks: &ot, block: &ob };
                    let new_side = Side { toks: &nt, block: &nb };
                    if let Some(edits) =
                        patcher.plan(&old_side, &new_side, &mapped, span.clone(), &mut render)
                    {
                        let mut all: Vec<&(Range<usize>, String)> = edits.iter().collect();
                        for e in notes.edits.values() {
                            all.extend(e.iter().filter(|(x, _)| x.start >= span.start && x.end <= span.end));
                        }
                        all.sort_by_key(|e| (e.0.start, e.0.end));
                        if all.windows(2).all(|x| x[0].0.end <= x[1].0.start) {
                            done = Some(apply(source, span.clone(), &all));
                        }
                    }
                }
                let last = r.end - 1;
                let next = groups.get(last + 1).map_or(source.len(), |x| x.start);
                if let Some(mut text) = done {
                    text.push_str(&tail_of(last));
                    for g in r.clone() {
                        consumed.insert(g);
                    }
                    pieces.push(Piece2 {
                        text,
                        covers: r.clone().collect(),
                        span: Some(groups[r.start].start..next),
                    });
                    patched_items.insert(k);
                    out.patched += r.clone().filter(|&g| groups[g].visible).count();
                } else {
                    let mut text =
                        rewrite(nodes, cur, labels, groups, source, data, project, reader, settings, out)?;
                    for g in r.clone() {
                        let t = tail_of(g);
                        if !t.trim().is_empty() {
                            text.push_str("\n\n");
                            text.push_str(t.trim_matches('\n'));
                        }
                    }
                    pieces.push(Piece2 {
                        text,
                        covers: r.clone().filter(|&g| groups[g].visible).collect(),
                        span: None,
                    });
                    out.rewritten += r.clone().filter(|&g| groups[g].visible).count();
                }
            }
        }
    }
    // Hidden groups (footnote definitions, contents markers) and the kept tails of
    // deleted groups go before the next surviving source group.
    let surviving: BTreeMap<usize, usize> = {
        let mut m = BTreeMap::new();
        for (k, p) in pieces.iter().enumerate() {
            for g in &p.covers {
                m.entry(*g).or_insert(k);
            }
        }
        m
    };
    let mut before: HashMap<Option<usize>, Vec<(usize, String)>> = HashMap::new();
    for (g, group) in groups.iter().enumerate() {
        if consumed.contains(&g) || surviving.contains_key(&g) {
            continue;
        }
        let next = groups.get(g + 1).map_or(source.len(), |x| x.start);
        let text = if !group.visible || group.kind == "toc" {
            with_note_edits(group.start..next)
        } else {
            // Deleted in Word: references and comments after it stay.
            out.deleted += 1;
            tail_of(g).trim_start_matches('\n').to_owned()
        };
        if text.trim().is_empty() {
            continue;
        }
        let at = surviving.range(g + 1..).next().map(|(_, k)| *k);
        before.entry(at).or_default().push((g, text));
    }
    let mut text = source[..groups.first().map_or(source.len(), |g| g.start)].to_owned();
    front_matter(&mut text, front, cur, old, data, out);
    let mut end = groups.first().map(|g| g.start);
    let push = |text: &mut String, piece: &str, span: Option<Range<usize>>, end: &mut Option<usize>| {
        let contiguous = span.as_ref().is_some_and(|s| Some(s.start) == *end);
        if !contiguous && !text.is_empty() && !text.ends_with("\n\n") {
            text.push_str(if text.ends_with('\n') { "\n" } else { "\n\n" });
        }
        text.push_str(piece);
        *end = span.map(|s| s.end);
    };
    for (k, p) in pieces.iter().enumerate() {
        if let Some(list) = before.remove(&Some(k)) {
            for (g, t) in list {
                let next = groups.get(g + 1).map_or(source.len(), |x| x.start);
                push(&mut text, &t, Some(groups[g].start..next), &mut end);
            }
        }
        push(&mut text, &p.text, p.span.clone(), &mut end);
    }
    if let Some(list) = before.remove(&None) {
        for (g, t) in list {
            let next = groups.get(g + 1).map_or(source.len(), |x| x.start);
            push(&mut text, &t, Some(groups[g].start..next), &mut end);
        }
    }
    for (label, body) in &notes.added {
        push(&mut text, &format!("[^{label}]: {body}\n"), None, &mut end);
    }
    // The file ends the way the source did, whatever group came last.
    let blank = |s: &str| s.len() - s.trim_end_matches(['\n', '\r', ' ', '\t']).len();
    if blank(&text) != blank(source) && !text.trim().is_empty() {
        let keep = text.len() - blank(&text);
        text.truncate(keep);
        text.push_str(&source[source.len() - blank(source)..]);
    }
    Ok((text, patched_items))
}

fn apply(source: &str, span: Range<usize>, edits: &[&(Range<usize>, String)]) -> String {
    let mut out = String::with_capacity(span.len());
    let mut at = span.start;
    for (r, t) in edits {
        out.push_str(&source[at..r.start]);
        out.push_str(t);
        at = r.end;
    }
    out.push_str(&source[at..span.end]);
    out
}

/// Markdown for Word blocks: mdpack's own reader first, which knows the source
/// group a block came from, then the general DOCX reader.
#[allow(clippy::too_many_arguments)]
fn rewrite(
    nodes: &[usize],
    cur: &Blocks,
    labels: &[Label],
    groups: &[SourceGroup],
    source: &str,
    data: &WordData,
    project: &Path,
    reader: &mut Fallback,
    settings: &Settings,
    out: &mut Outcome,
) -> Result<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut i = 0;
    while i < nodes.len() {
        let label = labels[nodes[i]];
        let mut j = i;
        while j < nodes.len() && labels[nodes[j]] == label {
            j += 1;
        }
        let run: Vec<Node> = nodes[i..j].iter().map(|&n| cur.nodes[n]).collect();
        let group = match label {
            Label::Group(g) => Some(g),
            _ => None,
        };
        match word::render_nodes(&run, data, project, group.map(|g| &groups[g])) {
            Ok(s) => parts.push(s),
            Err(e) => {
                let diagram = group.is_some_and(|g| {
                    groups[g].kind == "code" && crate::diagram::is_diagram(&groups[g].language)
                });
                let code = group.is_some_and(|g| matches!(groups[g].kind.as_str(), "code" | "math"));
                if diagram || code {
                    let g = group.unwrap();
                    let next = groups.get(g + 1).map_or(source.len(), |x| x.start);
                    let original = &source[groups[g].start..core_end(source, groups[g].start..next)];
                    let message = format!(
                        "an edited {} block was kept as in the source: {e}",
                        if diagram { "diagram" } else { &groups[g].kind }
                    );
                    if !settings.best_effort {
                        return Err(err(message));
                    }
                    out.note(Level::Lossy, message);
                    parts.push(original.to_owned());
                } else {
                    let (md, issues) = reader.blocks(&run)?;
                    for issue in issues {
                        let level = match issue.severity {
                            crate::wordread::Severity::Info => Level::Info,
                            crate::wordread::Severity::Approximate => Level::Approximate,
                            crate::wordread::Severity::Lossy => Level::Lossy,
                        };
                        out.note(level, issue.message);
                    }
                    out.note(Level::Info, format!("{} written by the general DOCX reader", preview(run[0])));
                    parts.push(md.trim_end().to_owned());
                }
            }
        }
        i = j;
    }
    Ok(parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n\n"))
}

/// The general reader, opened on first use.
struct Fallback<'p> {
    input: &'p Path,
    project: &'p Path,
    doc: Option<crate::wordread::Document>,
}
impl<'p> Fallback<'p> {
    fn new(input: &'p Path, project: &'p Path) -> Self {
        Self { input, project, doc: None }
    }
    fn blocks(&mut self, nodes: &[Node]) -> Result<(String, Vec<crate::wordread::Issue>)> {
        if self.doc.is_none() {
            let mut pkg = crate::ooxml::Package::open(std::fs::File::open(self.input)?)?;
            self.doc = Some(crate::wordread::Document::load(&mut pkg)?);
        }
        let doc = self.doc.as_ref().unwrap();
        let mut conv = crate::wordread::Converter::new(doc, crate::wordread::AssetSink::new(self.project));
        let md = conv.blocks(nodes)?;
        Ok((md, conv.take_issues()))
    }
}

/// Project files by content digest.
fn project_assets(project: &Path) -> Result<HashMap<String, String>> {
    let mut out = HashMap::new();
    let mut stack = vec![project.to_path_buf()];
    let mut budget = 20_000usize;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            budget = budget.saturating_sub(1);
            if budget == 0 {
                return Ok(out);
            }
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file()
                && path.extension().is_some_and(|e| {
                    let e = e.to_string_lossy().to_ascii_lowercase();
                    matches!(
                        e.as_str(),
                        "png"
                            | "jpg"
                            | "jpeg"
                            | "gif"
                            | "bmp"
                            | "webp"
                            | "svg"
                            | "tif"
                            | "tiff"
                            | "emf"
                            | "wmf"
                    )
                })
                && entry.metadata()?.len() <= 64 * 1024 * 1024
            {
                let rel = path.strip_prefix(project).unwrap_or(&path);
                let rel: Vec<String> =
                    rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                out.entry(super::digest(&std::fs::read(&path)?)).or_insert(rel.join("/"));
            }
        }
    }
    Ok(out)
}

/// Kinds of auxiliary parts with their semantic digests, and whether there are comments.
fn auxiliary<Rd: Read + Seek>(zip: &mut ZipArchive<Rd>) -> Result<(Vec<String>, bool)> {
    let rels = read_text(zip, "word/_rels/document.xml.rels", 16 * 1024 * 1024)?;
    let d = word::xml(&rels)?;
    let mut out = Vec::new();
    let mut comments = false;
    for n in d.root_element().children().filter(|n| n.is_element()) {
        let (Some(target), Some(kind)) = (n.attribute("Target"), n.attribute("Type")) else { continue };
        if n.attribute("TargetMode") == Some("External") {
            continue;
        }
        let name = ["footnotes", "endnotes", "header", "footer", "comments"]
            .into_iter()
            .find(|k| kind.ends_with(&format!("/{k}")));
        let Some(name) = name else { continue };
        let path = word::resolve_part("word/document.xml", target)?;
        let Ok(raw) = read_text(zip, &path, super::LIMIT) else { continue };
        let part = word::xml(&raw)?;
        let sig = word::auxiliary_semantics(part.root_element());
        if name == "comments" {
            comments |= part.descendants().any(|x| w(x, "comment"));
            continue;
        }
        if !sig.trim().is_empty() {
            out.push(format!("{name}:{}", super::digest(sig.as_bytes())));
        }
    }
    out.sort();
    out.dedup();
    Ok((out, comments))
}

fn footnote_part<Rd: Read + Seek>(zip: &mut ZipArchive<Rd>) -> Result<Option<String>> {
    let rels = read_text(zip, "word/_rels/document.xml.rels", 16 * 1024 * 1024)?;
    let d = word::xml(&rels)?;
    for n in d.root_element().children().filter(|n| n.is_element()) {
        if n.attribute("Type").is_some_and(|t| t.ends_with("/footnotes"))
            && n.attribute("TargetMode") != Some("External")
            && let Some(t) = n.attribute("Target")
        {
            let path = word::resolve_part("word/document.xml", t)?;
            return Ok(read_text(zip, &path, super::LIMIT).ok());
        }
    }
    Ok(None)
}

fn references(doc: &Document) -> Vec<String> {
    let mut seen = HashSet::new();
    doc.descendants()
        .filter(|n| w(*n, "footnoteReference"))
        .filter(|n| !n.ancestors().any(|a| w(a, "del") || w(a, "moveFrom")))
        .filter_map(|n| val(n, "id").map(str::to_owned))
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

fn note_nodes<'a, 'i>(doc: &'a Document<'i>, id: &str) -> Vec<Node<'a, 'i>> {
    doc.root_element()
        .children()
        .find(|n| w(*n, "footnote") && val(*n, "id") == Some(id))
        .map(|n| n.children().filter(|c| c.is_element() && !is_ignored(*c)).collect())
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn footnotes<Rd: Read + Seek>(
    zip: &mut ZipArchive<Rd>,
    old_zip: &mut ZipArchive<Cursor<&[u8]>>,
    doc: &Document,
    old_doc: &Document,
    before: &Rendering,
    source: &str,
    cfg: &Config,
    data: &WordData,
    old_data: &mut WordData,
    project: &Path,
    out: &mut Outcome,
) -> Result<Notes> {
    let mut notes = Notes { current: HashMap::new(), added: Vec::new(), edits: HashMap::new() };
    let old_labels: HashMap<String, String> =
        before.notes.iter().enumerate().map(|(k, l)| ((k + 1).to_string(), l.clone())).collect();
    old_data.note_labels = old_labels.clone();
    let old_refs = references(old_doc);
    let cur_refs = references(doc);
    if old_refs.is_empty() && cur_refs.is_empty() {
        return Ok(notes);
    }
    let (Some(old_xml), cur_xml) = (footnote_part(old_zip)?, footnote_part(zip)?) else {
        return Ok(notes);
    };
    let cur_xml = cur_xml.unwrap_or_default();
    let old_notes = word::xml(&old_xml)?;
    let cur_notes = if cur_xml.is_empty() { None } else { Some(word::xml(&cur_xml)?) };
    let mut formats = Formats::default();
    let sig = |nodes: &[Node], d: &WordData, f: &mut Formats| -> Result<String> {
        let mut s = String::new();
        for n in nodes {
            s.push_str(&loose(*n, d, f)?);
            s.push('\0');
        }
        Ok(s)
    };
    let old_sig: Vec<String> = old_refs
        .iter()
        .map(|id| sig(&note_nodes(&old_notes, id), old_data, &mut formats))
        .collect::<Result<_>>()?;
    let mut probe = WordData { note_labels: HashMap::new(), ..clone_data(data) };
    probe.note_labels.clear();
    let cur_sig: Vec<String> = match &cur_notes {
        Some(t) => {
            cur_refs.iter().map(|id| sig(&note_nodes(t, id), &probe, &mut formats)).collect::<Result<_>>()?
        }
        None => vec![String::new(); cur_refs.len()],
    };
    // Pair notes by order, preferring identical text.
    let mut pairs: Vec<(usize, Option<usize>)> = Vec::new();
    for op in diff(&old_sig, &cur_sig) {
        match op {
            DiffOp::Equal { old_index, new_index, len } => {
                pairs.extend((0..len).map(|k| (new_index + k, Some(old_index + k))));
            }
            DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                for k in 0..new_len {
                    pairs.push((new_index + k, (k < old_len).then_some(old_index + k)));
                }
            }
            DiffOp::Insert { new_index, new_len, .. } => {
                pairs.extend((0..new_len).map(|k| (new_index + k, None)))
            }
            DiffOp::Delete { .. } => {}
        }
    }
    let used: HashSet<String> = before.notes.iter().cloned().collect();
    let mut fresh = 1;
    let definition_group = |label: &str| -> Option<usize> {
        before.groups.iter().position(|g| {
            g.kind == "footnote"
                && source[g.start..]
                    .trim_start()
                    .strip_prefix("[^")
                    .and_then(|s| s.split_once("]:"))
                    .is_some_and(|(l, _)| l.to_lowercase() == label)
        })
    };
    let map = source_map(source, cfg);
    let patcher = Patcher { source, map: &map, groups: &before.groups, emptied: Default::default() };
    for (c, o) in pairs {
        let id = &cur_refs[c];
        let label = match o {
            Some(o) => old_labels.get(&old_refs[o]).cloned().unwrap_or_else(|| old_refs[o].clone()),
            None => loop {
                let l = format!("n{fresh}");
                fresh += 1;
                if !used.contains(&l) {
                    break l;
                }
            },
        };
        notes.current.insert(id.clone(), label.clone());
        let Some(cur_notes) = &cur_notes else { continue };
        let new_nodes = note_nodes(cur_notes, id);
        match o {
            Some(o) if old_sig[o] != cur_sig[c] => {
                let Some(g) = definition_group(&label) else {
                    out.note(
                        Level::Lossy,
                        format!("footnote [^{label}] was edited but its definition was not found"),
                    );
                    continue;
                };
                let next = before.groups.get(g + 1).map_or(source.len(), |x| x.start);
                let span = before.groups[g].start..core_end(source, before.groups[g].start..next);
                let old_nodes = note_nodes(&old_notes, &old_refs[o]);
                let mut f = Formats::default();
                let (mut ot, mut ob, mut nt, mut nb) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                for (k, n) in old_nodes.iter().enumerate() {
                    let at = ot.len();
                    tokens(*n, old_data, &mut f, &mut ot)?;
                    ob.extend(std::iter::repeat_n(k, ot.len() - at));
                }
                for (k, n) in new_nodes.iter().enumerate() {
                    let at = nt.len();
                    tokens(*n, data, &mut f, &mut nt)?;
                    nb.extend(std::iter::repeat_n(k, nt.len() - at));
                }
                let mapped = patcher.mapped(&ot, vec![g; ot.len()], span.clone());
                let mut none = |_: &[usize], _: usize| None;
                let edits = patcher.plan(
                    &Side { toks: &ot, block: &ob },
                    &Side { toks: &nt, block: &nb },
                    &mapped,
                    span.clone(),
                    &mut none,
                );
                let edits = match edits {
                    Some(e) => e,
                    None => {
                        let body = note_markdown(&new_nodes, data, project)?;
                        vec![(
                            span.clone(),
                            format!(
                                "[^{}]: {body}",
                                source[span.start..].trim_start()[2..]
                                    .split_once("]:")
                                    .map_or(label.as_str(), |x| x.0)
                            ),
                        )]
                    }
                };
                notes.edits.insert(g, edits);
            }
            Some(_) => {}
            None => {
                let body = note_markdown(&new_nodes, data, project)?;
                notes.added.push((label, body));
            }
        }
    }
    Ok(notes)
}

fn clone_data(d: &WordData) -> WordData {
    WordData {
        document: String::new(),
        rels: d.rels.clone(),
        media: d.media.clone(),
        numbered: d.numbered.clone(),
        auxiliary_hash: d.auxiliary_hash.clone(),
        note_labels: d.note_labels.clone(),
        assets: d.assets.clone(),
        fallback: d.fallback.clone(),
    }
}

fn note_markdown(nodes: &[Node], data: &WordData, project: &Path) -> Result<String> {
    let mut parts = Vec::new();
    for n in nodes.iter().filter(|n| w(**n, "p")) {
        let s = word::para(*n, data, project, None)?;
        if !s.trim().is_empty() {
            parts.push(s.trim().to_owned());
        }
    }
    Ok(parts.join("\n\n    "))
}

/// Title-page edits written into the YAML front matter where the old text occurs once.
fn front_matter(
    text: &mut String,
    front: &[usize],
    cur: &Blocks,
    old: &Blocks,
    data: &WordData,
    out: &mut Outcome,
) {
    if front.is_empty() {
        return;
    }
    let plain = |n: Node, d: &WordData| -> Option<String> {
        let mut pieces = Vec::new();
        inlines(n, d, None, &mut pieces).ok()?;
        let mut s = String::new();
        for p in pieces {
            match p {
                Piece::Text(_, t) => s.push_str(&t),
                Piece::Other { .. } => return None,
            }
        }
        Some(s)
    };
    // Generated blocks before the first source block that no longer appear.
    let mut taken = HashSet::new();
    for &i in front {
        let n = cur.nodes[i];
        let s = style(n);
        let Some(new) = plain(n, data) else {
            out.note(Level::Lossy, format!("title page edit {} has more than plain text", preview(n)));
            continue;
        };
        let candidate = (0..old.nodes.len()).find(|&k| {
            !taken.contains(&k) && old.hints[k].is_none() && w(old.nodes[k], "p") && style(old.nodes[k]) == s
        });
        let Some(k) = candidate else {
            out.note(
                Level::Lossy,
                format!("new title page text {} has no place in the front matter", preview(n)),
            );
            continue;
        };
        taken.insert(k);
        let Some(old_text) = plain(old.nodes[k], data).filter(|t| !t.trim().is_empty()) else { continue };
        let old_text = old_text.trim();
        let new = new.trim();
        if old_text == new {
            continue;
        }
        let end = text.len();
        let hits: Vec<usize> = text[..end].match_indices(old_text).map(|(at, _)| at).collect();
        let quote = hits.first().and_then(|&at| text[..at].chars().last());
        let safe = !new.contains('\n')
            && match quote {
                Some('"') => true,
                Some('\'') => true,
                _ => {
                    !new.contains(": ")
                        && !new.contains(" #")
                        && !new
                            .starts_with(['-', '[', '{', '!', '&', '*', '|', '>', '%', '@', '`', '"', '\''])
                }
            };
        if hits.len() == 1 && safe {
            let replacement = match quote {
                Some('"') => new.replace('\\', "\\\\").replace('"', "\\\""),
                Some('\'') => new.replace('\'', "''"),
                _ => new.to_owned(),
            };
            text.replace_range(hits[0]..hits[0] + old_text.len(), &replacement);
            out.note(Level::Info, format!("front matter updated: {}", preview(n)));
        } else {
            out.note(
                Level::Lossy,
                format!("title page edit {} could not be placed in the front matter", preview(n)),
            );
        }
    }
}
