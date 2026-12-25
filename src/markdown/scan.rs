//! Finds every reference to a file, with the exact bytes to replace.
//!
//! The Markdown parser decides what is a link and what is code; this module only
//! locates the destination inside the range the parser reports. A second, linear
//! pass over the remaining plain text finds two forms that CommonMark rejects:
//! Typora's paths with unescaped spaces and Obsidian's `![[…]]` embeds.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;

use pulldown_cmark::{CowStr, Event, LinkType, Tag, TagEnd};

use super::html::{self, Token};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    /// Images, video, audio.
    Media,
    /// Ordinary links.
    Link,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    /// Valid CommonMark (inline or reference definition).
    Markdown,
    /// Typora's unescaped spaces: `![a](my dir/x.png)`.
    Lenient,
    /// Obsidian's `![[x.png|300]]`.
    Embed,
    /// An HTML attribute.
    Html,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AssetRef<'a> {
    pub kind: RefKind,
    pub syntax: Syntax,
    /// Destination without quotes or `<>`: exactly the bytes to replace.
    pub range: Range<usize>,
    /// The whole construct, e.g. `![alt](dest "title")`.
    pub full: Range<usize>,
    /// Destination with escapes and entities resolved.
    pub dest: Cow<'a, str>,
}

/// All references outside code and math, sorted by position.
pub fn scan(text: &str) -> Vec<AssetRef<'_>> {
    let start = super::front_matter::split(text).map_or(0, |(_, end)| end);
    let mut refs = scan_body(&text[start..]);
    for r in &mut refs {
        r.range = r.range.start + start..r.range.end + start;
        r.full = r.full.start + start..r.full.end + start;
    }
    refs
}

fn scan_body(text: &str) -> Vec<AssetRef<'_>> {
    let mut refs = Vec::new();
    // Ranges the lenient pass must not look into, sorted by start.
    let mut covered: Vec<Range<usize>> = Vec::new();
    let mut open: Vec<OpenLink<'_>> = Vec::new();
    let mut definitions: BTreeMap<usize, AssetRef<'_>> = BTreeMap::new();

    let mut events = super::events(text);
    while let Some((event, range)) = events.next() {
        match event {
            Event::Start(Tag::Image { link_type, dest_url, id, .. }) => {
                covered.push(range.clone());
                open.push(OpenLink::new(RefKind::Media, link_type, dest_url, id, range.start + 2));
                continue;
            }
            Event::Start(Tag::Link { link_type, dest_url, id, .. }) => {
                covered.push(range.clone());
                open.push(OpenLink::new(RefKind::Link, link_type, dest_url, id, range.start + 1));
                continue;
            }
            Event::End(TagEnd::Image | TagEnd::Link) => {
                if let Some(link) = open.pop() {
                    match link.link_type {
                        LinkType::Inline => refs.extend(link.locate_inline(text, range.clone())),
                        LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut => {
                            if let Some(def) = events.reference_definitions().get(&link.id) {
                                let entry = definitions.entry(def.span.start);
                                let kind = link.kind;
                                let found = entry
                                    .and_modify(|r| {
                                        if kind == RefKind::Media {
                                            r.kind = kind;
                                        }
                                    })
                                    .or_insert_with(|| {
                                        let dest = cow(link.dest);
                                        let range = locate_definition(text, def.span.clone(), &dest);
                                        AssetRef {
                                            kind,
                                            syntax: Syntax::Markdown,
                                            range: range.unwrap_or(0..0),
                                            full: def.span.clone(),
                                            dest,
                                        }
                                    });
                                debug_assert!(found.range.end <= text.len());
                            }
                        }
                        _ => {} // autolinks are remote
                    }
                }
            }
            Event::Start(Tag::HtmlBlock) => {
                covered.push(range.clone());
                html_refs(text, range.clone(), &mut refs);
            }
            Event::InlineHtml(_) => {
                covered.push(range.clone());
                html_refs(text, range.clone(), &mut refs);
            }
            Event::Start(Tag::CodeBlock(_))
            | Event::Code(_)
            | Event::InlineMath(_)
            | Event::DisplayMath(_) => covered.push(range.clone()),
            _ => {}
        }
        if let Some(link) = open.last_mut() {
            link.inner_end = link.inner_end.max(range.end);
        }
    }

    refs.extend(definitions.into_values().filter(|r| !r.range.is_empty()));
    plain_text_refs(text, &covered, &mut refs);
    refs.sort_by_key(|r| r.range.start);
    refs.dedup_by(|b, a| b.range.start < a.range.end);
    refs
}

/// Whether a file name is an image, video or audio file, judging by its extension.
pub fn is_media_name(name: &str) -> bool {
    #[rustfmt::skip]
    const MEDIA: &[&str] = &[
        "png", "jpg", "jpeg", "jfif", "gif", "bmp", "webp", "svg", "svgz", "tif", "tiff", "ico", "avif", "heic",
        "heif", "jxl", "emf", "wmf", "mp4", "m4v", "webm", "mov", "mkv", "ogv", "mp3", "wav", "m4a", "ogg", "flac",
        "aac", "opus",
    ];
    let name = name.split(['#', '?']).next().unwrap_or(name);
    name.rsplit_once('.').is_some_and(|(_, ext)| MEDIA.iter().any(|m| ext.eq_ignore_ascii_case(m)))
}

fn cow(s: CowStr<'_>) -> Cow<'_, str> {
    match s {
        CowStr::Borrowed(s) => Cow::Borrowed(s),
        other => Cow::Owned(other.into_string()),
    }
}

/// An image or link whose closing event has not arrived yet.
struct OpenLink<'a> {
    kind: RefKind,
    link_type: LinkType,
    dest: CowStr<'a>,
    id: CowStr<'a>,
    /// End of the last thing inside the label: the closing `]` comes after it.
    inner_end: usize,
}

impl<'a> OpenLink<'a> {
    fn new(kind: RefKind, link_type: LinkType, dest: CowStr<'a>, id: CowStr<'a>, inner_end: usize) -> Self {
        Self { kind, link_type, dest, id, inner_end }
    }

    /// Finds the destination of `[label](dest "title")` spanning `full`.
    fn locate_inline(self, text: &'a str, full: Range<usize>) -> Option<AssetRef<'a>> {
        if self.dest.is_empty() {
            return None;
        }
        let from = self.inner_end.min(full.end);
        let after = from + text[from..full.end].find("](")? + 2;
        let range = destination(text, after, full.end, true, &self.dest)?;
        Some(AssetRef { kind: self.kind, syntax: Syntax::Markdown, range, full, dest: cow(self.dest) })
    }
}

/// Finds the destination in `[label]: dest "title"` spanning `span`.
fn locate_definition(text: &str, span: Range<usize>, dest: &str) -> Option<Range<usize>> {
    let b = text.as_bytes();
    let mut i = span.start + 1;
    while i < span.end && b[i] != b']' {
        i += if b[i] == b'\\' { 2 } else { 1 };
    }
    if i + 1 >= span.end || b[i + 1] != b':' {
        return None;
    }
    destination(text, i + 2, span.end, false, dest)
}

/// Parses a CommonMark link destination at `from`. `expected` is what the parser
/// made of it; should the two disagree (a destination on the next line of a block
/// quote, say), it is searched for literally rather than replacing wrong bytes.
fn destination(text: &str, from: usize, end: usize, inline: bool, expected: &str) -> Option<Range<usize>> {
    let b = text.as_bytes();
    let mut i = from;
    while i < end && b[i].is_ascii_whitespace() {
        i += 1;
    }
    let angle = b.get(i) == Some(&b'<');
    if angle {
        i += 1;
    }
    let start = i;
    let mut depth = 0usize;
    while i < end {
        match b[i] {
            b'\\' if i + 1 < end && b[i + 1].is_ascii_punctuation() => i += 1,
            b'>' if angle => break,
            _ if angle => {}
            b' ' | b'\t' | b'\r' | b'\n' => break,
            b'(' => depth += 1,
            b')' if inline && depth == 0 => break,
            b')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    let found = start..i.min(end);
    let raw = &text[found.clone()];
    if raw == expected || (!raw.is_empty() && raw.contains(['\\', '&'])) {
        return Some(found);
    }
    let at = from + text[from..end].find(expected)?;
    Some(at..at + expected.len())
}

/// Attributes that name a file.
fn html_refs<'a>(text: &'a str, block: Range<usize>, refs: &mut Vec<AssetRef<'a>>) {
    use RefKind::{Link, Media};
    let src = &text[block.clone()];
    for (token, full) in html::tokenize(src) {
        let Token::Open(tag) = token else { continue };
        let full = block.start + full.start..block.start + full.end;
        for attr in &tag.attrs {
            let name = attr.name.to_ascii_lowercase();
            let kind = match (tag.name.to_ascii_lowercase().as_str(), name.as_str()) {
                ("img" | "source" | "video" | "audio" | "input" | "track", "src") | ("video", "poster") => {
                    Media
                }
                ("img" | "source", "srcset") => Media,
                ("a" | "area", "href") | ("embed" | "iframe", "src") | ("object", "data") => Link,
                _ => continue,
            };
            let mut push = |start: usize, end: usize| {
                let range = block.start + start..block.start + end;
                let dest = html::unescape(&text[range.clone()]);
                refs.push(AssetRef { kind, syntax: Syntax::Html, range, full: full.clone(), dest });
            };
            if name == "srcset" {
                for r in srcset_urls(attr.value) {
                    push(attr.range.start + r.start, attr.range.start + r.end);
                }
            } else {
                let lead = attr.value.len() - attr.value.trim_start().len();
                let url = attr.value.trim();
                if !url.is_empty() {
                    push(attr.range.start + lead, attr.range.start + lead + url.len());
                }
            }
        }
    }
}

/// URLs in `a.png 1x, b.png 2x`.
fn srcset_urls(value: &str) -> Vec<Range<usize>> {
    let b = value.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b',') {
            i += 1;
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        let url = value[start..i].trim_end_matches(',');
        if !url.is_empty() {
            out.push(start..start + url.len());
        }
        if url.len() == i - start {
            // A descriptor follows, up to the next comma.
            while i < b.len() && b[i] != b',' {
                i += 1;
            }
        }
    }
    out
}

/// Longest destination the lenient forms accept; keeps the scan linear.
const MAX_LENIENT: usize = 2048;

/// References in text that the Markdown parser did not recognise as such.
fn plain_text_refs<'a>(text: &'a str, covered: &[Range<usize>], refs: &mut Vec<AssetRef<'a>>) {
    let b = text.as_bytes();
    let mut covered = covered.iter().peekable();
    // Unmatched `[` on the current line.
    let mut brackets: Vec<usize> = Vec::new();
    // Position of the next `)`, looked up only when the scan has passed it.
    let mut next_close = 0;
    let mut i = 0;
    while i < b.len() {
        while let Some(r) = covered.next_if(|r| r.start <= i) {
            i = i.max(r.end);
        }
        let Some(&c) = b.get(i) else { break };
        match c {
            b'\\' => i += 1,
            b'\n' => brackets.clear(),
            b'[' => {
                let bang = i > 0 && b[i - 1] == b'!' && !escaped(b, i - 1);
                if bang
                    && b.get(i + 1) == Some(&b'[')
                    && let Some(r) = embed(text, i - 1)
                {
                    i = r.full.end;
                    refs.push(r);
                    continue;
                }
                brackets.push(i);
            }
            b']' => {
                let start = brackets.pop();
                if let (Some(start), Some(b'(')) = (start, b.get(i + 1)) {
                    if next_close < i + 2 {
                        next_close = text[i + 2..].find(')').map_or(usize::MAX, |n| i + 2 + n);
                    }
                    if next_close - i > MAX_LENIENT {
                        i += 1;
                        continue;
                    }
                    let bang = start > 0 && b[start - 1] == b'!' && !escaped(b, start - 1);
                    let kind = if bang { RefKind::Media } else { RefKind::Link };
                    if let Some((range, end)) = lenient_destination(text, i + 2, kind) {
                        let dest = Cow::Borrowed(&text[range.clone()]);
                        let full = start - usize::from(bang)..end;
                        refs.push(AssetRef { kind, syntax: Syntax::Lenient, range, full, dest });
                        i = end;
                        continue;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
}

/// Whether the byte at `i` is preceded by an odd number of backslashes.
fn escaped(b: &[u8], i: usize) -> bool {
    b[..i].iter().rev().take_while(|&&c| c == b'\\').count() % 2 == 1
}

/// `![[target|alias]]` starting at the `!`.
fn embed(text: &str, at: usize) -> Option<AssetRef<'_>> {
    let line = first_line(&text[at + 3..]);
    // The first bracket must be the closing one, which also keeps `![[![[…` linear.
    let inner = &line[..line.find(['[', ']'])?];
    if !line[inner.len()..].starts_with("]]") {
        return None;
    }
    let target = inner.split('|').next()?;
    let start = at + 3 + (target.len() - target.trim_start().len());
    let target = target.trim();
    if target.is_empty() {
        return None;
    }
    let kind = if is_media_name(target) { RefKind::Media } else { RefKind::Link };
    Some(AssetRef {
        kind,
        syntax: Syntax::Embed,
        range: start..start + target.len(),
        full: at..at + 3 + inner.len() + 2,
        dest: Cow::Borrowed(target),
    })
}

/// `path with spaces "title")` starting at `from`; returns the path and the end of
/// the construct. Everything up to the balanced `)` on the same line belongs to it.
fn lenient_destination(text: &str, from: usize, kind: RefKind) -> Option<(Range<usize>, usize)> {
    let line = first_line(&text[from..]);
    let mut depth = 0usize;
    let close = line.bytes().position(|c| {
        match c {
            b'(' => depth += 1,
            b')' if depth == 0 => return true,
            b')' => depth -= 1,
            _ => {}
        }
        false
    })?;
    let inside = &line[..close];
    let lead = inside.len() - inside.trim_start().len();
    let path = strip_title(inside.trim_start());
    // Without a space it would have been valid Markdown, had it been meant as a link.
    let plausible = path.contains(char::is_whitespace)
        && !path.starts_with('<')
        && (kind == RefKind::Media || names_a_file(path));
    plausible.then(|| (from + lead..from + lead + path.len(), from + close + 1))
}

/// Links are common in prose (`f[i](a, b)`), so demand something like `dir/x y.pdf`.
fn names_a_file(path: &str) -> bool {
    let path = path.split('#').next().unwrap_or(path);
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && (1..=8).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// The rest of the line, bounded in length.
fn first_line(s: &str) -> &str {
    let mut end = s.len().min(MAX_LENIENT);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    let s = &s[..end];
    &s[..s.find(['\r', '\n']).unwrap_or(s.len())]
}

/// Remove a trailing `"title"` / `'title'` (and surrounding whitespace).
fn strip_title(s: &str) -> &str {
    let t = s.trim_end();
    for q in ['"', '\''] {
        if t.len() > 1
            && t.ends_with(q)
            && let Some(open) = t[..t.len() - 1].rfind(q)
            && open > 0
            && t[..open].ends_with(char::is_whitespace)
        {
            return t[..open].trim_end();
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::RefKind::{Link, Media};
    use super::*;

    fn raw(text: &str) -> Vec<&str> {
        scan(text).into_iter().map(|r| &text[r.range]).collect()
    }

    fn kinds(text: &str) -> Vec<(&str, RefKind, Syntax)> {
        scan(text).into_iter().map(|r| (&text[r.range.clone()], r.kind, r.syntax)).collect()
    }

    #[test]
    fn inline_images_and_links() {
        assert_eq!(raw("![a](/x/y.png)"), ["/x/y.png"]);
        assert_eq!(raw(r#"text ![a](y.png "title") more"#), ["y.png"]);
        assert_eq!(raw("![a](<my file.png>)"), ["my file.png"]);
        assert_eq!(raw("![a [b]](p(1).png)"), ["p(1).png"]);
        assert_eq!(raw("![a](a.png) and ![b](b.png)"), ["a.png", "b.png"]);
        assert_eq!(raw("![](x.png) ![a \\] `](n)`]( y.png )"), ["x.png", "y.png"]);
        assert_eq!(raw("[**b** ![i](i.png) c](doc.pdf)"), ["i.png", "doc.pdf"]);
        assert_eq!(kinds("[l](a.pdf)"), [("a.pdf", Link, Syntax::Markdown)]);
    }

    #[test]
    fn destinations_keep_their_source_spelling() {
        let r = &scan(r"![a](a\_b\(1.png)")[0];
        assert_eq!(r.dest, "a_b(1.png");
        assert_eq!((r.range.clone(), r.full.clone()), (5..16, 0..17));
        assert_eq!(scan("[a](x&amp;y.pdf)")[0].dest, "x&y.pdf");
        assert_eq!(raw("> [a](\n> b.pdf)"), ["b.pdf"]);
        assert_eq!(raw("![a](\n  b.png\n  'T')"), ["b.png"]);
    }

    #[test]
    fn reference_definitions_that_are_used() {
        let t = "![x][pic] [y][Doc] [pic]\n\n[pic]: <my pic.png>\n  'T'\n[doc]: a.pdf\n[unused]: z.png\n";
        assert_eq!(kinds(t), [("my pic.png", Media, Syntax::Markdown), ("a.pdf", Link, Syntax::Markdown)]);
        assert_eq!(raw("![a\\]b]\n\n[a\\]b]: c.png"), ["c.png"]);
    }

    #[test]
    fn typora_unescaped_spaces() {
        let p = "/Users/me/Library/Application Support/typora-user-images/image-1.png";
        assert_eq!(kinds(&format!("![image-1]({p})")), [(p, Media, Syntax::Lenient)]);
        assert_eq!(raw(r#"- ![a](my dir/x.png "t t") b"#), ["my dir/x.png"]);
        assert_eq!(raw(r"![a](C:\Users\Me\AppData\i.png)"), [r"C:\Users\Me\AppData\i.png"]);
        assert_eq!(raw(r"![a](C:\Program Files (x86)\i.png)"), [r"C:\Program Files (x86)\i.png"]);
        assert_eq!(kinds("[doc `c`](my file.pdf)"), [("my file.pdf", Link, Syntax::Lenient)]);
        let r = &scan("x ![a](b c.png) y")[0];
        assert_eq!(r.full, 2..15);
    }

    #[test]
    fn obsidian_embeds() {
        let t = "a ![[pic one.png|300]] ![[Other note#Part]] [[x.png]]";
        assert_eq!(
            kinds(t),
            [("pic one.png", Media, Syntax::Embed), ("Other note#Part", Link, Syntax::Embed)]
        );
        assert_eq!(scan(t)[0].full, 2..22);
    }

    #[test]
    fn not_references() {
        for t in [
            "![broken(a.png)",
            "![a](unterminated file.png",
            r"\![a](b c) \[x](y z.png)",
            "f[i](a, b) and [0](x y)",
            "`![a](b.png)` $![a](b c.png)$",
            "```\n![a](b.png)\n![a](b c.png) ![[x.png]]\n```",
            "    ![a](b c.png)",
            "<!-- ![a](b c.png) <img src=x.png> -->",
            "---\ncover: ![a](b c.png)\n---\n",
            "[]() ![]( )",
        ] {
            assert!(raw(t).is_empty(), "{t:?} gave {:?}", raw(t));
        }
    }

    #[test]
    fn html_attributes() {
        assert_eq!(raw(r#"<img src="/a/b.png" alt="x" style="zoom:50%;" />"#), ["/a/b.png"]);
        assert_eq!(raw("x <IMG SRC='b.png'>"), ["b.png"]);
        assert_eq!(raw("<img alt=x src=b.png width=3>"), ["b.png"]);
        assert_eq!(raw("<p>\n<img\n  alt='a'\n  src='multi line.png'\n>\n</p>"), ["multi line.png"]);
        assert!(raw(r#"<img data-src="x.png">"#).is_empty());
        assert_eq!(
            raw(r#"<img src="a.png" srcset="b.png 1x, c.png 2x,d.png">"#),
            ["a.png", "b.png", "c.png", "d.png"]
        );
        let t =
            r#"<video poster="p.jpg" src="v.mp4"></video><a href="d.pdf"><iframe src="f.html"></iframe></a>"#;
        assert_eq!(
            kinds(t).iter().map(|k| (k.0, k.1)).collect::<Vec<_>>(),
            [("p.jpg", Media), ("v.mp4", Media), ("d.pdf", Link), ("f.html", Link)]
        );
        assert_eq!(scan("<img src='a&amp;b.png'>")[0].dest, "a&b.png");
    }

    #[test]
    fn long_hostile_lines_stay_fast() {
        for unit in ["[](a b", "![[", "[[](a", "![a](b c(", "\\"] {
            let t = unit.repeat(20_000);
            let started = std::time::Instant::now();
            assert!(scan(&t).is_empty());
            assert!(started.elapsed().as_secs() < 10, "{unit}");
        }
    }
}
