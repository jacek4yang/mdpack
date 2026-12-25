//! Formatted text → Markdown: emphasis markers that CommonMark actually accepts,
//! escaping that leaves Chinese text alone, merged runs.

/// Inline formatting that has a Markdown (or Typora HTML) form.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fmt {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub highlight: bool,
    pub underline: bool,
    pub sup: bool,
    pub sub: bool,
    pub code: bool,
}

const ATTRS: usize = 7;
/// `**`-style markers; the rest are HTML tags.
const DELIMITED: usize = 4;

impl Fmt {
    fn get(&self, i: usize) -> bool {
        [self.bold, self.italic, self.strike, self.highlight, self.underline, self.sup, self.sub][i]
    }

    fn clear(&mut self, i: usize) {
        match i {
            0 => self.bold = false,
            1 => self.italic = false,
            2 => self.strike = false,
            3 => self.highlight = false,
            4 => self.underline = false,
            5 => self.sup = false,
            _ => self.sub = false,
        }
    }
}

fn marker(i: usize, open: bool, html: bool) -> &'static str {
    match (i, open, html) {
        (0, _, false) => "**",
        (1, _, false) => "*",
        (2, _, false) => "~~",
        (3, _, false) => "==",
        (0, true, true) => "<strong>",
        (0, false, true) => "</strong>",
        (1, true, true) => "<em>",
        (1, false, true) => "</em>",
        (2, true, true) => "<del>",
        (2, false, true) => "</del>",
        (3, true, true) => "<mark>",
        (3, false, true) => "</mark>",
        (4, true, _) => "<u>",
        (4, false, _) => "</u>",
        (5, true, _) => "<sup>",
        (5, false, _) => "</sup>",
        (_, true, _) => "<sub>",
        (_, false, _) => "</sub>",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Text(String),
    /// Ready-made Markdown (and its HTML form for HTML tables): a picture, a
    /// formula, a footnote mark.
    Raw {
        md: String,
        html: String,
    },
    /// A hard line break.
    Break,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Seg {
    pub fmt: Fmt,
    pub link: Option<String>,
    pub piece: Piece,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Paragraph,
    Heading,
    /// GFM table cell: `|` escaped, breaks as `<br>`.
    Cell,
}

/// The text of `segs` without any markup.
pub fn plain(segs: &[Seg]) -> String {
    segs.iter()
        .map(|s| match &s.piece {
            Piece::Text(t) => t.as_str(),
            Piece::Raw { .. } => "",
            Piece::Break => "\n",
        })
        .collect()
}

fn is_punct(c: char) -> bool {
    c.is_ascii_punctuation() || (!c.is_alphanumeric() && !c.is_whitespace() && !is_cjk(c) && c != '\u{200B}')
}

pub(crate) fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x2E80..=0x2FFF | 0x3040..=0x30FF | 0x3100..=0x31FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0x20000..=0x2FFFF)
}

fn merge(segs: &[Seg]) -> Vec<Seg> {
    let mut out: Vec<Seg> = Vec::with_capacity(segs.len());
    for s in segs {
        if let (Some(last), Piece::Text(t)) = (out.last_mut(), &s.piece)
            && let Piece::Text(lt) = &mut last.piece
            && last.fmt == s.fmt
            && last.link == s.link
        {
            lt.push_str(t);
            continue;
        }
        if matches!(&s.piece, Piece::Text(t) if t.is_empty()) {
            continue;
        }
        out.push(s.clone());
    }
    out
}

fn code_span(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let pad = text.starts_with('`')
        || text.ends_with('`')
        || (text.starts_with(' ') && text.ends_with(' ') && !text.trim().is_empty());
    if pad { format!("{fence} {text} {fence}") } else { format!("{fence}{text}{fence}") }
}

/// Whitespace and punctuation at the edge of emphasis move outside it, so that
/// the delimiters stay flanking.
fn settle_edges(segs: &mut Vec<Seg>) {
    let delimited = |f: &Fmt| (0..DELIMITED).filter(|i| f.get(*i)).fold(0u8, |m, i| m | 1 << i);
    let mut i = 0;
    while i < segs.len() {
        let Piece::Text(text) = &segs[i].piece else {
            i += 1;
            continue;
        };
        let text = text.clone();
        let mine = delimited(&segs[i].fmt);
        let neighbour = |j: Option<usize>| -> (u8, Option<char>, bool) {
            match j.and_then(|j| segs.get(j)) {
                Some(s) if s.link == segs[i].link => {
                    let ch = match &s.piece {
                        Piece::Text(t) => {
                            if j < Some(i) {
                                t.chars().last()
                            } else {
                                t.chars().next()
                            }
                        }
                        Piece::Raw { md: r, .. } => {
                            if j < Some(i) {
                                r.chars().last()
                            } else {
                                r.chars().next()
                            }
                        }
                        Piece::Break => Some('\n'),
                    };
                    (delimited(&s.fmt), ch, true)
                }
                _ => (0, None, false),
            }
        };
        let (prev_f, prev_c, _) = neighbour(i.checked_sub(1));
        let (next_f, next_c, _) = neighbour(Some(i + 1));
        let opens = mine & !prev_f;
        let closes = mine & !next_f;
        if mine == 0 || (opens == 0 && closes == 0) {
            i += 1;
            continue;
        }
        let wordy = |c: Option<char>| c.is_some_and(|c| !c.is_whitespace() && !is_punct(c));
        let chars: Vec<char> = text.chars().collect();
        let mut start = 0;
        if opens != 0 {
            while start < chars.len()
                && (chars[start].is_whitespace() || (is_punct(chars[start]) && wordy(prev_c)))
            {
                start += 1;
            }
        }
        let mut end = chars.len();
        if closes != 0 {
            while end > start
                && (chars[end - 1].is_whitespace() || (is_punct(chars[end - 1]) && wordy(next_c)))
            {
                end -= 1;
            }
        }
        if start == 0 && end == chars.len() {
            i += 1;
            continue;
        }
        let mut outer_before = segs[i].fmt;
        let mut outer_after = segs[i].fmt;
        for a in 0..DELIMITED {
            if opens & (1 << a) != 0 {
                outer_before.clear(a);
            }
            if closes & (1 << a) != 0 {
                outer_after.clear(a);
            }
        }
        let link = segs[i].link.clone();
        let fmt = segs[i].fmt;
        let mut parts = Vec::new();
        let s: String = chars[..start].iter().collect();
        let m: String = chars[start..end].iter().collect();
        let e: String = chars[end..].iter().collect();
        if !s.is_empty() {
            parts.push(Seg { fmt: outer_before, link: link.clone(), piece: Piece::Text(s) });
        }
        if !m.is_empty() {
            parts.push(Seg { fmt, link: link.clone(), piece: Piece::Text(m) });
        }
        if !e.is_empty() {
            parts.push(Seg { fmt: outer_after, link, piece: Piece::Text(e) });
        }
        let n = parts.len();
        segs.splice(i..=i, parts);
        i += n.max(1);
    }
}

#[derive(Debug)]
enum Tok {
    Open(usize, usize),
    Close(usize, usize),
    Text(String),
    Raw(String),
}

/// Render segments as Markdown.
pub fn render(segs: &[Seg], mode: Mode) -> String {
    let mut segs: Vec<Seg> = segs
        .iter()
        .cloned()
        .map(|mut s| {
            if mode == Mode::Heading {
                s.fmt.bold = false;
            }
            if s.piece == Piece::Break {
                s.fmt = Fmt::default();
            }
            s
        })
        .collect();
    segs = merge(&segs);
    // Code spans are atomic.
    for s in &mut segs {
        if s.fmt.code {
            if let Piece::Text(t) = &s.piece {
                let t = t.replace('\n', " ");
                let t = if mode == Mode::Cell { t.replace('|', "\\|") } else { t };
                let html = format!("<code>{}</code>", html_escape(&t));
                s.piece = Piece::Raw { md: code_span(&t), html };
            }
            s.fmt.code = false;
        }
    }
    settle_edges(&mut segs);
    segs = merge(&segs);
    let mut out = String::new();
    let mut i = 0;
    while i < segs.len() {
        let link = segs[i].link.clone();
        let j = (i..segs.len()).find(|&k| segs[k].link != link).unwrap_or(segs.len());
        let inner = render_plain(&segs[i..j], mode);
        match link {
            Some(url) if !inner.trim().is_empty() => {
                out.push('[');
                out.push_str(&inner);
                out.push_str("](");
                out.push_str(&link_target(&url));
                out.push(')');
            }
            _ => out.push_str(&inner),
        }
        i = j;
    }
    out
}

pub fn link_target(url: &str) -> String {
    if url.contains([' ', '(', ')', '<', '>']) || url.is_empty() {
        let esc = url.replace('<', "%3C").replace('>', "%3E");
        format!("<{esc}>")
    } else {
        url.to_owned()
    }
}

fn render_plain(segs: &[Seg], mode: Mode) -> String {
    // Tokens with a stack of open attributes, outermost first.
    let mut toks = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut pair = 0usize;
    for s in segs {
        let want = |a: usize| s.fmt.get(a);
        // Close everything above the first attribute that is no longer wanted.
        if let Some(pos) = stack.iter().position(|(a, _)| !want(*a)) {
            while stack.len() > pos {
                let (a, p) = stack.pop().unwrap();
                toks.push(Tok::Close(a, p));
            }
        }
        for a in 0..ATTRS {
            if want(a) && !stack.iter().any(|(x, _)| *x == a) {
                stack.push((a, pair));
                toks.push(Tok::Open(a, pair));
                pair += 1;
            }
        }
        match &s.piece {
            Piece::Text(t) => toks.push(Tok::Text(t.clone())),
            Piece::Raw { md, .. } => toks.push(Tok::Raw(md.clone())),
            Piece::Break => {
                toks.push(Tok::Raw(if mode == Mode::Cell { "<br>".into() } else { "\\\n".into() }))
            }
        }
    }
    while let Some((a, p)) = stack.pop() {
        toks.push(Tok::Close(a, p));
    }
    // Drop empty pairs.
    let mut k = 0;
    while k + 1 < toks.len() {
        if let (Tok::Open(_, p), Tok::Close(_, q)) = (&toks[k], &toks[k + 1])
            && p == q
        {
            toks.drain(k..k + 2);
            k = k.saturating_sub(1);
            continue;
        }
        k += 1;
    }
    // Delimiters that would not be recognised become HTML.
    let edge = |toks: &[Tok], from: usize, back: bool| -> Option<char> {
        let mut j = from as isize;
        loop {
            j += if back { -1 } else { 1 };
            if j < 0 || j as usize >= toks.len() {
                return None;
            }
            match &toks[j as usize] {
                Tok::Open(a, _) | Tok::Close(a, _) if *a < DELIMITED => continue,
                Tok::Open(..) | Tok::Close(..) => return Some('>'),
                Tok::Text(t) => {
                    let c = if back { t.chars().last() } else { t.chars().next() };
                    if c.is_some() {
                        return c;
                    }
                }
                Tok::Raw(r) => {
                    let c = if back { r.chars().last() } else { r.chars().next() };
                    if c.is_some() {
                        return c;
                    }
                }
            }
        }
    };
    let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
    let punct = |c: Option<char>| c.is_some_and(is_punct);
    let mut html = std::collections::HashSet::new();
    for (k, t) in toks.iter().enumerate() {
        match t {
            Tok::Open(a, p) if *a < DELIMITED => {
                let (prev, next) = (edge(&toks, k, true), edge(&toks, k, false));
                let left = !space(next) && (!punct(next) || space(prev) || punct(prev));
                if !left {
                    html.insert(*p);
                }
            }
            Tok::Close(a, p) if *a < DELIMITED => {
                let (prev, next) = (edge(&toks, k, true), edge(&toks, k, false));
                let right = !space(prev) && (!punct(prev) || space(next) || punct(next));
                if !right {
                    html.insert(*p);
                }
            }
            _ => {}
        }
    }
    let mut out = String::new();
    for (k, t) in toks.iter().enumerate() {
        match t {
            Tok::Open(a, p) => out.push_str(marker(*a, true, html.contains(p))),
            Tok::Close(a, p) => out.push_str(marker(*a, false, html.contains(p))),
            Tok::Raw(r) => out.push_str(r),
            Tok::Text(t) => {
                let prev = edge(&toks, k, true);
                let next = edge(&toks, k, false);
                escape_into(&mut out, t, prev, next, mode);
            }
        }
    }
    out
}

/// Escape Markdown syntax characters in text. Chinese and most punctuation stay
/// as they are.
pub fn escape_into(out: &mut String, text: &str, before: Option<char>, after: Option<char>, mode: Mode) {
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let prev = if i == 0 { before } else { Some(chars[i - 1]) };
        let next = chars.get(i + 1).copied().or(after);
        let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric());
        let esc = match c {
            '\\' | '*' | '`' | '[' | ']' | '$' | '~' | '^' => true,
            '_' => !(word(prev) && word(next)),
            '<' => next.is_some_and(|n| n.is_ascii_alphabetic() || matches!(n, '/' | '!' | '?')),
            '=' if prev != Some('=') && next == Some('=') => {
                // Only a `==` run that touches text can open or close a highlight.
                let end = chars[i..].iter().take_while(|c| **c == '=').count() + i;
                let after_run = chars.get(end).copied().or(if end == chars.len() { after } else { None });
                prev.is_some_and(|p| !p.is_whitespace()) || after_run.is_some_and(|a| !a.is_whitespace())
            }
            '&' => {
                let rest: String = chars[i + 1..].iter().take(12).collect();
                let name: String =
                    rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '#').collect();
                !name.is_empty() && rest[name.len()..].starts_with(';')
            }
            '|' => mode == Mode::Cell,
            _ => false,
        };
        if esc {
            out.push('\\');
        }
        match c {
            '\n' => out.push(' '),
            '\u{A0}' => out.push('\u{A0}'),
            c => out.push(c),
        }
    }
}

/// Escape what would start a block at the beginning of each line.
pub fn escape_line_starts(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for (n, line) in s.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let line = line.trim_start_matches([' ', '\t']);
        let bytes = line.as_bytes();
        let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
        let after = |k: usize| bytes.get(k).is_none_or(|b| *b == b' ' || *b == b'\t');
        let rule = !line.is_empty()
            && (line.trim_end().chars().all(|c| c == '-' || c == ' ')
                || line.trim_end().chars().all(|c| c == '=' || c == ' ')
                || line.trim_end().chars().all(|c| c == '_' || c == ' '));
        if line.starts_with(['#', '>'])
            || (line.starts_with(['-', '+']) && (after(1) || rule))
            || line.starts_with("===")
        {
            out.push('\\');
        } else if digits > 0
            && digits < 10
            && matches!(bytes.get(digits), Some(b'.' | b')'))
            && after(digits + 1)
        {
            out.push_str(&line[..digits]);
            out.push('\\');
            out.push_str(&line[digits..]);
            continue;
        } else if line.starts_with("```") || line.starts_with("~~~") || line.starts_with(":::") {
            out.push('\\');
        }
        out.push_str(line);
    }
    out
}

pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// Render segments as inline HTML, for cells of HTML tables.
pub fn render_html(segs: &[Seg]) -> String {
    let segs = merge(segs);
    let mut out = String::new();
    let mut i = 0;
    while i < segs.len() {
        let link = segs[i].link.clone();
        let j = (i..segs.len()).find(|&k| segs[k].link != link).unwrap_or(segs.len());
        let mut inner = String::new();
        let mut open: Vec<usize> = Vec::new();
        for s in &segs[i..j] {
            let want = |a: usize| s.fmt.get(a);
            if let Some(pos) = open.iter().position(|a| !want(*a)) {
                while open.len() > pos {
                    inner.push_str(marker(open.pop().unwrap(), false, true));
                }
            }
            for a in 0..ATTRS {
                if want(a) && !open.contains(&a) {
                    open.push(a);
                    inner.push_str(marker(a, true, true));
                }
            }
            match &s.piece {
                Piece::Text(t) if s.fmt.code => {
                    inner.push_str("<code>");
                    inner.push_str(&html_escape(t));
                    inner.push_str("</code>");
                }
                Piece::Text(t) => inner.push_str(&html_escape(t)),
                Piece::Raw { html, .. } => inner.push_str(html),
                Piece::Break => inner.push_str("<br>"),
            }
        }
        while let Some(a) = open.pop() {
            inner.push_str(marker(a, false, true));
        }
        match link {
            Some(url) => {
                out.push_str("<a href=\"");
                out.push_str(&html_escape(&url));
                out.push_str("\">");
                out.push_str(&inner);
                out.push_str("</a>");
            }
            None => out.push_str(&inner),
        }
        i = j;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(text: &str, fmt: Fmt) -> Seg {
        Seg { fmt, link: None, piece: Piece::Text(text.into()) }
    }
    const B: Fmt = Fmt {
        bold: true,
        italic: false,
        strike: false,
        highlight: false,
        underline: false,
        sup: false,
        sub: false,
        code: false,
    };

    #[test]
    fn emphasis_edges() {
        assert_eq!(
            render(&[t("中文", Fmt::default()), t("加粗", B), t("后", Fmt::default())], Mode::Paragraph),
            "中文**加粗**后"
        );
        assert_eq!(
            render(&[t("a", Fmt::default()), t(" bold ", B), t("b", Fmt::default())], Mode::Paragraph),
            "a **bold** b"
        );
        assert_eq!(
            render(&[t("前", Fmt::default()), t("“引号”", B), t("后", Fmt::default())], Mode::Paragraph),
            "前“**引号**”后"
        );
        let code = Fmt { code: true, ..Fmt::default() };
        assert_eq!(
            render(
                &[t("a", Fmt::default()), t("x", Fmt { code: true, ..B }), t("b", Fmt::default())],
                Mode::Paragraph
            ),
            "a<strong>`x`</strong>b"
        );
        assert_eq!(render(&[t("use ", Fmt::default()), t("a`b", code)], Mode::Paragraph), "use ``a`b``");
        assert_eq!(render(&[t("x", Fmt { sup: true, ..Fmt::default() })], Mode::Paragraph), "<sup>x</sup>");
    }

    #[test]
    fn escaping() {
        assert_eq!(
            render(&[t("a*b_c d_ [x] $5 中文_文", Fmt::default())], Mode::Paragraph),
            "a\\*b_c d\\_ \\[x\\] \\$5 中文_文"
        );
        assert_eq!(escape_line_starts("# no\n1. x\n- y\n---"), "\\# no\n1\\. x\n\\- y\n\\---");
        assert_eq!(render(&[t("a|b", Fmt::default())], Mode::Cell), "a\\|b");
    }
}
