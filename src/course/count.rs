//! Reproducible text counts by scope.
//!
//! The counting policy, also printed in `check --json` under `course.counts.policy`:
//!
//! * `han`: CJK unified ideographs, each one character.
//! * `other_cjk`: kana, hangul and CJK compatibility forms, each one character.
//! * `latin_words`: runs of letters (and digits glued to letters), split at
//!   spaces and punctuation; `don't` and `state-of-the-art` are one word.
//! * `numbers`: runs of digits with inner `.` or `,` (3.14, 1,000).
//! * `cjk_punctuation`: full-width punctuation such as `，。“”`.
//! * `other_punctuation`: ASCII and other half-width punctuation; never counted
//!   in `word`.
//! * `word`: han + other_cjk + cjk_punctuation + latin_words + numbers, the way
//!   Microsoft Word's East Asian word count adds characters and words.
//!
//! Text that is not visible prose is never counted: Markdown markup, labels,
//! link targets, math, code and diagram source, HTML, `[[TODO: ...]]` markers
//! (counted apart as `placeholders`) and the generated bibliography.

use serde::Serialize;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Tally {
    pub han: usize,
    pub other_cjk: usize,
    pub latin_words: usize,
    pub numbers: usize,
    pub cjk_punctuation: usize,
    pub other_punctuation: usize,
    pub word: usize,
}

impl Tally {
    pub fn of(text: &str) -> Self {
        let mut t = Self::default();
        t.add(text);
        t
    }

    pub fn add(&mut self, text: &str) {
        #[derive(PartialEq)]
        enum Run {
            None,
            Word,
            Number,
        }
        let chars: Vec<char> = text.chars().collect();
        let mut run = Run::None;
        for (i, &c) in chars.iter().enumerate() {
            let next = chars.get(i + 1).copied();
            if is_han(c) {
                self.han += 1;
                run = Run::None;
            } else if is_other_cjk(c) {
                self.other_cjk += 1;
                run = Run::None;
            } else if c.is_alphabetic() {
                if run != Run::Word {
                    // A letter right after digits ("4G", "3D") turns the run into a word.
                    if run == Run::Number {
                        self.numbers -= 1;
                    }
                    self.latin_words += 1;
                    run = Run::Word;
                }
            } else if c.is_numeric() {
                if run == Run::None {
                    self.numbers += 1;
                    run = Run::Number;
                }
            } else if run == Run::Word
                && matches!(c, '\'' | '\u{2019}' | '-')
                && next.is_some_and(char::is_alphanumeric)
            {
                // Inside a word.
            } else if run == Run::Number && matches!(c, '.' | ',') && next.is_some_and(|n| n.is_ascii_digit())
            {
                // Inside a number.
            } else if c.is_whitespace() || c.is_control() {
                run = Run::None;
            } else {
                run = Run::None;
                if is_cjk_punctuation(c) {
                    self.cjk_punctuation += 1;
                } else {
                    self.other_punctuation += 1;
                }
            }
        }
        self.word = self.han + self.other_cjk + self.cjk_punctuation + self.latin_words + self.numbers;
    }

    pub fn plus(mut self, o: Self) -> Self {
        self.han += o.han;
        self.other_cjk += o.other_cjk;
        self.latin_words += o.latin_words;
        self.numbers += o.numbers;
        self.cjk_punctuation += o.cjk_punctuation;
        self.other_punctuation += o.other_punctuation;
        self.word += o.word;
        self
    }

    /// The figure a budget metric names.
    pub fn metric(&self, metric: &str) -> usize {
        match metric {
            "han" => self.han,
            "latin_words" => self.latin_words,
            _ => self.word,
        }
    }
}

pub fn is_han(c: char) -> bool {
    matches!(c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF | 0x2A700..=0x2EBEF
        | 0x2F800..=0x2FA1F | 0x30000..=0x3134F | 0x3007)
}

fn is_other_cjk(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF | 0x31F0..=0x31FF | 0xAC00..=0xD7AF | 0x1100..=0x11FF | 0x3130..=0x318F)
}

fn is_cjk_punctuation(c: char) -> bool {
    matches!(c as u32, 0x3001..=0x3006 | 0x3008..=0x303F | 0xFF01..=0xFF0F | 0xFF1A..=0xFF20 | 0xFF3B..=0xFF40
        | 0xFF5B..=0xFF65 | 0xFE10..=0xFE1F | 0xFE30..=0xFE4F)
        || matches!(
            c,
            '\u{2018}' | '\u{2019}' | '\u{201C}' | '\u{201D}' | '\u{2014}' | '\u{2026}' | '\u{00B7}'
        )
}

/// Removes `[[TODO ...]]` markers and returns the rest and how many there were.
pub fn strip_placeholders(text: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut n = 0;
    while let Some(i) = rest.find(crate::project::PLACEHOLDER) {
        out.push_str(&rest[..i]);
        n += 1;
        match rest[i..].find("]]") {
            Some(j) => rest = &rest[i + j + 2..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    (out, n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_text() {
        // "Zhong wen" (2 Han), a full-width comma, a word, a number, a period.
        let t = Tally::of("\u{4e2d}\u{6587}\u{ff0c}state-of-the-art GPT4 \u{6a21}\u{578b} 3.14 1,000 don't.");
        assert_eq!(t.han, 4);
        assert_eq!(t.cjk_punctuation, 1);
        assert_eq!(t.latin_words, 3, "{t:?}");
        assert_eq!(t.numbers, 2);
        assert_eq!(t.other_punctuation, 1);
        assert_eq!(t.word, 4 + 1 + 3 + 2);
    }

    #[test]
    fn digits_then_letters_are_one_word() {
        let t = Tally::of("5G 3D 2026");
        assert_eq!((t.latin_words, t.numbers), (2, 1));
    }

    #[test]
    fn placeholders_are_removed() {
        let (s, n) = strip_placeholders("a [[TODO: x]] b [[TODO]] c");
        assert_eq!((s.as_str(), n), ("a  b  c", 2));
    }
}
