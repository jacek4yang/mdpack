//! Character classes and widths for mixed Chinese-English typesetting.

/// Characters that are set in the East Asian font and never need a space next to
/// a line break. Hangul is excluded on purpose: Korean separates words by spaces.
pub fn is_cjk(c: char) -> bool {
    matches!(c,
        '\u{2E80}'..='\u{2FFF}'   // radicals, ideographic description
        | '\u{3000}'..='\u{303F}' // CJK punctuation
        | '\u{3040}'..='\u{312F}' // kana, bopomofo
        | '\u{3190}'..='\u{4DBF}' // kanbun, strokes, enclosed, ext. A
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FE30}'..='\u{FE4F}'
        | '\u{FF00}'..='\u{FFEF}'
        | '\u{20000}'..='\u{3FFFF}')
}

pub fn has_cjk(s: &str) -> bool {
    // Every CJK code point starts with a lead byte >= 0xE2 in UTF-8.
    s.bytes().any(|b| b >= 0xE2) && s.chars().any(is_cjk)
}

/// CJK punctuation, including the curly quotes, dash and ellipsis that Chinese
/// shares with Latin text.
pub fn is_cjk_punctuation(c: char) -> bool {
    matches!(c, '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{3011}' | '\u{3014}'..='\u{301F}'
        | '\u{FF01}'..='\u{FF0F}' | '\u{FF1A}'..='\u{FF20}' | '\u{FF3B}'..='\u{FF40}'
        | '\u{FF5B}'..='\u{FF65}' | '“' | '”' | '‘' | '’' | '…' | '—' | '·')
}

/// Characters that exist in both Chinese and Latin fonts with different widths.
/// Word sets them in the Latin font unless the run says otherwise.
pub fn is_ambiguous(c: char) -> bool {
    matches!(c, '“' | '”' | '‘' | '’' | '…' | '—' | '·' | '※' | '‖' | '′' | '″'
        | '\u{2160}'..='\u{217F}' // Roman numerals
        | '\u{2190}'..='\u{21FF}' // arrows
        | '\u{2460}'..='\u{27BF}') // enclosed numbers, box drawing, symbols
}

/// Punctuation in the CommonMark sense, for the flanking rules.
pub fn is_punctuation(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_punctuation();
    }
    is_cjk_punctuation(c)
        || matches!(c, '\u{A1}'..='\u{BF}' | '\u{2010}'..='\u{2027}' | '\u{2030}'..='\u{205E}'
            | '\u{2190}'..='\u{27BF}')
}

/// Advance widths of Times New Roman for U+0020..=U+007E in 1/1000 em.
#[rustfmt::skip]
const TIMES: [u16; 95] = [
    250, 333, 408, 500, 500, 833, 778, 180, 333, 333, 500, 564, 250, 333, 250, 278,
    500, 500, 500, 500, 500, 500, 500, 500, 500, 500, 278, 278, 564, 564, 564, 444,
    921, 722, 667, 667, 722, 611, 556, 722, 722, 333, 389, 722, 611, 889, 722, 722,
    556, 722, 667, 556, 611, 722, 722, 944, 722, 722, 611, 333, 278, 333, 469, 500,
    333, 444, 500, 444, 500, 444, 333, 500, 500, 278, 278, 500, 278, 778, 500, 500,
    500, 500, 333, 389, 278, 500, 500, 722, 500, 500, 444, 480, 200, 480, 541,
];

/// Estimated advance width of a character in em.
pub fn char_width(c: char, mono: bool) -> f32 {
    match c {
        ' '..='~' if mono => 0.6, // Courier New; Consolas is a little narrower
        ' '..='~' => f32::from(TIMES[c as usize - 0x20]) / 1000.0,
        '\u{200B}'..='\u{200D}' | '\u{0300}'..='\u{036F}' => 0.0,
        c if is_cjk(c) || is_ambiguous(c) || c >= '\u{1F000}' => 1.0,
        _ => 0.55,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classification() {
        assert!(is_cjk('中') && is_cjk('。') && is_cjk('，') && is_cjk('か'));
        assert!(!is_cjk('a') && !is_cjk('é') && !is_cjk('한') && !is_cjk('“'));
        assert!(has_cjk("abc中") && !has_cjk("“quoted” — naïve"));
    }

    #[test]
    fn widths() {
        assert!((char_width('0', false) - 0.5).abs() < 1e-6);
        assert!((char_width('W', false) - 0.944).abs() < 1e-6);
        assert!((char_width('~', false) - 0.541).abs() < 1e-6);
        assert!((char_width('中', true) - 1.0).abs() < 1e-6);
    }
}
