//! List and heading numbering.
//!
//! Unordered lists share one definition. Every ordered list gets its own `w:num`
//! with a start override, which is what makes Word restart the count.

use std::fmt::Write;

use super::xml::{Indent, escaped, style};
use crate::config::{Config, HeadingNumbering};

/// `numId` the heading styles refer to when headings are numbered.
pub const HEADING_NUM: u32 = 1;
const BULLET_NUM: u32 = 2;
const FIRST_ORDERED_NUM: u32 = 3;

const HEADING_ABSTRACT: u32 = 0;
const BULLET_ABSTRACT: u32 = 1;
const FIRST_ORDERED_ABSTRACT: u32 = 2;

/// Word supports nine levels; deeper lists stay on the last one.
const MAX_LEVEL: u8 = 8;

#[derive(Debug, Default)]
pub struct Numbering {
    ordered: Vec<Ordered>,
}

#[derive(Debug)]
struct Ordered {
    level: u8,
    /// Levels that belong to enclosing bullet lists and do not count here.
    bullets_above: u8,
    start: u64,
}

impl Numbering {
    /// Registers a list and returns its `numId`. `depth` counts all enclosing lists,
    /// `bullets_above` only the unordered ones; both are 0 for a top-level list.
    pub fn list(&mut self, start: Option<u64>, depth: u8, bullets_above: u8) -> u32 {
        let Some(start) = start else { return BULLET_NUM };
        let level = depth.min(MAX_LEVEL);
        // Word stores the start value as a signed 32-bit number.
        let start = start.min(i32::MAX as u64);
        self.ordered.push(Ordered { level, bullets_above: bullets_above.min(level), start });
        FIRST_ORDERED_NUM + self.ordered.len() as u32 - 1
    }

    pub fn xml(&self, cfg: &Config) -> String {
        let mut out = String::with_capacity(8 * 1024 + self.ordered.len() * 160);
        out.push_str(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:numbering \
             xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">",
        );
        abstract_num(&mut out, HEADING_ABSTRACT, |out, level| heading_level(out, cfg, level));
        abstract_num(&mut out, BULLET_ABSTRACT, |out, level| bullet_level(out, cfg, level));
        let mut offsets: Vec<u8> = self.ordered.iter().map(|o| o.bullets_above).collect();
        offsets.sort_unstable();
        offsets.dedup();
        for &offset in &offsets {
            abstract_num(&mut out, FIRST_ORDERED_ABSTRACT + u32::from(offset), |out, level| {
                ordered_level(out, cfg, level, offset);
            });
        }
        for (id, base) in [(HEADING_NUM, HEADING_ABSTRACT), (BULLET_NUM, BULLET_ABSTRACT)] {
            let _ = write!(out, "<w:num w:numId=\"{id}\"><w:abstractNumId w:val=\"{base}\"/></w:num>");
        }
        for (i, o) in self.ordered.iter().enumerate() {
            let _ = write!(
                out,
                "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"{}\"/><w:lvlOverride w:ilvl=\"{}\">\
                 <w:startOverride w:val=\"{}\"/></w:lvlOverride></w:num>",
                FIRST_ORDERED_NUM + i as u32,
                FIRST_ORDERED_ABSTRACT + u32::from(o.bullets_above),
                o.level,
                o.start
            );
        }
        out.push_str("</w:numbering>");
        out
    }
}

/// Indentation of a list level, identical to the one in numbering.xml.
///
/// Markers of the first level line up with the first-line indent of the body.
pub fn list_indent(cfg: &Config, depth: u8) -> Indent {
    let em = cfg.size.body.twips() as f32;
    let hanging = (em * 1.7).round() as i32;
    let start = (em * cfg.paragraph.first_line_indent.min(2.0)).round() as i32;
    Indent { left: start + hanging * (i32::from(depth.min(MAX_LEVEL)) + 1), right: 0, first: -hanging }
}

fn abstract_num(out: &mut String, id: u32, mut level: impl FnMut(&mut String, u8)) {
    // Any unique value will do; Word uses it to recognise copies of a list definition.
    let _ = write!(
        out,
        "<w:abstractNum w:abstractNumId=\"{id}\"><w:nsid w:val=\"{:08X}\"/>\
         <w:multiLevelType w:val=\"multilevel\"/>",
        0x4D44_5000 + id
    );
    for l in 0..=MAX_LEVEL {
        level(out, l);
    }
    out.push_str("</w:abstractNum>");
}

/// `format` and `text` as in WordprocessingML; `rpr` holds the children of `<w:rPr>`.
fn list_level(out: &mut String, cfg: &Config, level: u8, format: &str, text: &str, rpr: &str) {
    let ind = list_indent(cfg, level);
    let _ = write!(
        out,
        "<w:lvl w:ilvl=\"{level}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{format}\"/><w:lvlText w:val=\"{text}\"/>\
         <w:lvlJc w:val=\"left\"/><w:pPr><w:tabs><w:tab w:val=\"num\" w:pos=\"{left}\"/></w:tabs>\
         <w:ind w:left=\"{left}\" w:hanging=\"{}\"/></w:pPr><w:rPr>{rpr}</w:rPr></w:lvl>",
        -ind.first,
        left = ind.left
    );
}

fn latin_font(cfg: &Config) -> String {
    let f = escaped(&cfg.font.latin);
    format!("<w:rFonts w:ascii=\"{f}\" w:hAnsi=\"{f}\" w:cs=\"{f}\" w:hint=\"default\"/>")
}

fn bullet_level(out: &mut String, cfg: &Config, level: u8) {
    // All four are in Times New Roman, so no symbol font is needed.
    let bullet = ["•", "–", "◦", "▪"][usize::from(level) % 4];
    list_level(out, cfg, level, "bullet", bullet, &latin_font(cfg));
}

fn ordered_level(out: &mut String, cfg: &Config, level: u8, bullets_above: u8) {
    let n = level + 1;
    let (format, text) = match level.saturating_sub(bullets_above) % 5 {
        0 => ("decimal", format!("%{n}.")),
        1 => ("decimal", format!("(%{n})")),
        2 => ("decimalEnclosedCircle", format!("%{n}")),
        3 => ("lowerLetter", format!("%{n}.")),
        _ => ("lowerRoman", format!("%{n}.")),
    };
    let font = if format == "decimalEnclosedCircle" {
        let f = escaped(&cfg.font.body);
        format!("<w:rFonts w:ascii=\"{f}\" w:eastAsia=\"{f}\" w:hAnsi=\"{f}\" w:hint=\"eastAsia\"/>")
    } else {
        latin_font(cfg)
    };
    list_level(out, cfg, level, format, &text, &font);
}

fn heading_level(out: &mut String, cfg: &Config, level: u8) {
    let n = level + 1;
    let (format, text, suffix) = match cfg.heading.numbering {
        HeadingNumbering::Chinese => match level {
            0 => ("chineseCountingThousand", "%1、".to_owned(), "nothing"),
            1 => ("chineseCountingThousand", "（%2）".to_owned(), "nothing"),
            2 => ("decimal", "%3.".to_owned(), "space"),
            3 => ("decimal", "（%4）".to_owned(), "nothing"),
            _ => ("decimalEnclosedCircle", format!("%{n}"), "space"),
        },
        HeadingNumbering::Chapter if level == 0 => {
            ("decimal", if cfg.zh { "第%1章".to_owned() } else { "Chapter %1".to_owned() }, "space")
        }
        _ => ("decimal", (1..=n).map(|i| format!("%{i}")).collect::<Vec<_>>().join("."), "space"),
    };
    let link = match (cfg.heading.numbering, style::HEADINGS.get(usize::from(level))) {
        (HeadingNumbering::None, _) | (_, None) => String::new(),
        (_, Some(id)) => format!("<w:pStyle w:val=\"{id}\"/>"),
    };
    // Bare Latin digits are bold to match Heiti, like the Latin text of the heading.
    let digits = format == "decimal" && text.is_ascii();
    let text = escaped(&text);
    let bold = if digits { "<w:rPr><w:b/><w:bCs/></w:rPr>" } else { "" };
    let _ = write!(
        out,
        "<w:lvl w:ilvl=\"{level}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{format}\"/>{link}\
         <w:suff w:val=\"{suffix}\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/>\
         <w:pPr><w:ind w:left=\"0\" w:firstLine=\"0\"/></w:pPr>{bold}</w:lvl>"
    );
}

/// The number Word shows in front of each heading, for the cached table of
/// contents, or `None` where a heading stays unnumbered. `levels` are outline
/// levels (1 to 6) with the heading text.
///
/// Headings that already carry a number (`第1章`, `1.2`, `一、`) keep it alone, and
/// so do front and back matter such as 摘要, 参考文献 or 附录 together with the
/// headings below them. A document whose headings are mostly numbered by hand is
/// left entirely to its own numbers.
pub fn heading_numbers(cfg: &Config, headings: &[(u8, &str)]) -> Vec<Option<String>> {
    if cfg.heading.numbering == HeadingNumbering::None {
        return vec![None; headings.len()];
    }
    let candidates = headings.iter().filter(|(_, t)| !unnumbered_section(t)).count();
    let manual = headings.iter().filter(|(_, t)| manually_numbered(t)).count();
    if manual > 0 && manual * 2 >= candidates {
        return vec![None; headings.len()];
    }
    let mut counters = [0u32; 6];
    let mut skipped_below: Option<u8> = None;
    headings
        .iter()
        .map(|&(level, text)| {
            let level = level.clamp(1, 6);
            if skipped_below.is_some_and(|l| level <= l) {
                skipped_below = None;
            }
            if skipped_below.is_some() || unnumbered_section(text) || manually_numbered(text) {
                skipped_below.get_or_insert(level);
                return None;
            }
            let i = usize::from(level - 1);
            counters[i] += 1;
            counters[i + 1..].iter_mut().for_each(|c| *c = 0);
            Some(number_text(cfg, &counters[..=i]))
        })
        .collect()
}

/// `counters` from the first level to the heading's own, as `heading_level` writes them.
fn number_text(cfg: &Config, counters: &[u32]) -> String {
    let last = *counters.last().unwrap_or(&0);
    let decimal = || counters.iter().map(u32::to_string).collect::<Vec<_>>().join(".");
    match (cfg.heading.numbering, counters.len()) {
        (HeadingNumbering::Chinese, 1) => format!("{}、", chinese_count(last)),
        (HeadingNumbering::Chinese, 2) => format!("（{}）", chinese_count(last)),
        (HeadingNumbering::Chinese, 3) => format!("{last}. "),
        (HeadingNumbering::Chinese, 4) => format!("（{last}）"),
        (HeadingNumbering::Chinese, _) => {
            char::from_u32(0x245F + last.clamp(1, 20)).map_or_else(String::new, |c| format!("{c} "))
        }
        (HeadingNumbering::Chapter, 1) if cfg.zh => format!("第{last}章 "),
        (HeadingNumbering::Chapter, 1) => format!("Chapter {last} "),
        _ => format!("{} ", decimal()),
    }
}

/// 一 … 九十九, as Word's `chineseCountingThousand` writes them.
fn chinese_count(n: u32) -> String {
    const DIGITS: [&str; 10] = ["〇", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    match n {
        0..=9 => DIGITS[n as usize].to_owned(),
        10..=19 => format!("十{}", if n == 10 { "" } else { DIGITS[(n % 10) as usize] }),
        20..=99 => format!(
            "{}十{}",
            DIGITS[(n / 10) as usize],
            if n.is_multiple_of(10) { "" } else { DIGITS[(n % 10) as usize] }
        ),
        _ => n.to_string(),
    }
}

/// Front and back matter that theses leave unnumbered.
pub fn unnumbered_section(text: &str) -> bool {
    let key: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '\u{3000}' | ':' | '：'))
        .flat_map(char::to_lowercase)
        .collect();
    const EXACT: &[&str] = &[
        "abstract",
        "摘要",
        "中文摘要",
        "英文摘要",
        "contents",
        "tableofcontents",
        "目录",
        "references",
        "bibliography",
        "参考文献",
        "致谢",
        "谢辞",
        "acknowledgements",
        "acknowledgments",
        "acknowledgement",
        "acknowledgment",
        "preface",
        "前言",
        "序言",
        "后记",
        "index",
        "索引",
        "glossary",
        "术语表",
        "符号表",
        "主要符号表",
        "符号说明",
        "缩略语",
        "缩略语表",
        "作者简介",
        "个人简历",
        "声明",
        "原创性声明",
        "学位论文原创性声明",
        "关键词",
        "keywords",
    ];
    const PREFIXES: &[&str] = &["附录", "appendix", "攻读", "在学期间"];
    EXACT.contains(&key.as_str()) || PREFIXES.iter().any(|p| key.starts_with(p))
}

/// Whether a heading starts with a number of its own: `第1章`, `第三节`, `1.2`,
/// `3 `, `一、`, `（二）`, `(1)`, `A.1`.
pub fn manually_numbered(text: &str) -> bool {
    let t = text.trim_start();
    let cn = |c: char| "〇零一二三四五六七八九十百两".contains(c);
    if let Some(rest) = t.strip_prefix('第') {
        let rest = rest.trim_start();
        let n = rest.chars().take_while(|c| c.is_ascii_digit() || cn(*c) || *c == ' ').count();
        return n > 0 && rest.chars().nth(n).is_some_and(|c| "章节篇部讲课".contains(c));
    }
    let leading_cn = t.chars().take_while(|c| cn(*c)).count();
    if leading_cn > 0 && t.chars().nth(leading_cn).is_some_and(|c| matches!(c, '、' | '．')) {
        return true;
    }
    for (open, close) in [('（', '）'), ('(', ')')] {
        if let Some(rest) = t.strip_prefix(open) {
            let n = rest.chars().take_while(|c| c.is_ascii_digit() || cn(*c)).count();
            return n > 0 && rest.chars().nth(n) == Some(close);
        }
    }
    // 1, 1.2, 1.2.3, A.1, followed by a space, 、 or the end; years such as 2024 are no numbers.
    let b = t.as_bytes();
    let mut i = 0;
    let mut parts = 0;
    if b.first().is_some_and(u8::is_ascii_uppercase)
        && b.get(1) == Some(&b'.')
        && b.get(2).is_some_and(u8::is_ascii_digit)
    {
        (i, parts) = (2, 1);
    }
    let mut dot = false;
    loop {
        let start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        let digits = i - start;
        if digits == 0 || digits > 3 || (parts == 0 && digits > 2) {
            return false;
        }
        parts += 1;
        if b.get(i) != Some(&b'.') {
            break;
        }
        i += 1;
        if !b.get(i).is_some_and(u8::is_ascii_digit) {
            dot = true;
            break;
        }
    }
    t[i..].chars().next().is_none_or(|c| c.is_whitespace() || (!dot && matches!(c, '、' | '\u{3000}')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_lists_restart_and_bullets_are_shared() {
        let mut n = Numbering::default();
        assert_eq!(n.list(None, 0, 0), n.list(None, 3, 2));
        let (a, b) = (n.list(Some(1), 0, 0), n.list(Some(7), 1, 1));
        assert_ne!(a, b);
        let cfg = Config::default();
        let xml = n.xml(&cfg);
        roxmltree::Document::parse(&xml).unwrap();
        assert!(xml.contains("<w:lvlOverride w:ilvl=\"1\"><w:startOverride w:val=\"7\"/>"));
        // An ordered list inside a bullet list still counts 1. 2. 3.
        assert!(xml.contains("<w:abstractNum w:abstractNumId=\"3\""));
        assert!(xml.contains("w:val=\"%2.\""));
    }

    #[test]
    fn extreme_depth_and_start_are_clamped() {
        let mut n = Numbering::default();
        n.list(Some(u64::MAX), 200, 200);
        let xml = n.xml(&Config::default());
        assert!(xml.contains("w:ilvl=\"8\"") && xml.contains("w:val=\"2147483647\""));
        assert_eq!(list_indent(&Config::default(), 200), list_indent(&Config::default(), 8));
    }

    #[test]
    fn heading_numbers_are_bound_to_styles_only_when_enabled() {
        let mut cfg = Config::default();
        assert!(!Numbering::default().xml(&cfg).contains("pStyle"));
        cfg.heading.numbering = HeadingNumbering::Chinese;
        let xml = Numbering::default().xml(&cfg);
        assert!(xml.contains("%1、") && xml.contains("w:val=\"Heading1\""));
        cfg.heading.numbering = HeadingNumbering::Decimal;
        assert!(Numbering::default().xml(&cfg).contains("%1.%2.%3\""));
    }
    #[test]
    fn hand_numbered_headings_are_recognised() {
        for t in [
            "第1章 绪论",
            "第 2 章 方法",
            "第三章 实验",
            "第十二节 小结",
            "1.1 研究背景",
            "2.1.3 缓存",
            "3 方法",
            "1. Introduction",
            "一、引言",
            "（二）方法",
            "(3) Results",
            "A.1 推导",
            "4.2　实验",
            "1",
        ] {
            assert!(manually_numbered(t), "{t}");
        }
        for t in [
            "绪论",
            "2024 年工作总结",
            "3D 重建",
            "2.5D 渲染",
            "5G 网络",
            "第一印象",
            "Abstract",
            "A 型血",
            "一致性",
        ] {
            assert!(!manually_numbered(t), "{t}");
        }
        for t in [
            "摘　要",
            "Abstract",
            "参考文献",
            "致谢",
            "Acknowledgements",
            "附录 A 部署脚本",
            "Appendix B",
            "目录",
        ] {
            assert!(unnumbered_section(t), "{t}");
        }
        assert!(!unnumbered_section("系统摘要模块") && !unnumbered_section("引言"));
    }

    #[test]
    fn automatic_numbers_skip_front_matter_and_hand_numbered_documents() {
        let mut cfg = Config::default();
        let doc = [
            (1, "Abstract"),
            (1, "引言"),
            (2, "背景"),
            (2, "目标"),
            (3, "细节"),
            (1, "方法"),
            (2, "模型"),
            (1, "参考文献"),
            (1, "附录 A"),
            (2, "推导"),
        ];
        assert!(heading_numbers(&cfg, &doc).iter().all(Option::is_none));
        cfg.heading.numbering = HeadingNumbering::Decimal;
        let numbers = heading_numbers(&cfg, &doc);
        let want = [
            None,
            Some("1 "),
            Some("1.1 "),
            Some("1.2 "),
            Some("1.2.1 "),
            Some("2 "),
            Some("2.1 "),
            None,
            None,
            None,
        ];
        assert_eq!(numbers.iter().map(Option::as_deref).collect::<Vec<_>>(), want);
        cfg.heading.numbering = HeadingNumbering::Chinese;
        assert_eq!(heading_numbers(&cfg, &doc)[5].as_deref(), Some("二、"));
        cfg.heading.numbering = HeadingNumbering::Chapter;
        cfg.zh = true;
        assert_eq!(heading_numbers(&cfg, &doc)[1].as_deref(), Some("第1章 "));
        assert_eq!(heading_numbers(&cfg, &doc)[6].as_deref(), Some("2.1 "));
        let manual =
            [(1, "Abstract"), (1, "第1章 绪论"), (2, "1.1 背景"), (2, "本章小结"), (1, "第2章 方法")];
        assert!(heading_numbers(&cfg, &manual).iter().all(Option::is_none));
        assert_eq!(chinese_count(10), "十");
        assert_eq!(chinese_count(23), "二十三");
        let xml = Numbering::default().xml(&cfg);
        assert!(xml.contains("第%1章") && xml.contains("\"%1.%2\""));
        roxmltree::Document::parse(&xml).unwrap();
    }
}
