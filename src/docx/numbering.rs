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
        _ => ("decimal", (1..=n).map(|i| format!("%{i}")).collect::<Vec<_>>().join("."), "space"),
    };
    let link = match (cfg.heading.numbering, style::HEADINGS.get(usize::from(level))) {
        (HeadingNumbering::None, _) | (_, None) => String::new(),
        (_, Some(id)) => format!("<w:pStyle w:val=\"{id}\"/>"),
    };
    // Bare Latin digits are bold to match Heiti, like the Latin text of the heading.
    let digits = format == "decimal" && !text.starts_with('（');
    let bold = if digits { "<w:rPr><w:b/><w:bCs/></w:rPr>" } else { "" };
    let _ = write!(
        out,
        "<w:lvl w:ilvl=\"{level}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{format}\"/>{link}\
         <w:suff w:val=\"{suffix}\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/>\
         <w:pPr><w:ind w:left=\"0\" w:firstLine=\"0\"/></w:pPr>{bold}</w:lvl>"
    );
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
}
