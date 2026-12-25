//! GitHub-style heading anchors.

use std::collections::HashMap;

/// Hands out unique anchors in document order.
#[derive(Debug, Default)]
pub struct Slugger {
    seen: HashMap<String, u32>,
}

impl Slugger {
    /// Lower-cased letters, digits, `-` and `_`; spaces become `-`. Repeated
    /// headings get `-1`, `-2`, …
    pub fn slug(&mut self, heading: &str) -> String {
        let mut base = String::with_capacity(heading.len());
        for c in heading.trim().chars() {
            match c {
                ' ' | '\t' | '\n' => base.push('-'),
                '-' | '_' => base.push(c),
                c if c.is_alphanumeric() || is_mark(c) => base.extend(c.to_lowercase()),
                _ => {}
            }
        }
        let mut slug = base.clone();
        while self.seen.contains_key(&slug) {
            let n = self.seen.entry(base.clone()).or_default();
            *n += 1;
            slug = format!("{base}-{n}");
        }
        self.seen.insert(slug.clone(), 0);
        slug
    }
}

fn is_mark(c: char) -> bool {
    matches!(c, '\u{0300}'..='\u{036F}' | '\u{3099}' | '\u{309A}')
}

/// Comparable form of a link fragment: percent-decoded and lower-cased. Heading
/// slugs already are in this form.
pub fn fragment(raw: &str) -> String {
    let raw = raw.strip_prefix('#').unwrap_or(raw);
    if !raw.contains('%') {
        return raw.to_lowercase();
    }
    let bytes = raw.as_bytes();
    let hex = |i: usize| bytes.get(i).and_then(|b| char::from(*b).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(h), Some(l)) = (hex(i + 1), hex(i + 2))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_owned()).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_rules() {
        let mut s = Slugger::default();
        assert_eq!(s.slug("Hello, World! (v1.2)"), "hello-world-v12");
        assert_eq!(s.slug("1.1 研究背景：现状"), "11-研究背景现状");
        assert_eq!(s.slug("a_b - c"), "a_b---c");
    }

    #[test]
    fn duplicates_stay_unique() {
        let mut s = Slugger::default();
        let got: Vec<_> = ["a", "a", "a-1", "a"].iter().map(|h| s.slug(h)).collect();
        assert_eq!(got, ["a", "a-1", "a-1-1", "a-2"]);
    }

    #[test]
    fn fragments() {
        assert_eq!(fragment("#%E7%A0%94-A"), "研-a");
        assert_eq!(fragment("50%-off"), "50%-off");
    }
}
