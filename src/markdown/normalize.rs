//! Rewrites what Typora accepts but CommonMark rejects, before DOCX parsing.
//!
//! * image and link paths with unescaped spaces, and `![[embeds]]`;
//! * `$$` blocks, whose lines CommonMark may take for lists or headings;
//! * `**强调：**中文`, where the flanking rules assume spaces between words;
//! * optionally `\(…\)` and `\[…\]`.
//!
//! The result differs from the source by a list of small edits, from which
//! offsets can be mapped back to source lines.

use crate::config::Config;
use std::borrow::Cow;
use std::cell::OnceCell;
use std::ops::Range;

use pulldown_cmark::{Event, Tag};

use super::front_matter;
use super::scan::{self, AssetRef, Syntax};
use crate::text::{is_cjk, is_cjk_punctuation, is_punctuation};

#[derive(Debug)]
pub struct Normalized<'a> {
    pub text: Cow<'a, str>,
    source: &'a str,
    /// (offset in `text`, offset in `source`) after each edit, ascending.
    anchors: Vec<(usize, usize)>,
    newlines: OnceCell<Vec<usize>>,
}

impl Normalized<'_> {
    /// 1-based line in the original source for a byte offset in `self.text`.
    pub fn line(&self, offset: usize) -> usize {
        let offset = self.source_offset(offset);
        let newlines = self.newlines.get_or_init(|| {
            self.source.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i).collect()
        });
        newlines.partition_point(|&n| n < offset) + 1
    }

    /// Offset in the original source.
    pub fn source_offset(&self, offset: usize) -> usize {
        let i = self.anchors.partition_point(|a| a.0 <= offset);
        let (out, src) = if i == 0 { (0, 0) } else { self.anchors[i - 1] };
        let next = self.anchors.get(i).map_or(self.source.len(), |a| a.1);
        (src + (offset - out)).min(next)
    }
}

/// `tex_delimiters` also accepts `\(…\)` and `\[…\]` as math.
pub fn normalize<'a>(source: &'a str, cfg: &Config) -> Normalized<'a> {
    let tex_delimiters = cfg.math.tex_delimiters;
    normalize_with_config(source, &scan::scan(source), tex_delimiters, Some(&cfg.syntax))
}

#[derive(Debug)]
struct Edit {
    range: Range<usize>,
    text: Cow<'static, str>,
}

#[cfg(test)]
fn normalize_with<'a>(source: &'a str, refs: &[AssetRef<'_>], tex_delimiters: bool) -> Normalized<'a> {
    normalize_with_config(source, refs, tex_delimiters, None)
}

fn normalize_with_config<'a>(
    source: &'a str,
    refs: &[AssetRef<'_>],
    tex_delimiters: bool,
    syntax: Option<&crate::config::Syntax>,
) -> Normalized<'a> {
    let body = front_matter::split(source).map_or(0, |(_, end)| end);
    let mut edits = Vec::new();
    paths(source, refs, &mut edits);
    let emphasis = emphasis_edits(source, body);
    let tex = tex_delimiters && (source.contains("\\[") || source.contains("\\("));
    if !emphasis.is_empty() || tex || source[body..].contains("$$") || syntax.is_some() {
        let map = Map::new(source, body);
        let math = math_blocks(source, body, &map, tex, &mut edits);
        if tex {
            inline_tex(source, body, &map, &math, &mut edits);
        }
        if let Some(syntax) = syntax {
            extra_markup(source, body, &map, &math, &mut edits);
            extensions(source, body, &map, &math, refs, syntax, &mut edits);
        }
        let mut code = Cursor::new(&map.opaque);
        let mut math = Cursor::new(&math);
        let mut dests = refs.iter().map(|r| r.range.clone()).collect::<Vec<_>>();
        dests.sort_by_key(|r| r.start);
        let mut dests = Cursor::new(&dests);
        edits.extend(
            emphasis
                .into_iter()
                .filter(|&at| !code.contains(at) && !math.contains(at) && !dests.contains(at))
                .map(
                    // An empty comment is invisible, but punctuation to the flanking rules.
                    |at| Edit { range: at..at, text: Cow::Borrowed("<!---->") },
                ),
        );
    }
    apply(source, edits)
}

fn apply(source: &str, mut edits: Vec<Edit>) -> Normalized<'_> {
    let mut anchors = Vec::with_capacity(edits.len());
    let mut text = Cow::Borrowed(source);
    if !edits.is_empty() {
        edits.sort_by_key(|e| (e.range.start, e.range.end));
        let mut out = String::with_capacity(source.len() + edits.len() * 8);
        let mut last = 0;
        for e in edits {
            if e.range.start < last {
                continue; // inside an earlier edit
            }
            out.push_str(&source[last..e.range.start]);
            out.push_str(&e.text);
            last = e.range.end;
            anchors.push((out.len(), last));
        }
        out.push_str(&source[last..]);
        text = Cow::Owned(out);
    }
    Normalized { text, source, anchors, newlines: OnceCell::new() }
}

/// Sorted ranges, queried at ascending positions.
struct Cursor<'r> {
    ranges: &'r [Range<usize>],
    next: usize,
    /// Largest end among the ranges that start at or before the last position.
    reach: usize,
}

impl<'r> Cursor<'r> {
    fn new(ranges: &'r [Range<usize>]) -> Self {
        Self { ranges, next: 0, reach: 0 }
    }

    fn contains(&mut self, at: usize) -> bool {
        while let Some(r) = self.ranges.get(self.next).filter(|r| r.start <= at) {
            self.reach = self.reach.max(r.end);
            self.next += 1;
        }
        at < self.reach
    }
}

/// Where the source must not be touched, from a first parse.
struct Map {
    /// Code, math and HTML.
    opaque: Vec<Range<usize>>,
    /// Code and math, not HTML.
    code_math: Vec<Range<usize>>,
    /// Code and HTML blocks only.
    blocks: Vec<Range<usize>>,
    items: Vec<Range<usize>>,
}

impl Map {
    fn new(source: &str, body: usize) -> Self {
        let mut map =
            Self { opaque: Vec::new(), code_math: Vec::new(), blocks: Vec::new(), items: Vec::new() };
        let options = super::options() - pulldown_cmark::Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
        for (event, r) in pulldown_cmark::Parser::new_ext(&source[body..], options).into_offset_iter() {
            let r = body + r.start..body + r.end;
            match event {
                Event::Start(Tag::CodeBlock(_)) => {
                    map.opaque.push(r.clone());
                    map.blocks.push(r.clone());
                    map.code_math.push(r);
                }
                Event::Start(Tag::HtmlBlock) => {
                    map.opaque.push(r.clone());
                    map.blocks.push(r);
                }
                Event::Code(_) | Event::InlineMath(_) | Event::DisplayMath(_) => {
                    map.opaque.push(r.clone());
                    map.code_math.push(r);
                }
                Event::InlineHtml(_) => map.opaque.push(r),
                Event::Start(Tag::Item) => map.items.push(r),
                _ => {}
            }
        }
        map
    }
}

// Markup the native parser does not recognize. Keep HTML-contained SVG as
// image markup, including its original content encoded losslessly.
fn extra_markup(source: &str, body: usize, map: &Map, math: &[Range<usize>], edits: &mut Vec<Edit>) {
    let mut ranges = map.code_math.clone();
    ranges.extend_from_slice(math);
    ranges.sort_by_key(|r| r.start);
    let mut protected = Cursor::new(&ranges);
    let mut at = body;
    for line in source[body..].split_inclusive('\n') {
        let p = prefix(line);
        let trimmed = &line[p.len..];
        let count = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&count)
            && trimmed[count..].chars().next().is_some_and(is_cjk)
            && !protected.contains(at + p.len)
        {
            let offset = at + p.len + count;
            edits.push(Edit { range: offset..offset, text: Cow::Borrowed(" ") });
        }
        at += line.len();
    }
    inline_notes(source, body, &ranges, edits);
    if !source[body..].contains("<svg") {
        return;
    }
    let mut protected = Cursor::new(&ranges);
    let mut stack = Vec::new();
    for (token, range) in super::html::tokenize(&source[body..]) {
        let start = body + range.start;
        let end = body + range.end;
        if protected.contains(start) {
            continue;
        }
        match token {
            super::html::Token::Open(tag) if tag.is("svg") && !tag.self_closing => stack.push(start),
            super::html::Token::Close(name) if name.eq_ignore_ascii_case("svg") => {
                if let Some(start) = stack.pop()
                    && stack.is_empty()
                {
                    let mut image = String::from("<img alt=\"SVG\" src=\"data:image/svg+xml,");
                    use std::fmt::Write;
                    for byte in source[start..end].bytes() {
                        let _ = write!(image, "%{byte:02X}");
                    }
                    image.push_str("\"/>");
                    edits.push(Edit { range: start..end, text: Cow::Owned(image) });
                }
            }
            _ => {}
        }
    }
}

fn inline_notes(source: &str, body: usize, ranges: &[Range<usize>], edits: &mut Vec<Edit>) {
    let mut opaque = Cursor::new(ranges);
    let mut at = body;
    let mut definitions = String::new();
    while let Some(i) = source[at..].find("^[") {
        let start = at + i;
        at = start + 2;
        if opaque.contains(start)
            || source[..start].bytes().rev().take_while(|&b| b == b'\\').count() % 2 != 0
        {
            continue;
        }
        let tail = source[at..].split('\n').next().unwrap_or("");
        let mut depth = 1;
        let mut escape = false;
        let mut end = None;
        for (i, c) in tail.char_indices() {
            if escape {
                escape = false;
                continue;
            }
            match c {
                '\\' => escape = true,
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(len) = end else {
            continue;
        };
        if len == 0 {
            continue;
        }
        let note = &tail[..len];
        let mut label = format!("mdpack-inline-{start}");
        while source.contains(&format!("[^{label}]")) {
            label.push('x');
        }
        definitions.push_str(&format!("\n\n[^{label}]: {note}\n"));
        edits.push(Edit { range: start..at + len + 1, text: Cow::Owned(format!("[^{label}]")) });
        at += len + 1;
    }
    if !definitions.is_empty() {
        let eof = source.len();
        edits.push(Edit { range: eof..eof, text: Cow::Owned(definitions) });
    }
}

// Extensions operate on source text only, never code, existing math, HTML or asset
// destinations. Delimiters are paired on the same line to avoid consuming prose.
fn extensions(
    source: &str,
    body: usize,
    map: &Map,
    math: &[Range<usize>],
    refs: &[AssetRef<'_>],
    cfg: &crate::config::Syntax,
    edits: &mut Vec<Edit>,
) {
    let mut protected = map.opaque.clone();
    protected.extend_from_slice(math);
    protected.extend(refs.iter().map(|r| r.range.clone()));
    protected.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for r in protected {
        if let Some(last) = merged.last_mut().filter(|last| r.start <= last.end) {
            last.end = last.end.max(r.end);
        } else {
            merged.push(r);
        }
    }
    let mut pos = body;
    let mut next = 0;
    let mut line_end = body;
    while pos < source.len() {
        while merged.get(next).is_some_and(|r| r.end <= pos) {
            next += 1;
        }
        if let Some(r) = merged.get(next).filter(|r| r.start <= pos) {
            pos = r.end;
            continue;
        }
        let limit = merged.get(next).map_or(source.len(), |r| r.start);
        if pos >= line_end {
            line_end = source[pos..].find('\n').map_or(source.len(), |n| pos + n);
        }
        let end = line_end.min(limit);
        let Some(offset) = source[pos..end].find(['=', ':', '$', '\\', '^', '~']) else {
            pos = if end == limit { end } else { end + 1 };
            continue;
        };
        pos += offset;
        let text = &source[pos..end];
        let c = text.chars().next().unwrap();
        if c == '\\' {
            pos += 1;
            if pos < limit {
                pos += source[pos..].chars().next().unwrap().len_utf8();
            }
            continue;
        }
        if cfg.highlight && text.starts_with("==") {
            if let Some((i, inner)) = find_delimiter(&text[2..], "==") {
                if !inner.trim().is_empty()
                    && !inner.starts_with(char::is_whitespace)
                    && !inner.ends_with(char::is_whitespace)
                {
                    edits.push(Edit { range: pos..pos + 2, text: Cow::Borrowed("<mark>") });
                    let close = pos + 2 + i;
                    edits.push(Edit { range: close..close + 2, text: Cow::Borrowed("</mark>") });
                    pos = close + 2;
                    continue;
                }
            }
        }
        if (c == '^' && cfg.superscript) || (c == '~' && cfg.subscript) {
            let delimiter = if c == '^' { "^" } else { "~" };
            let prev = source[..pos].chars().next_back();
            if !text[1..].starts_with(c) && prev != Some(c) && prev != Some('[') {
                if let Some((i, inner)) = find_delimiter(&text[1..], delimiter) {
                    let close = pos + i + 1;
                    if !inner.is_empty()
                        && !inner.contains(['[', ']', '<', '>'])
                        && !inner.chars().any(char::is_whitespace)
                        && source[close + 1..].chars().next() != Some(c)
                    {
                        let (open, end) = if c == '^' { ("<sup>", "</sup>") } else { ("<sub>", "</sub>") };
                        edits.push(Edit { range: pos..pos + 1, text: Cow::Borrowed(open) });
                        edits.push(Edit { range: close..close + 1, text: Cow::Borrowed(end) });
                        pos = close + 1;
                        continue;
                    }
                }
            }
        }
        if cfg.emoji && c == ':' {
            if let Some(i) = text[1..].find(':').filter(|i| *i <= 64) {
                let name = &text[1..1 + i];
                if name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'+') {
                    if let Some(emoji) = emojis::get_by_shortcode(name) {
                        edits.push(Edit {
                            range: pos..pos + i + 2,
                            text: Cow::Owned(emoji.as_str().to_owned()),
                        });
                        pos += i + 2;
                        continue;
                    }
                }
            }
        }
        if cfg.loose_math && c == '$' && !text.starts_with("$$") {
            if let Some((i, inner)) = find_delimiter(&text[1..], "$") {
                let trimmed = inner.trim();
                // Whitespace at either edge is the explicit Typora extension.
                // Currency-only strings are still left alone.
                if !trimmed.is_empty()
                    && trimmed != inner
                    && trimmed.chars().any(|x| x.is_alphabetic() || "\\=+-*/^_{}".contains(x))
                {
                    let close = pos + i + 1;
                    edits.push(Edit { range: pos..close + 1, text: Cow::Owned(format!("${trimmed}$")) });
                    pos = close + 1;
                    continue;
                }
            }
        }
        pos += c.len_utf8();
    }
}

fn find_delimiter<'a>(s: &'a str, delim: &str) -> Option<(usize, &'a str)> {
    s.match_indices(delim)
        .find(|(pos, _)| s[..*pos].bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 0)
        .map(|(pos, _)| (pos, &s[..pos]))
}

// --- paths ----------------------------------------------------------------

fn paths(source: &str, refs: &[AssetRef<'_>], edits: &mut Vec<Edit>) {
    for r in refs {
        let raw = &source[r.range.clone()];
        let writable = !raw.is_empty() && !raw.contains(['<', '>', '\n']);
        match r.syntax {
            Syntax::Lenient if writable => {
                edits.push(Edit { range: r.range.clone(), text: Cow::Owned(angled(raw)) });
            }
            Syntax::Embed if writable => {
                let alias =
                    source[r.range.end..r.full.end].trim_end_matches(']').strip_prefix('|').unwrap_or("");
                let mut text = String::new();
                if is_image(raw) {
                    // `|300` is understood as a size by the parser.
                    let size = !alias.is_empty() && alias.bytes().all(|b| b.is_ascii_digit() || b == b'x');
                    text.push_str("![");
                    if size {
                        text.push('|');
                    }
                    text.push_str(alias);
                } else {
                    text.push('[');
                    text.push_str(if alias.is_empty() { raw } else { alias });
                }
                text.push_str("](");
                text.push_str(&angled(raw));
                text.push(')');
                edits.push(Edit { range: r.full.clone(), text: Cow::Owned(text) });
            }
            // `C:\_a\b.png`: a backslash before punctuation is an escape in Markdown.
            Syntax::Markdown
                if writable && is_windows_path(raw) && source[..r.range.start].ends_with('(') =>
            {
                edits.push(Edit { range: r.range.clone(), text: Cow::Owned(angled(raw)) });
            }
            _ => {}
        }
    }
}

fn is_windows_path(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\'
}

fn angled(raw: &str) -> String {
    format!("<{}>", raw.replace('\\', "\\\\"))
}

fn is_image(path: &str) -> bool {
    let path = path.split(['#', '?']).next().unwrap_or("");
    let ext = path.rsplit_once('.').map_or("", |(_, e)| e).to_ascii_lowercase();
    #[rustfmt::skip]
    const IMAGES: &[&str] = &[
        "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "tif", "tiff", "avif", "heic", "ico", "emf", "wmf",
    ];
    IMAGES.contains(&ext.as_str())
}

// --- math -----------------------------------------------------------------

/// Quotation and list markers at the start of a line.
#[derive(Debug, Default, Clone, Copy)]
struct Prefix {
    len: usize,
    quotes: usize,
    lists: usize,
    /// Columns of indentation directly before the content.
    indent: usize,
}

fn prefix(line: &str) -> Prefix {
    let b = line.as_bytes();
    let mut p = Prefix::default();
    loop {
        let spaces = b[p.len..].iter().take_while(|c| matches!(c, b' ' | b'\t')).count();
        p.indent = spaces;
        p.len += spaces;
        let rest = &b[p.len..];
        let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        let marker = match rest.first() {
            Some(b'>') => {
                p.quotes += 1;
                p.len += 1;
                continue;
            }
            Some(b'-' | b'*' | b'+') => 1,
            Some(_) if (1..=9).contains(&digits) && matches!(rest.get(digits), Some(b'.' | b')')) => {
                digits + 1
            }
            _ => return p,
        };
        if !matches!(rest.get(marker), Some(b' ' | b'\t')) {
            return p;
        }
        p.lists += 1;
        p.len += marker;
    }
}

/// The prefix for a further line in the same containers: markers become spaces.
fn continuation(prefix: &str) -> String {
    prefix.chars().map(|c| if matches!(c, '>' | '\t') { c } else { ' ' }).collect()
}

/// Turn `$$` blocks that span lines into fenced `math` blocks, which protects
/// their content. Returns the ranges taken.
fn math_blocks(source: &str, body: usize, map: &Map, tex: bool, edits: &mut Vec<Edit>) -> Vec<Range<usize>> {
    const FENCE: &str = "~~~~~~math";
    let mut taken = Vec::new();
    let mut code = Cursor::new(&map.blocks);
    let mut items = Cursor::new(&map.items);
    let mut pos = body;
    // Per delimiter: no closing line exists before this offset.
    let mut hopeless = [0usize; 2];
    while pos < source.len() {
        let end = source[pos..].find('\n').map_or(source.len(), |i| pos + i + 1);
        let line = &source[pos..end];
        let start = pos;
        pos = end;
        if !line.contains("$$") && !(tex && line.contains("\\[")) {
            continue;
        }
        let p = prefix(line);
        let content = &line[p.len..];
        let (kind, open, close) = if content.starts_with("$$") {
            (0, "$$", "$$")
        } else if tex && content.starts_with("\\[") {
            (1, "\\[", "\\]")
        } else {
            continue;
        };
        let at = start + p.len;
        let in_item = items.contains(at) || p.lists > 0;
        if code.contains(at)
            || content[open.len()..].contains(close)
            || at < hopeless[kind]
            || (p.indent > 3 && !in_item)
        {
            continue;
        }
        let Some((close_line, close_end)) = closing_line(source, end, p.quotes, close, &mut hopeless[kind])
        else {
            continue;
        };
        let first = content[open.len()..].trim_end();
        let next_prefix = continuation(&line[..p.len]);
        let mut opening = FENCE.to_owned();
        if !first.is_empty() {
            opening.push('\n');
            opening.push_str(&next_prefix);
        }
        edits.push(Edit { range: at..at + open.len(), text: Cow::Owned(opening) });

        let text = source[close_line..close_end].trim_end();
        let mark = close_line + text.len() - close.len();
        let before = &source[close_line..mark];
        let cp = quote_prefix(before);
        let mut closing = String::new();
        if !before[cp..].trim().is_empty() {
            closing.push('\n');
            closing.push_str(&next_prefix);
        }
        closing.push_str("~~~~~~");
        edits.push(Edit { range: mark..mark + close.len(), text: Cow::Owned(closing) });
        taken.push(at..mark + close.len());
        pos = close_end;
    }
    taken
}

fn quote_prefix(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t', '>']).len()
}

/// The next line that ends with `close`, within the same quotation.
fn closing_line(
    source: &str,
    from: usize,
    quotes: usize,
    close: &str,
    hopeless: &mut usize,
) -> Option<(usize, usize)> {
    let mut pos = from;
    while pos < source.len() {
        let end = source[pos..].find('\n').map_or(source.len(), |i| pos + i + 1);
        let line = source[pos..end].trim_end();
        if quotes > 0 && line[..quote_prefix(line)].matches('>').count() < quotes {
            break;
        }
        if let Some(i) = line.find(close) {
            if i + close.len() == line.len() {
                return Some((pos, end));
            }
            break; // `$$` in the middle of a line: not a block
        }
        pos = end;
    }
    *hopeless = pos.max(from);
    None
}

/// `\(x\)` to `$x$`, single-line `\[x\]` to `$$x$$`.
fn inline_tex(source: &str, body: usize, map: &Map, math: &[Range<usize>], edits: &mut Vec<Edit>) {
    let bytes = source.as_bytes();
    let mut opaque = Cursor::new(&map.opaque);
    let mut math = Cursor::new(math);
    let mut pos = body;
    let mut paragraph_end = body;
    let mut hopeless = [0usize; 2];
    while let Some(i) = source[pos..].find('\\') {
        let at = pos + i;
        pos = at + 2;
        let (close, mark) = match bytes.get(at + 1) {
            Some(b'(') => ("\\)", "$"),
            Some(b'[') => ("\\]", "$$"),
            _ => {
                if pos > source.len() || !source.is_char_boundary(pos) {
                    pos = at + 1;
                }
                continue;
            }
        };
        if opaque.contains(at) || math.contains(at) || at < hopeless[usize::from(mark == "$$")] {
            continue;
        }
        if paragraph_end <= at {
            paragraph_end = source[at..].find("\n\n").map_or(source.len(), |i| at + i);
        }
        let Some(len) = source[pos..paragraph_end].find(close) else {
            // Nothing to pair with before the paragraph ends.
            hopeless[usize::from(mark == "$$")] = paragraph_end;
            continue;
        };
        let inner = &source[pos..pos + len];
        let trimmed = inner.trim();
        if !trimmed.is_empty() {
            let lead = pos + (inner.len() - inner.trim_start().len());
            let tail = lead + trimmed.len();
            edits.push(Edit { range: at..lead, text: Cow::Borrowed(mark) });
            edits.push(Edit { range: tail..pos + len + 2, text: Cow::Borrowed(mark) });
        }
        pos += len + 2;
    }
}

// --- emphasis -------------------------------------------------------------

/// Positions next to `*`, `**` and `~~` where a separator lets the delimiter
/// open or close although no space separates it from Chinese text.
fn emphasis_edits(source: &str, body: usize) -> Vec<usize> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = body;
    // Delimiters that may still be closed in this paragraph, by run length (`*`, `**`, `***`, `~~`).
    let mut open = [0u32; 4];
    let mut last = body;
    while let Some(step) = bytes[i..].iter().position(|b| matches!(b, b'*' | b'~' | b'\\')) {
        i += step;
        if bytes[i] == b'\\' {
            i += 2; // the next byte is escaped
            if i >= bytes.len() {
                break;
            }
            continue;
        }
        let start = i;
        while bytes.get(i) == Some(&bytes[start]) {
            i += 1;
        }
        let slot = match (bytes[start], i - start) {
            (b'~', 2) => 3,
            (b'*', n @ 1..=3) => n - 1,
            _ => continue,
        };
        if source[last..start].contains("\n\n") {
            open = [0; 4];
        }
        last = start;
        let prev = source[body..start].chars().next_back().unwrap_or('\n');
        let next = source[i..].chars().next().unwrap_or('\n');
        if !prev.is_whitespace() && open[slot] > 0 {
            open[slot] -= 1;
            let chinese = is_chinese(prev) || is_chinese(next);
            if chinese
                && is_punctuation(prev)
                && !next.is_whitespace()
                && !is_punctuation(next)
                && !opens(prev)
            {
                out.push(i);
            }
        } else if !next.is_whitespace() {
            open[slot] += 1;
        }
        let word = !prev.is_whitespace() && !is_punctuation(prev);
        if word && (is_chinese(prev) || is_chinese(next)) && (opens(next) || symmetric(next)) {
            out.push(start);
        }
    }
    out
}

fn is_chinese(c: char) -> bool {
    is_cjk(c) || is_cjk_punctuation(c)
}

/// Punctuation that starts something and therefore follows an opening delimiter.
fn opens(c: char) -> bool {
    matches!(
        c,
        '（' | '“'
            | '‘'
            | '「'
            | '『'
            | '《'
            | '〈'
            | '【'
            | '〔'
            | '［'
            | '｛'
            | '〖'
            | '('
            | '['
            | '{'
            | '<'
    )
}

/// Punctuation that may stand at either end of emphasized text.
fn symmetric(c: char) -> bool {
    matches!(c, '`' | '$' | '"' | '\'' | '—' | '…' | '#' | '@' | '&' | '\\' | '+' | '-' | '.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::ast::{BlockKind, Inline};
    use crate::markdown::parse::blocks;
    use crate::markdown::scan::RefKind;

    fn norm(s: &str) -> String {
        normalize_with(s, &[], true).text.into_owned()
    }

    fn lenient(source: &str, dest: &str, full: &str, syntax: Syntax) -> String {
        let find = |s: &str| {
            let i = source.find(s).unwrap();
            i..i + s.len()
        };
        let r = AssetRef {
            kind: RefKind::Media,
            syntax,
            range: find(dest),
            full: find(full),
            dest: Cow::Owned(dest.into()),
        };
        normalize_with(source, &[r], false).text.into_owned()
    }

    #[test]
    fn untouched_documents_are_not_copied() {
        let s = "# 标题\n\n正文 **重点**，*a* `**“x”**中`\n";
        assert!(matches!(normalize_with(s, &[], false).text, Cow::Borrowed(_)));
    }

    #[test]
    fn typora_and_obsidian_paths() {
        let s = "![a](/Application Support/x.png \"t\")";
        assert_eq!(
            lenient(s, "/Application Support/x.png", s, Syntax::Lenient),
            "![a](</Application Support/x.png> \"t\")"
        );
        assert_eq!(
            lenient("x ![[a b.png|300]] y", "a b.png", "![[a b.png|300]]", Syntax::Embed),
            "x ![|300](<a b.png>) y"
        );
        assert_eq!(lenient("![[n.md|笔记]]", "n.md", "![[n.md|笔记]]", Syntax::Embed), "[笔记](<n.md>)");
        assert_eq!(
            lenient("![](C:\\_a\\b.png)", "C:\\_a\\b.png", "![](C:\\_a\\b.png)", Syntax::Markdown),
            "![](<C:\\\\_a\\\\b.png>)"
        );
    }

    fn strong(s: &str) -> Vec<String> {
        fn walk(i: &[Inline<'_>], out: &mut Vec<String>) {
            for i in i {
                if let Inline::Styled { content, .. } = i {
                    out.push(crate::markdown::parse::plain_text(content));
                    walk(content, out);
                }
            }
        }
        let text = norm(s);
        let mut out = Vec::new();
        for b in blocks(&text, &Config::default()) {
            if let BlockKind::Paragraph(p) = b.kind {
                walk(&p, &mut out);
            }
        }
        out
    }

    #[test]
    fn chinese_emphasis() {
        assert_eq!(strong("**注意：**请看"), ["注意："]);
        assert_eq!(strong("中文**“强调”**中文"), ["“强调”"]);
        assert_eq!(strong("**甲：**乙**丙**丁"), ["甲：", "丙"]);
        assert_eq!(strong("（**重要**）与 ~~删除。~~后"), ["重要", "删除。"]);
        assert_eq!(strong("**`code`**中文，是*（斜体）*的"), ["code", "（斜体）"]);
        assert!(strong(r"\*\*注意：\*\*请").is_empty());
        assert!(strong("`**注意：**请`").is_empty());
    }

    fn maths(s: &str) -> Vec<String> {
        fn walk(b: &BlockKind<'_>, out: &mut Vec<String>) {
            match b {
                BlockKind::Math(t) => out.push(t.trim().to_owned()),
                BlockKind::Quote { blocks, .. } => blocks.iter().for_each(|b| walk(&b.kind, out)),
                BlockKind::List(l) => {
                    l.items.iter().flat_map(|i| &i.blocks).for_each(|b| walk(&b.kind, out));
                }
                BlockKind::Paragraph(p) => out.extend(p.iter().filter_map(|i| match i {
                    Inline::Math { tex, .. } => Some(format!("${}$", tex.trim())),
                    _ => None,
                })),
                _ => {}
            }
        }
        let text = norm(s);
        let mut out = Vec::new();
        blocks(&text, &Config::default()).for_each(|b| walk(&b.kind, &mut out));
        out
    }

    #[test]
    fn math_blocks_survive_markdown_syntax() {
        assert_eq!(maths("$$\na\n- b\n\n# c\n$$\n"), ["a\n- b\n\n# c"]);
        assert_eq!(maths("> $$\n> a\n> - b\n> $$\n> x"), ["a\n- b"]);
        assert_eq!(maths("- $$\n  a\n  = b\n  $$\n"), ["a\n= b"]);
        assert_eq!(maths("$$ a\n+ b $$\n"), ["a\n+ b"]);
        assert_eq!(maths("$$ a $$\n\nx\n\n```\n$$\n```\n$$\nb\n$$"), ["a", "b"]);
        assert_eq!(maths("$$\nnever closed\n\ntext $x$"), ["$x$"]);
    }

    #[test]
    fn works_with_the_real_scanner() {
        let n = normalize(
            "**图：**见 ![a](/Application Support/x y.png \"t\") 和 ![[b c.png|300]]",
            &Config::default(),
        );
        assert!(n.text.contains("](</Application Support/x y.png> \"t\")"), "{}", n.text);
        assert!(n.text.contains("![|300](<b c.png>)"), "{}", n.text);
    }

    #[test]
    fn tex_delimiters() {
        assert_eq!(maths("设 \\( x_1 \\) 与 `\\(y\\)`"), ["$x_1$"]);
        assert_eq!(maths("\\[ a = b \\]\n\n\\[\nc\n- d\n\\]\n"), ["a = b", "c\n- d"]);
        assert_eq!(normalize_with("\\[1\\]", &[], false).text, "\\[1\\]");
    }

    #[test]
    fn lines_are_those_of_the_source() {
        let s = "a\n$$ x\ny\n$$\n**注：**中\nend";
        let n = normalize_with(s, &[], false);
        assert_eq!(n.line(n.text.find("end").unwrap()), 6);
        assert_eq!(n.line(n.text.find('中').unwrap()), 5);
        assert_eq!(n.line(0), 1);
        assert_eq!(n.source_offset(n.text.len()), s.len());
    }
}
