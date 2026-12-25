//! Page geometry, header and footer.

use std::fmt::Write;

use super::styles::footnote_format;
use super::xml::{Face, ParaProps, RunFormat, field, style};
use super::{DocInfo, runs};
use crate::config::{Config, mm};
use crate::text::has_cjk;

/// `<w:sectPr>`; refers to the header and footer as `rIdHeader` and `rIdFooter`.
pub fn section_xml(cfg: &Config) -> String {
    section(cfg, Numbers::Continue)
}

/// Page numbers of a section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Numbers {
    Continue,
    /// i, ii, iii for the front matter.
    Roman,
    /// The text after roman front matter starts again at 1.
    Restart,
}

/// Section properties with page numbering of their own.
pub fn section(cfg: &Config, numbers: Numbers) -> String {
    let mut out = String::from("<w:sectPr>");
    for (template, element, id) in [
        (&cfg.page.header, "headerReference", "rIdHeader"),
        (&cfg.page.footer, "footerReference", "rIdFooter"),
    ] {
        if !template.is_empty() {
            let _ = write!(out, "<w:{element} w:type=\"default\" r:id=\"{id}\"/>");
        }
    }
    let notes = footnote_format(cfg);
    if !notes.is_empty() {
        let _ = write!(out, "<w:footnotePr>{notes}</w:footnotePr>");
    }
    let (w, h) = cfg.paper();
    let p = &cfg.page;
    // Header and footer sit in the outer 60 % of the margin.
    let edge = |margin: f32| mm(margin * 0.6).min(mm(17.5));
    let _ = write!(
        out,
        "<w:pgSz w:w=\"{w}\" w:h=\"{h}\"{}/><w:pgMar w:top=\"{}\" w:right=\"{}\" w:bottom=\"{}\" w:left=\"{}\" \
         w:header=\"{}\" w:footer=\"{}\" w:gutter=\"0\"/>{}<w:cols w:space=\"425\"/><w:docGrid w:linePitch=\"312\"/>\
         </w:sectPr>",
        if p.landscape { " w:orient=\"landscape\"" } else { "" },
        mm(p.margin_top),
        mm(p.margin_right),
        mm(p.margin_bottom),
        mm(p.margin_left),
        edge(p.margin_top),
        edge(p.margin_bottom),
        match numbers {
            Numbers::Continue => "",
            Numbers::Roman => "<w:pgNumType w:fmt=\"lowerRoman\" w:start=\"1\"/>",
            Numbers::Restart => "<w:pgNumType w:fmt=\"decimal\" w:start=\"1\"/>",
        },
    );
    out
}

/// `None` when the template is empty.
pub fn header_xml(cfg: &Config, info: &DocInfo) -> Option<String> {
    part("hdr", style::HEADER, &cfg.page.header, cfg, info)
}

pub fn footer_xml(cfg: &Config, info: &DocInfo) -> Option<String> {
    part("ftr", style::FOOTER, &cfg.page.footer, cfg, info)
}

fn part(root: &str, style: &str, template: &str, cfg: &Config, info: &DocInfo) -> Option<String> {
    if template.is_empty() {
        return None;
    }
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:{root} \
         xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">"
    );
    // One line per template line. Tabs split a line into left, centre and right.
    for line in template.lines() {
        out.push_str("<w:p>");
        let align = line.contains('\t').then_some("left");
        ParaProps { align, ..ParaProps::new(style) }.write(&mut out);
        template_line(&mut out, line, cfg, info);
        out.push_str("</w:p>");
    }
    let _ = write!(out, "</w:{root}>");
    Some(out)
}

fn template_line(out: &mut String, line: &str, cfg: &Config, info: &DocInfo) {
    let text = |out: &mut String, s: &str| {
        if !s.is_empty() {
            runs::write_text(out, s, RunFormat::default(), Face::Body, has_cjk(line) || has_cjk(s), cfg);
        }
    };
    let mut rest = line;
    while let Some(open) = rest.find('{') {
        text(out, &rest[..open]);
        rest = &rest[open..];
        let Some(close) = rest.find('}') else { break };
        match &rest[1..close] {
            "page" => field(out, "PAGE", "1", ""),
            "pages" => field(out, "NUMPAGES", "1", ""),
            "title" => text(out, info.title.as_deref().unwrap_or("")),
            "author" => text(out, &info.authors.join(if cfg.zh { "，" } else { ", " })),
            "date" => text(out, info.date.as_deref().unwrap_or("")),
            _ => text(out, &rest[..=close]), // not a placeholder
        }
        rest = &rest[close + 1..];
    }
    text(out, rest);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::FootnoteMarks;

    #[test]
    fn templates_expand_to_text_and_fields() {
        let mut cfg = Config::default();
        assert!(header_xml(&cfg, &DocInfo::default()).is_none());
        cfg.page.header = "{title}\t\t第 {page}/{pages} 页 {x} {".into();
        let info = DocInfo { title: Some("A & B".into()), ..DocInfo::default() };
        let xml = header_xml(&cfg, &info).unwrap();
        roxmltree::Document::parse(&xml).unwrap();
        for part in ["A &amp; B", " PAGE ", " NUMPAGES ", "{x}", "<w:tab/>", "w:val=\"left\""] {
            assert!(xml.contains(part), "{part}\n{xml}");
        }
    }

    #[test]
    fn section_references_only_existing_parts() {
        let mut cfg = Config::default();
        cfg.footnote.marks = FootnoteMarks::Circled;
        let xml = section_xml(&cfg);
        assert!(!xml.contains("rIdHeader") && xml.contains("rIdFooter") && xml.contains("eachPage"));
        assert!(xml.contains("w:w=\"11906\" w:h=\"16838\""));
        let roman = section(&cfg, Numbers::Roman);
        assert!(roman.contains("lowerRoman") && roman.find("pgNumType") < roman.find("<w:cols"));
        assert!(section(&cfg, Numbers::Restart).contains("w:start=\"1\""));
    }
}
