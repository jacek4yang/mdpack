//! Display and inline equations as Word paragraphs.

use std::fmt::Write;

use super::xml::{Indent, ParaProps, style, text_element};
use crate::config::Config;
use crate::math::MathOutput;
use crate::text::char_width;

pub fn write_inline(out: &mut String, math: &MathOutput) {
    if !math.omml.is_empty() {
        alternatives(out, math, |out, omml| {
            let _ = write!(out, "<m:oMath>{omml}</m:oMath>");
        });
    }
}

/// Write `math.omml` for Word. If there is a fallback, both variants go into an
/// `AlternateContent`: LibreOffice does not claim to know Word 2013's namespace and
/// therefore takes the second one.
fn alternatives(out: &mut String, math: &MathOutput, element: impl Fn(&mut String, &str)) {
    let Some(fallback) = &math.fallback else { return element(out, &math.omml) };
    out.push_str(
        "<mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\">\
         <mc:Choice Requires=\"w15\" xmlns:w15=\"http://schemas.microsoft.com/office/word/2012/wordml\">",
    );
    element(out, &math.omml);
    out.push_str("</mc:Choice><mc:Fallback>");
    element(out, fallback);
    out.push_str("</mc:Fallback></mc:AlternateContent>");
}

/// One or more complete block-level elements. `avail`/`indent` in twips.
/// Returns true if the last element written is a table.
///
/// Numbered equations use a borderless table: the equation stays centred on the
/// text width and the number flush right, in every word processor.
pub fn write_display(
    out: &mut String,
    math: &MathOutput,
    avail: i32,
    indent: i32,
    cfg: &Config,
    bookmark: Option<(u32, &str)>,
) -> bool {
    if math.omml.is_empty() {
        return false;
    }
    let Some(tag) = &math.tag else {
        let shift = (indent != 0).then_some(Indent { left: indent, right: 0, first: 0 });
        equation(out, math, shift);
        return false;
    };
    let em = cfg.size.body.twips();
    let number: f32 = tag.chars().map(|c| char_width(c, false)).sum::<f32>() + 0.7;
    let side = ((number * em as f32) as i32 + em / 2).clamp(avail / 10, avail / 3);
    let middle = avail - 2 * side;
    let _ = write!(
        out,
        "<w:tbl><w:tblPr><w:tblW w:w=\"{avail}\" w:type=\"dxa\"/><w:tblInd w:w=\"{indent}\" w:type=\"dxa\"/>\
         <w:tblLayout w:type=\"fixed\"/><w:tblCellMar><w:left w:w=\"0\" w:type=\"dxa\"/>\
         <w:right w:w=\"0\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w=\"{side}\"/>\
         <w:gridCol w:w=\"{middle}\"/><w:gridCol w:w=\"{side}\"/></w:tblGrid><w:tr><w:trPr><w:cantSplit/></w:trPr>"
    );
    cell(out, side);
    ParaProps::new(style::EQUATION).write(open_paragraph(out));
    out.push_str("</w:p></w:tc>");
    cell(out, middle);
    equation(out, math, None);
    out.push_str("</w:tc>");
    cell(out, side);
    ParaProps { align: Some("right"), ..ParaProps::new(style::EQUATION) }.write(open_paragraph(out));
    if let Some((id, name)) = bookmark {
        let _ = write!(out, "<w:bookmarkStart w:id=\"{id}\" w:name=\"{name}\"/>");
    }
    out.push_str("<w:r>");
    text_element(out, &format!("({tag})"));
    out.push_str("</w:r>");
    if let Some((id, _)) = bookmark {
        let _ = write!(out, "<w:bookmarkEnd w:id=\"{id}\"/>");
    }
    out.push_str("</w:p></w:tc></w:tr></w:tbl>");
    true
}

fn cell(out: &mut String, width: i32) {
    let _ = write!(
        out,
        "<w:tc><w:tcPr><w:tcW w:w=\"{width}\" w:type=\"dxa\"/><w:vAlign w:val=\"center\"/></w:tcPr>"
    );
}

fn open_paragraph(out: &mut String) -> &mut String {
    out.push_str("<w:p>");
    out
}

fn equation(out: &mut String, math: &MathOutput, indent: Option<Indent>) {
    ParaProps { indent, ..ParaProps::new(style::EQUATION) }.write(open_paragraph(out));
    alternatives(out, math, |out, omml| {
        let _ = write!(
            out,
            "<m:oMathPara><m:oMathParaPr><m:jc m:val=\"center\"/></m:oMathParaPr><m:oMath>{omml}</m:oMath></m:oMathPara>"
        );
    });
    out.push_str("</w:p>");
}
