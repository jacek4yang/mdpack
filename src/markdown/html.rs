//! A small, forgiving HTML tokenizer for the fragments that occur in Markdown.
//!
//! It never fails: anything that is not a well-formed tag is returned as text.
//! All ranges are byte offsets into the string given to [`tokenize`].

use std::borrow::Cow;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq)]
pub enum Token<'a> {
    Text(&'a str),
    Open(Tag<'a>),
    Close(&'a str),
    /// Comments, doctypes, processing instructions, CDATA.
    Comment(&'a str),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Tag<'a> {
    pub name: &'a str,
    pub attrs: Vec<Attr<'a>>,
    pub self_closing: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attr<'a> {
    pub name: &'a str,
    /// Raw value without quotes; empty for attributes without a value.
    pub value: &'a str,
    pub range: Range<usize>,
}

impl Tag<'_> {
    pub fn is(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.name.eq_ignore_ascii_case(name)).map(|a| a.value)
    }
}

pub fn tokenize(src: &str) -> Tokenizer<'_> {
    Tokenizer { src, pos: 0, raw_text: None }
}

#[derive(Debug, Clone)]
pub struct Tokenizer<'a> {
    src: &'a str,
    pos: usize,
    /// Inside `<script>`/`<style>`: the element whose end tag ends raw text.
    raw_text: Option<&'a str>,
}

impl<'a> Iterator for Tokenizer<'a> {
    type Item = (Token<'a>, Range<usize>);

    fn next(&mut self) -> Option<Self::Item> {
        let start = self.pos;
        if start >= self.src.len() {
            return None;
        }
        if let Some(name) = self.raw_text.take() {
            let end = find_end_tag(&self.src[start..], name).map_or(self.src.len(), |i| start + i);
            if end > start {
                self.pos = end;
                return Some((Token::Comment(&self.src[start..end]), start..end));
            }
        }
        if let Some((token, end)) = self.markup(start) {
            self.pos = end;
            if let Token::Open(t) = &token
                && !t.self_closing
                && (t.is("script") || t.is("style"))
            {
                self.raw_text = Some(t.name);
            }
            return Some((token, start..end));
        }
        // Text up to the next `<` that really starts markup.
        let mut end = start + 1;
        while !self.src.is_char_boundary(end) {
            end += 1;
        }
        loop {
            match self.src[end..].find('<') {
                None => {
                    end = self.src.len();
                    break;
                }
                Some(i) => {
                    end += i;
                    if self.markup(end).is_some() {
                        break;
                    }
                    end += 1;
                }
            }
        }
        self.pos = end;
        Some((Token::Text(&self.src[start..end]), start..end))
    }
}

impl<'a> Tokenizer<'a> {
    /// Parse a tag or comment at `at`, returning it with its end offset.
    fn markup(&self, at: usize) -> Option<(Token<'a>, usize)> {
        let s = &self.src[at..];
        let b = s.as_bytes();
        if b.first() != Some(&b'<') {
            return None;
        }
        if s.starts_with("<!--") {
            // `<!-->` and `<!--->` are complete comments too.
            let end = ["<!-->", "<!--->"]
                .iter()
                .find(|c| s.starts_with(**c))
                .map(|c| c.len())
                .or_else(|| s[4..].find("-->").map(|i| i + 7))
                .unwrap_or(s.len());
            return Some((Token::Comment(&s[..end]), at + end));
        }
        match b.get(1)? {
            b'!' | b'?' => {
                let end = s.find('>')? + 1;
                Some((Token::Comment(&s[..end]), at + end))
            }
            b'/' => {
                let len = name_len(&s[2..])?;
                let end = s[2 + len..].find('>')? + 2 + len + 1;
                Some((Token::Close(&s[2..2 + len]), at + end))
            }
            _ => self.open_tag(at),
        }
    }

    fn open_tag(&self, at: usize) -> Option<(Token<'a>, usize)> {
        let src = self.src;
        let b = src.as_bytes();
        let mut i = at + 1;
        let name_end = i + name_len(&src[i..])?;
        let name = &src[i..name_end];
        i = name_end;
        if !matches!(b.get(i), Some(b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>')) {
            return None; // e.g. an autolink `<https://…>`
        }
        let mut attrs = Vec::new();
        loop {
            while b.get(i)?.is_ascii_whitespace() {
                i += 1;
            }
            match b[i] {
                b'>' => {
                    let tag = Tag { name, attrs, self_closing: b[i - 1] == b'/' };
                    return Some((Token::Open(tag), i + 1));
                }
                b'/' => {
                    i += 1;
                    continue;
                }
                b'<' => return None,
                _ => {}
            }
            let start = i;
            while !matches!(b.get(i)?, b'=' | b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n') {
                i += 1;
            }
            if i == start {
                i += 1; // a stray `=`
                continue;
            }
            let attr_name = &src[start..i];
            let mut j = i;
            while b.get(j)?.is_ascii_whitespace() {
                j += 1;
            }
            if b[j] != b'=' {
                attrs.push(Attr { name: attr_name, value: "", range: i..i });
                continue;
            }
            j += 1;
            while b.get(j)?.is_ascii_whitespace() {
                j += 1;
            }
            let range = match b[j] {
                q @ (b'"' | b'\'') => {
                    let len = b[j + 1..].iter().position(|&c| c == q)?;
                    i = j + 1 + len + 1;
                    j + 1..j + 1 + len
                }
                _ => {
                    i = j;
                    while !matches!(b.get(i)?, b'>' | b' ' | b'\t' | b'\r' | b'\n') {
                        i += 1;
                    }
                    if b[i] == b'>' && b[i - 1] == b'/' && i > j + 1 {
                        i -= 1; // `<img src=a.png/>`
                    }
                    j..i
                }
            };
            attrs.push(Attr { name: attr_name, value: &src[range.clone()], range });
        }
    }
}

fn name_len(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    if !b.first()?.is_ascii_alphabetic() {
        return None;
    }
    let len = b.iter().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b':')).count();
    // `o:p` is a name, the `https:` of an autolink is not.
    (b[len - 1] != b':').then_some(len)
}

fn find_end_tag(s: &str, name: &str) -> Option<usize> {
    let b = s.as_bytes();
    let n = name.len();
    (0..b.len().saturating_sub(n + 1)).find(|&i| {
        b[i] == b'<'
            && b[i + 1] == b'/'
            && b[i + 2..].len() >= n
            && b[i + 2..i + 2 + n].eq_ignore_ascii_case(name.as_bytes())
    })
}

/// Decode character references. Named entities are resolved by the Markdown
/// parser, which already carries the complete HTML5 table.
pub fn unescape(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let entity = rest
            .find(';')
            .filter(|&e| e <= 32 && rest[1..e].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'#'))
            .map(|e| &rest[..=e]);
        match entity {
            Some(e) => {
                use pulldown_cmark::{Event, Parser};
                for event in Parser::new(e) {
                    if let Event::Text(t) = event {
                        out.push_str(&t);
                    }
                }
                rest = &rest[e.len()..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// Value of a CSS property inside a `style` attribute.
pub fn css_property<'a>(style: &'a str, name: &str) -> Option<&'a str> {
    style.split(';').find_map(|decl| {
        let (k, v) = decl.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

/// Elements that browsers know. Anything else in angle brackets, such as
/// `Vec<String>` typed outside a code span, is almost certainly meant as text.
pub fn is_known_element(name: &str) -> bool {
    known_element(name).is_some()
}

/// The canonical lower-case name of a known element.
pub fn known_element(name: &str) -> Option<&'static str> {
    #[rustfmt::skip]
    const KNOWN: &[&str] = &[
        "a", "abbr", "address", "area", "article", "aside", "audio", "b", "base", "bdi", "bdo",
        "big", "blockquote", "body", "br", "button", "canvas", "caption", "center", "cite",
        "code", "col", "colgroup", "data", "datalist", "dd", "del", "details", "dfn", "dialog",
        "div", "dl", "dt", "em", "embed", "fieldset", "figcaption", "figure", "font", "footer",
        "form", "frame", "frameset", "h1", "h2", "h3", "h4", "h5", "h6", "head", "header",
        "hgroup", "hr", "html", "i", "iframe", "img", "input", "ins", "kbd", "label", "legend",
        "li", "link", "main", "map", "mark", "math", "menu", "meta", "meter", "nav", "nobr",
        "noscript", "object", "ol", "optgroup", "option", "output", "p", "param", "picture",
        "pre", "progress", "q", "rp", "rt", "ruby", "s", "samp", "script", "search", "section",
        "select", "slot", "small", "source", "span", "strike", "strong", "style", "sub",
        "summary", "sup", "svg", "table", "tbody", "td", "template", "textarea", "tfoot", "th",
        "thead", "time", "title", "tr", "track", "tt", "u", "ul", "var", "video", "wbr",
    ];
    let lower = name.to_ascii_lowercase();
    KNOWN.binary_search(&lower.as_str()).ok().map(|i| KNOWN[i])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attrs(src: &str) -> Vec<(String, String)> {
        tokenize(src)
            .filter_map(|(t, _)| match t {
                Token::Open(t) => Some(t.attrs),
                _ => None,
            })
            .flatten()
            .map(|a| {
                assert_eq!(&src[a.range.clone()], a.value);
                (a.name.to_owned(), a.value.to_owned())
            })
            .collect()
    }

    #[test]
    fn attributes_in_every_quoting_style() {
        let got = attrs("<img src=\"a b.png\" alt='x > y' width = 3 hidden data-src=z/>");
        let want = [("src", "a b.png"), ("alt", "x > y"), ("width", "3"), ("hidden", ""), ("data-src", "z")];
        assert_eq!(got, want.map(|(a, b)| (a.to_owned(), b.to_owned())));
    }

    #[test]
    fn text_tags_and_comments_alternate() {
        let kinds: Vec<_> = tokenize("a <b>x</B><!-- <i> -->1 < 2 & <br/>")
            .map(|(t, _)| match t {
                Token::Text(s) => format!("T{s}"),
                Token::Open(t) => format!("O{}", t.name),
                Token::Close(n) => format!("C{n}"),
                Token::Comment(_) => "#".into(),
            })
            .collect();
        assert_eq!(kinds, ["Ta ", "Ob", "Tx", "CB", "#", "T1 < 2 & ", "Obr"]);
    }

    #[test]
    fn malformed_markup_is_text() {
        for s in ["<", "<img src=\"unterminated>", "< b>", "<https://a.b>", "<b", "中<", "<é>"] {
            let joined: String = tokenize(s)
                .map(|(t, _)| match t {
                    Token::Text(s) => s,
                    other => panic!("{s:?} gave {other:?}"),
                })
                .collect();
            assert_eq!(joined, s);
        }
    }

    #[test]
    fn script_contents_are_not_markup() {
        let n = tokenize("<script>if (a<b) { '<img src=x>' }</script><i>")
            .filter(|(t, _)| matches!(t, Token::Open(_)));
        assert_eq!(n.count(), 2);
    }

    #[test]
    fn entities() {
        assert_eq!(unescape("a&amp;b &copy; &#20013; &hellip; & &nope; x"), "a&b © 中 … & &nope; x");
    }

    #[test]
    fn known_elements_are_sorted_for_binary_search() {
        for n in ["a", "IMG", "wbr", "blockquote", "h6", "u", "ul"] {
            assert!(is_known_element(n), "{n}");
        }
        assert!(!is_known_element("String") && !is_known_element("T"));
    }
}
