//! Bare `https://…`, `www.…` and e-mail links, as in GitHub Flavored Markdown,
//! adapted to Chinese text where no space separates a URL from the next word.

use std::borrow::Cow;
use std::ops::Range;

use super::ast::{Inline, Str};
use crate::text::is_cjk_punctuation;

/// Appends `text` to `out`, splitting out links.
pub fn push_linked<'a>(text: Str<'a>, out: &mut Vec<Inline<'a>>) {
    if !(text.contains("://") || text.contains("www.") || text.contains('@')) {
        out.push(Inline::Text(text));
        return;
    }
    let bytes = text.as_bytes();
    let mut done = 0;
    let mut i = 0;
    while let Some(step) = bytes[i..].iter().position(|b| matches!(b, b':' | b'@' | b'w')) {
        i += step;
        let found = match bytes[i] {
            b':' if bytes[i..].starts_with(b"://") => scheme_url(&text, i, done),
            b'w' if text[i..].starts_with("www.") && !word_before(bytes, i) => url_end(&text, i)
                .filter(|r| text.get(i + 4..r.end).is_some_and(|t| t.contains('.')))
                .map(|r| (r, "http://")),
            b'@' => email(bytes, i, done).map(|r| (r, "mailto:")),
            _ => None,
        };
        let Some((range, prefix)) = found else {
            i += 1;
            continue;
        };
        if range.start > done {
            out.push(Inline::Text(slice(&text, done..range.start)));
        }
        let label = slice(&text, range.clone());
        let dest = if prefix.is_empty() { label.clone() } else { Cow::Owned(format!("{prefix}{label}")) };
        out.push(Inline::Link { dest, title: Cow::Borrowed(""), content: vec![Inline::Text(label)] });
        (done, i) = (range.end, range.end);
    }
    if done < text.len() {
        out.push(Inline::Text(slice(&text, done..text.len())));
    }
}

fn slice<'a>(text: &Str<'a>, r: Range<usize>) -> Str<'a> {
    match text {
        Cow::Borrowed(s) => Cow::Borrowed(&s[r]),
        Cow::Owned(s) => Cow::Owned(s[r].to_owned()),
    }
}

fn word_before(bytes: &[u8], at: usize) -> bool {
    at > 0 && bytes[at - 1].is_ascii_alphanumeric()
}

/// `at` is the `:` of `://`.
fn scheme_url(text: &str, at: usize, floor: usize) -> Option<(Range<usize>, &'static str)> {
    let bytes = text.as_bytes();
    let start = ["https", "http", "ftp"].iter().find_map(|s| {
        let start = at.checked_sub(s.len()).filter(|&p| p >= floor && text.is_char_boundary(p))?;
        (text[start..at].eq_ignore_ascii_case(s) && !word_before(bytes, start)).then_some(start)
    })?;
    let end = url_end(text, at + 3)?.end;
    Some((start..end, ""))
}

/// Extent of the URL whose host starts at `host`.
fn url_end(text: &str, host: usize) -> Option<Range<usize>> {
    let mut end = host;
    let mut prev = '/';
    let mut in_path = false;
    for (i, c) in text[host..].char_indices() {
        let ok = if c.is_ascii() {
            !(c.is_ascii_whitespace() || c.is_ascii_control() || matches!(c, '<' | '>' | '"' | '`' | '|'))
        } else {
            // `…/wiki/中文` continues, `…/index.html查看` does not.
            in_path
                && c.is_alphanumeric()
                && !is_cjk_punctuation(c)
                && (!prev.is_ascii() || matches!(prev, '/' | '=' | '-' | '_' | '#'))
        };
        if !ok {
            break;
        }
        in_path |= matches!(c, '/' | '?' | '#');
        prev = c;
        end = host + i + c.len_utf8();
    }
    // Trailing punctuation belongs to the sentence, as does an unbalanced `)`.
    let count = |c: char| text[host..end].matches(c).count();
    let (open, mut close, bracket) = (count('('), count(')'), count('['));
    loop {
        match text[host..end].chars().next_back()? {
            '?' | '!' | '.' | ',' | ':' | ';' | '*' | '_' | '~' | '\'' | '\\' => end -= 1,
            ')' if close > open => {
                close -= 1;
                end -= 1;
            }
            ']' if bracket == 0 => end -= 1,
            _ => break,
        }
    }
    text[host..end].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '[').then_some(host..end)
}

fn email(bytes: &[u8], at: usize, floor: usize) -> Option<Range<usize>> {
    let local = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-');
    let start = at - bytes[floor..at].iter().rev().take_while(|b| local(b)).count();
    let len = bytes[at + 1..]
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        .count();
    let mut end = at + 1 + len;
    while end > at + 1 && matches!(bytes[end - 1], b'.') {
        end -= 1;
    }
    let domain = &bytes[at + 1..end];
    let valid = start < at
        && domain.contains(&b'.')
        && !domain.starts_with(b".")
        && domain.last().is_some_and(u8::is_ascii_alphanumeric);
    valid.then_some(start..end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(s: &str) -> Vec<String> {
        let mut out = Vec::new();
        push_linked(Cow::Borrowed(s), &mut out);
        let mut joined = String::new();
        let mut links = Vec::new();
        for i in &out {
            match i {
                Inline::Text(t) => joined.push_str(t),
                Inline::Link { dest, content, .. } => {
                    if let [Inline::Text(t)] = &content[..] {
                        joined.push_str(t);
                    }
                    links.push(dest.to_string());
                }
                _ => unreachable!(),
            }
        }
        assert_eq!(joined, s, "no text may be lost");
        links
    }

    #[test]
    fn urls_end_where_chinese_begins() {
        assert_eq!(links("访问https://example.com。然后"), ["https://example.com"]);
        assert_eq!(
            links("见 https://a.b/x.html查看，或 http://c.d/（注）"),
            ["https://a.b/x.html", "http://c.d/"]
        );
        assert_eq!(links("https://zh.wikipedia.org/wiki/中文，是"), ["https://zh.wikipedia.org/wiki/中文"]);
    }

    #[test]
    fn trailing_punctuation() {
        assert_eq!(links("(see https://a.b/c_(d)). x"), ["https://a.b/c_(d)"]);
        assert_eq!(links("https://a.b/?q=1&r=2!"), ["https://a.b/?q=1&r=2"]);
    }

    #[test]
    fn www_and_mail() {
        assert_eq!(
            links("www.example.com, me.x+y@ex-a.org."),
            ["http://www.example.com", "mailto:me.x+y@ex-a.org"]
        );
        assert!(links("www. a@b @c.d x:// awww.x.y http:// 5@").is_empty());
    }
}
