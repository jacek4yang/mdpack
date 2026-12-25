//! Text runs for mixed Chinese and Latin text.
//!
//! Word picks the font per character, so plain body text needs no more than one
//! run. Text is split by script only where the two scripts are formatted
//! differently: Chinese has neither a bold nor an italic, so bold becomes Heiti
//! and emphasis Kaiti, while Latin letters use their real bold and italic.

use std::fmt::Write;
use std::ops::Range;

use super::xml::{Face, RunFormat, escaped, style, text_element};
use crate::config::Config;
use crate::text::{is_ambiguous, is_cjk};

/// Which font a stretch of text is set in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Script {
    /// Word may decide by itself.
    Auto,
    Latin,
    Cjk,
}

/// `cjk`: the paragraph contains Chinese, so shared punctuation is Chinese too.
pub fn write_text(out: &mut String, text: &str, format: RunFormat, face: Face, cjk: bool, cfg: &Config) {
    if text.is_empty() {
        return;
    }
    let split = format.bold || format.italic || face == Face::Heading;
    // Nearly all text is plain; only these lead bytes start a shared character.
    if !split && !(cjk && text.bytes().any(|b| matches!(b, 0xC2 | 0xE2))) {
        return run(out, text, format, face, Script::Auto, false, cfg);
    }
    segments(text, split, cjk, |range, script, hint| {
        run(out, &text[range], format, face, script, hint, cfg);
    });
}

/// `<w:rPr>` for runs without text of their own (breaks, footnote marks, fields).
pub fn write_props(out: &mut String, format: RunFormat, face: Face, cfg: &Config) {
    props(out, format, face, Script::Auto, false, cfg);
}

/// Calls `emit(range, script, hint)` for maximal stretches that can share a run.
/// `hint` asks Word to set shared punctuation in the Chinese font.
fn segments(text: &str, split: bool, cjk: bool, mut emit: impl FnMut(Range<usize>, Script, bool)) {
    let mut start = 0;
    let mut script = Script::Auto;
    // Hint of the current run: undecided until the first shared character.
    let mut hint: Option<bool> = None;
    let mut prev = '\0';
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let shared = is_ambiguous(c);
        let next = chars.peek().map_or('\0', |&(_, c)| c);
        let apostrophe = matches!(c, '’' | '‘')
            && (prev.is_ascii_alphanumeric() || next.is_ascii_alphanumeric())
            && !is_cjk(prev)
            && !is_cjk(next);
        let chinese = is_cjk(c) || (shared && cjk && !apostrophe);
        let want_hint = shared.then_some(chinese);
        let want_script = match (split, chinese) {
            (false, _) => Script::Auto,
            _ if c.is_whitespace() => script, // spaces stay with what precedes them
            (true, true) => Script::Cjk,
            (true, false) => Script::Latin,
        };
        let script_break = script != Script::Auto && want_script != script;
        let hint_break = matches!((hint, want_hint), (Some(a), Some(b)) if a != b);
        if script_break || hint_break {
            emit(start..i, script, hint == Some(true));
            start = i;
            hint = None;
        }
        script = want_script;
        hint = hint.or(want_hint);
        prev = c;
    }
    emit(start..text.len(), script, hint == Some(true));
}

fn run(
    out: &mut String,
    text: &str,
    format: RunFormat,
    face: Face,
    script: Script,
    hint: bool,
    cfg: &Config,
) {
    out.push_str("<w:r>");
    props(out, format, face, script, hint, cfg);
    let mut rest = text;
    while let Some(i) = rest.find(['\n', '\t']) {
        if i > 0 {
            text_element(out, &rest[..i]);
        }
        out.push_str(if rest.as_bytes()[i] == b'\n' { "<w:br/>" } else { "<w:tab/>" });
        rest = &rest[i + 1..];
    }
    if !rest.is_empty() {
        text_element(out, rest);
    }
    out.push_str("</w:r>");
}

/// Monospaced letters look larger than Times at the same size.
pub(super) fn mono_half_points(around: i32) -> i32 {
    (around as f32 * 0.88).round() as i32
}

/// Writes `<w:rPr>` unless nothing differs from the paragraph style.
fn props(out: &mut String, f: RunFormat, face: Face, script: Script, hint: bool, cfg: &Config) {
    let plain = RunFormat { size: 0, ..f } == RunFormat::default()
        && !hint
        && !(face == Face::Heading && script != Script::Cjk);
    if plain {
        return;
    }
    // Only one character style fits a run; what it does not cover is set directly.
    let char_style = if f.link {
        style::HYPERLINK
    } else if f.mono {
        style::INLINE_CODE
    } else if f.bold {
        style::STRONG
    } else if f.italic {
        style::EMPHASIS
    } else {
        ""
    };
    let cjk = script == Script::Cjk;
    let latin = script == Script::Latin;

    // Chinese font: Heiti for bold, Kaiti for emphasis.
    let east_asia = match (f.bold, f.italic) {
        (true, _) if cjk && char_style != style::STRONG => Some(&cfg.font.heading),
        (false, true) if cjk && char_style != style::EMPHASIS => Some(&cfg.font.emphasis),
        _ => None,
    };
    let mono = (f.mono && char_style != style::INLINE_CODE).then_some(&cfg.font.mono);

    let bold = match char_style {
        style::STRONG if cjk => Some(false),
        style::STRONG => None,
        _ => ((f.bold || face == Face::Heading) && !cjk && (latin || f.bold)).then_some(true),
    };
    let italic = match char_style {
        style::EMPHASIS if cjk => Some(false),
        style::EMPHASIS => None,
        _ => (f.italic && !cjk).then_some(true),
    };
    // Where Kaiti cannot signal emphasis, use the Chinese dot marks instead.
    let dots = f.italic && cjk && (face == Face::Quote || f.bold);

    let start = out.len();
    out.push_str("<w:rPr>");
    if !char_style.is_empty() {
        let _ = write!(out, "<w:rStyle w:val=\"{char_style}\"/>");
    }
    if mono.is_some() || east_asia.is_some() || hint {
        out.push_str("<w:rFonts");
        if let Some(font) = mono {
            let font = escaped(font);
            let _ = write!(out, " w:ascii=\"{font}\" w:hAnsi=\"{font}\" w:cs=\"{font}\"");
        }
        if let Some(font) = east_asia {
            let _ = write!(out, " w:eastAsia=\"{}\"", escaped(font));
        }
        if hint {
            out.push_str(" w:hint=\"eastAsia\"");
        }
        out.push_str("/>");
    }
    for (value, on, off) in [
        (bold, "<w:b/><w:bCs/>", "<w:b w:val=\"0\"/><w:bCs w:val=\"0\"/>"),
        (italic, "<w:i/><w:iCs/>", "<w:i w:val=\"0\"/><w:iCs w:val=\"0\"/>"),
    ] {
        match value {
            Some(true) => out.push_str(on),
            Some(false) => out.push_str(off),
            None => {}
        }
    }
    for (on, element) in [(f.strike, "<w:strike/>"), (mono.is_some(), "<w:noProof/>")] {
        if on {
            out.push_str(element);
        }
    }
    // The Inline Code style is made for body text; elsewhere follow the surroundings.
    if f.mono && (f.size != 0 || mono.is_some()) {
        let around = if f.size == 0 { cfg.size.body.half_points() } else { i32::from(f.size) };
        let size = mono_half_points(around);
        let _ = write!(out, "<w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/>");
    }
    for (on, element) in [
        (f.underline && !f.link, "<w:u w:val=\"single\"/>"),
        (f.mark, "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"DEDEDE\"/>"),
        (f.superscript, "<w:vertAlign w:val=\"superscript\"/>"),
        (f.subscript && !f.superscript, "<w:vertAlign w:val=\"subscript\"/>"),
        (dots, "<w:em w:val=\"dot\"/>"),
    ] {
        if on {
            out.push_str(element);
        }
    }
    if out.len() == start + "<w:rPr>".len() {
        out.truncate(start);
    } else {
        out.push_str("</w:rPr>");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: RunFormat = RunFormat {
        size: 0,
        bold: false,
        italic: false,
        strike: false,
        underline: false,
        superscript: false,
        subscript: false,
        mono: false,
        mark: false,
        link: false,
    };
    const BOLD: RunFormat = RunFormat { bold: true, ..PLAIN };
    const ITALIC: RunFormat = RunFormat { italic: true, ..PLAIN };

    fn write(text: &str, format: RunFormat, face: Face) -> String {
        let mut out = String::new();
        write_text(&mut out, text, format, face, crate::text::has_cjk(text), &Config::default());
        out
    }

    /// `(text, properties)` of every run.
    fn runs(text: &str, format: RunFormat, face: Face) -> Vec<(String, String)> {
        write(text, format, face)
            .split("<w:r>")
            .skip(1)
            .map(|r| {
                let (p, t) = r.split_once("</w:rPr>").unwrap_or(("", r));
                let mut plain = String::new();
                let mut tag = false;
                for c in t.chars() {
                    match c {
                        '<' => tag = true,
                        '>' => tag = false,
                        c if !tag => plain.push(c),
                        _ => {}
                    }
                }
                (plain, p.replace("<w:rPr>", ""))
            })
            .collect()
    }

    #[test]
    fn plain_mixed_text_is_one_bare_run() {
        assert_eq!(
            write("使用 Rust 编写，共3页。", PLAIN, Face::Body),
            "<w:r><w:t>使用 Rust 编写，共3页。</w:t></w:r>"
        );
        assert_eq!(write("it’s “fine” — yes", PLAIN, Face::Body), "<w:r><w:t>it’s “fine” — yes</w:t></w:r>");
    }

    #[test]
    fn shared_punctuation_follows_the_paragraph() {
        let r = runs("他说“好”——对…", PLAIN, Face::Body);
        assert_eq!(r.len(), 1);
        assert!(r[0].1.contains("w:hint=\"eastAsia\""));
        let r = runs("“中文”和 don’t 混排“好”", PLAIN, Face::Body);
        assert_eq!(r.iter().map(|r| r.1.contains("eastAsia")).collect::<Vec<_>>(), [true, false, true]);
        assert_eq!(r.iter().map(|r| r.0.as_str()).collect::<String>(), "“中文”和 don’t 混排“好”");
    }

    #[test]
    fn bold_is_heiti_for_chinese_and_real_bold_for_latin() {
        let r = runs("重要 Rust 特性", BOLD, Face::Body);
        assert_eq!(r.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["重要 ", "Rust ", "特性"]);
        assert!(r[0].1.contains("Strong") && r[0].1.contains("<w:b w:val=\"0\"/>"));
        assert_eq!(r[1].1, "<w:rStyle w:val=\"Strong\"/>");
    }

    #[test]
    fn emphasis_is_upright_kaiti_or_dots() {
        let r = runs("强调 text", ITALIC, Face::Body);
        assert!(
            r[0].1.contains("Emphasis") && r[0].1.contains("<w:i w:val=\"0\"/>") && !r[0].1.contains("dot")
        );
        assert_eq!(r[1].1, "<w:rStyle w:val=\"Emphasis\"/>");
        assert!(runs("强调", ITALIC, Face::Quote)[0].1.contains("<w:em w:val=\"dot\"/>"));
    }

    #[test]
    fn headings_set_latin_bold() {
        let r = runs("第1章 Introduction", PLAIN, Face::Heading);
        assert_eq!(r.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(), ["第", "1", "章 ", "Introduction"]);
        assert_eq!((r[0].1.as_str(), r[1].1.as_str()), ("", "<w:b/><w:bCs/>"));
    }

    #[test]
    fn links_and_code_keep_their_style_when_bold() {
        let r = runs("链接 x", RunFormat { bold: true, link: true, ..PLAIN }, Face::Body);
        assert!(
            r[0].1.contains("Hyperlink")
                && r[0].1.contains("w:eastAsia=\"黑体\"")
                && !r[0].1.contains("<w:b")
        );
        assert!(r[1].1.contains("<w:b/>"));
        let r = runs("x", RunFormat { mono: true, link: true, ..PLAIN }, Face::Body);
        assert!(r[0].1.contains("w:ascii=\"Consolas\""));
    }

    #[test]
    fn breaks_and_tabs() {
        assert_eq!(write("a\n\tb", PLAIN, Face::Body), "<w:r><w:t>a</w:t><w:br/><w:tab/><w:t>b</w:t></w:r>");
        assert_eq!(write("", BOLD, Face::Body), "");
    }

    #[test]
    fn no_text_is_lost_when_splitting() {
        let text = " “a” 中‘b’文…1—2 · x’s ①→  ";
        for f in [PLAIN, BOLD, ITALIC, RunFormat { mono: true, bold: true, ..PLAIN }] {
            for face in [Face::Body, Face::Heading, Face::Quote] {
                assert_eq!(runs(text, f, face).into_iter().map(|r| r.0).collect::<String>(), text);
            }
        }
    }
}
