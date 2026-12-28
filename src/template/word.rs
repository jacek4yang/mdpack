//! Template components and styles as WordprocessingML.
//!
//! Every template style becomes a named paragraph style (`MdpCoverTitle`),
//! so a person editing the DOCX sees and can change it in Word's style
//! gallery, and `mdpack explain` can attribute each value. Every paragraph
//! carries a private bookmark named after its semantic id, which `query`
//! uses to find it again.

use std::fmt::Write;

use super::expand::{Expanded, Node, Run};
use super::{Align, LineRule, Style, Template};
use crate::config::Config;

/// Word style id of a template style.
pub fn style_id(template: &Template, name: &str) -> String {
    template.spec.styles.get(name).and_then(|s| s.name.clone()).unwrap_or_else(|| {
        let mut id = String::from("Mdp");
        let mut up = true;
        for c in name.chars() {
            if c.is_ascii_alphanumeric() {
                id.push(if up { c.to_ascii_uppercase() } else { c });
                up = false;
            } else {
                up = true;
            }
        }
        id
    })
}

/// Font family a style names: a role of the config or a literal family.
pub fn family<'a>(font: &'a str, cfg: &'a Config) -> &'a str {
    match font {
        "body" => &cfg.font.body,
        "heading" => &cfg.font.heading,
        "emphasis" => &cfg.font.emphasis,
        "latin" => &cfg.font.latin,
        "mono" => &cfg.font.mono,
        other => other,
    }
}

fn twips(pt: f64) -> i64 {
    (pt * 20.0).round() as i64
}

/// `<w:style>` elements for every style of the template, with overrides.
pub fn styles_xml(template: &Template, cfg: &Config, overrides: &[(String, Style)]) -> String {
    let mut out = String::new();
    for name in template.spec.styles.keys() {
        let Some((mut s, _)) = template.resolved_style(name) else { continue };
        for (o, v) in overrides {
            if o == name {
                apply_override(&mut s, v);
            }
        }
        let id = style_id(template, name);
        let _ = write!(
            out,
            "<w:style w:type=\"paragraph\" w:customStyle=\"1\" w:styleId=\"{id}\"><w:name w:val=\"{id}\"/>\
             <w:basedOn w:val=\"Normal\"/><w:qFormat/><w:pPr>"
        );
        if s.keep_with_next == Some(true) {
            out.push_str("<w:keepNext/>");
        }
        if s.keep_lines == Some(true) {
            out.push_str("<w:keepLines/>");
        }
        if s.page_break_before == Some(true) {
            out.push_str("<w:pageBreakBefore/>");
        }
        let size = s.size.map_or(f64::from(cfg.size.body.0), |l| l.pt(f64::from(cfg.size.body.0)));
        let before = s.before.map_or(0.0, |l| l.pt(size));
        let after = s.after.map_or(0.0, |l| l.pt(size));
        let _ = write!(out, "<w:spacing w:before=\"{}\" w:after=\"{}\"", twips(before), twips(after));
        match s.line.as_deref().map(LineRule::parse) {
            Some(Ok(LineRule::Exact(pt))) => {
                let _ = write!(out, " w:line=\"{}\" w:lineRule=\"exact\"", twips(pt));
            }
            Some(Ok(LineRule::AtLeast(pt))) => {
                let _ = write!(out, " w:line=\"{}\" w:lineRule=\"atLeast\"", twips(pt));
            }
            Some(Ok(LineRule::Multiple(m))) => {
                let _ = write!(out, " w:line=\"{}\" w:lineRule=\"auto\"", (m * 240.0).round() as i64);
            }
            _ => out.push_str(" w:line=\"240\" w:lineRule=\"auto\""),
        }
        out.push_str("/>");
        let first = s.first_indent.map(|l| l.pt(size)).unwrap_or(0.0);
        let left = s.left_indent.map(|l| l.pt(size)).unwrap_or(0.0);
        let _ = write!(out, "<w:ind w:left=\"{}\" w:firstLine=\"{}\"/>", twips(left), twips(first));
        let jc = match s.align.unwrap_or_default() {
            Align::Left => "left",
            Align::Center => "center",
            Align::Right => "right",
            Align::Justify => "both",
        };
        let _ = write!(out, "<w:jc w:val=\"{jc}\"/></w:pPr><w:rPr>");
        let font = s.font.as_deref().unwrap_or("body");
        let east = family(font, cfg);
        let latin = s.latin_font.as_deref().map_or_else(|| family("latin", cfg), |f| family(f, cfg));
        let latin = if font == "latin" || font == "mono" { east } else { latin };
        let _ = write!(
            out,
            "<w:rFonts w:ascii=\"{0}\" w:hAnsi=\"{0}\" w:cs=\"{0}\" w:eastAsia=\"{1}\"/>",
            esc(latin),
            esc(if font == "latin" { &cfg.font.body } else { east })
        );
        if s.bold == Some(true) {
            out.push_str("<w:b/><w:bCs/>");
        }
        if s.italic == Some(true) {
            out.push_str("<w:i/><w:iCs/>");
        }
        let hp = (size * 2.0).round() as i64;
        let _ = write!(out, "<w:sz w:val=\"{hp}\"/><w:szCs w:val=\"{hp}\"/></w:rPr></w:style>");
    }
    out
}

pub fn apply_override(s: &mut Style, v: &Style) {
    if v.size.is_some() {
        s.size = v.size;
    }
    if v.before.is_some() {
        s.before = v.before;
    }
    if v.after.is_some() {
        s.after = v.after;
    }
    if v.line.is_some() {
        s.line.clone_from(&v.line);
    }
}

fn esc(s: &str) -> String {
    crate::docx::xml::escaped(s)
}

/// Paragraphs of an expanded component. Ids for bookmarks start at `first_id`.
pub fn component_xml(template: &Template, c: &Expanded, cfg: &Config, first_id: &mut u32) -> String {
    let mut out = String::new();
    for node in &c.nodes {
        match node {
            Node::Para { id, style, runs, .. } => {
                let sid = style_id(template, style);
                let _ = write!(out, "<w:p><w:pPr><w:pStyle w:val=\"{sid}\"/></w:pPr>");
                *first_id += 1;
                let bm = bookmark(id);
                let _ = write!(out, "<w:bookmarkStart w:id=\"{}\" w:name=\"{bm}\"/>", *first_id);
                for r in runs {
                    run(&mut out, r);
                }
                let _ = write!(out, "<w:bookmarkEnd w:id=\"{}\"/></w:p>", *first_id);
            }
            Node::Spacer { height_pt, .. } => {
                let _ = write!(
                    out,
                    "<w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"{}\" w:lineRule=\"exact\"/></w:pPr></w:p>",
                    twips(*height_pt).max(20)
                );
            }
            Node::Slot { .. } => {}
        }
    }
    let _ = cfg;
    out
}

/// Private bookmark of a semantic id: `_mdp_n_cover_core_paper_title`.
pub fn bookmark(id: &str) -> String {
    crate::xref::bookmark("n", id)
}

fn run(out: &mut String, r: &Run) {
    if r.text.is_empty() {
        return;
    }
    out.push_str("<w:r>");
    if r.bold || r.italic || r.sup || r.sub {
        out.push_str("<w:rPr>");
        if r.bold {
            out.push_str("<w:b/><w:bCs/>");
        }
        if r.italic {
            out.push_str("<w:i/><w:iCs/>");
        }
        if r.sup {
            out.push_str("<w:vertAlign w:val=\"superscript\"/>");
        } else if r.sub {
            out.push_str("<w:vertAlign w:val=\"subscript\"/>");
        }
        out.push_str("</w:rPr>");
    }
    crate::docx::xml::text_element(out, &r.text);
    out.push_str("</w:r>");
}

/// A section break that ends a page of its own (cover, declaration): same
/// geometry as the body, no header or footer, so no page number shows.
pub fn own_page_break(cfg: &Config, centered: bool) -> String {
    let full = crate::docx::page::section(cfg, crate::docx::page::Numbers::Continue);
    let mut s = String::with_capacity(full.len());
    let mut rest = full.as_str();
    while let Some(i) = rest.find("<w:headerReference").or_else(|| rest.find("<w:footerReference")) {
        s.push_str(&rest[..i]);
        let end = rest[i..].find("/>").map_or(rest.len(), |e| i + e + 2);
        rest = &rest[end..];
    }
    s.push_str(rest);
    if centered {
        // CT_SectPr order: vAlign comes before noEndnote, titlePg, textDirection, bidi, rtlGutter, docGrid.
        let at = [
            "<w:noEndnote",
            "<w:titlePg",
            "<w:textDirection",
            "<w:bidi",
            "<w:rtlGutter",
            "<w:docGrid",
            "</w:sectPr>",
        ]
        .iter()
        .find_map(|t| s.find(t))
        .unwrap_or(s.len());
        s.insert_str(at, "<w:vAlign w:val=\"center\"/>");
    }
    // The default section type starts a new page.
    format!("<w:p><w:pPr>{s}</w:pPr></w:p>")
}
