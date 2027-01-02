//! styles.xml, settings.xml and fontTable.xml.
//!
//! All typography lives in named styles, so a finished document can be
//! restyled in Word without touching a single paragraph.

use std::fmt::Write;

use super::numbering::HEADING_NUM;
use super::runs::mono_half_points;
use super::xml::{escaped, style};
use crate::config::{Config, FootnoteMarks, HeadingNumbering};

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const W: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"";

/// Distance of the code box text from the text margins, in twips. The border is
/// drawn outside the text, so this keeps it inside the margins.
pub const CODE_INSET: i32 = 120;

/// Space before and after headings, in points; the PDF uses the same values.
pub const HEADING_SPACE: [(f32, f32); 6] =
    [(15.0, 9.0), (11.0, 6.0), (8.0, 4.0), (6.0, 3.0), (4.0, 2.0), (4.0, 2.0)];
/// Line spacing of headings and table text, as multiples of single spacing.
pub const HEADING_LINE: f32 = 1.2;
pub const TABLE_LINE: f32 = 1.15;

/// Kinds of paragraph styles in the order they are written.
struct Paragraph<'a> {
    id: &'a str,
    name: &'a str,
    based_on: &'a str,
    next: &'a str,
    priority: u8,
    ppr: String,
    rpr: String,
}

/// Line spacing (a multiple of single spacing) with space before and after in points.
fn spacing(before: f32, after: f32, line: f32) -> String {
    let twips = |v: f32| (v * 20.0).round() as i32;
    format!(
        "<w:spacing w:before=\"{}\" w:after=\"{}\" w:line=\"{}\" w:lineRule=\"auto\"/>",
        twips(before),
        twips(after),
        (line * 240.0).round() as i32
    )
}

/// Spacing of body text: `paragraph.line_spacing`, or `paragraph.line_height` as
/// a minimum so that taller inline formulas are never clipped.
fn text_spacing(cfg: &Config, before: f32, after: f32) -> String {
    let height = cfg.paragraph.line_height;
    if height <= 0.0 {
        return spacing(before, after, cfg.paragraph.line_spacing);
    }
    let twips = |v: f32| (v * 20.0).round() as i32;
    format!(
        "<w:spacing w:before=\"{}\" w:after=\"{}\" w:line=\"{}\" w:lineRule=\"{}\"/>",
        twips(before),
        twips(after),
        twips(height),
        cfg.paragraph.line_rule.word()
    )
}

fn size(half_points: i32) -> String {
    format!("<w:sz w:val=\"{half_points}\"/><w:szCs w:val=\"{half_points}\"/>")
}

fn east_asia(font: &str) -> String {
    format!("<w:rFonts w:eastAsia=\"{}\"/>", escaped(font))
}

/// Half points of the type used in tables with many columns.
pub(super) fn small_table(cfg: &Config) -> i32 {
    cfg.size.table.half_points().min(18)
}

/// Advance width of the monospaced font in em.
pub(super) fn mono_advance(cfg: &Config) -> f32 {
    if cfg.font.mono.eq_ignore_ascii_case("Consolas") { 0.55 } else { 0.6 }
}

/// Tab stops every four characters of code, measured from the text margin.
pub(super) fn code_tabs(cfg: &Config, left: i32) -> [i32; 12] {
    let step = cfg.size.code.twips() as f32 * mono_advance(cfg) * 4.0;
    std::array::from_fn(|i| left + (step * (i + 1) as f32).round() as i32)
}

pub fn styles_xml(cfg: &Config) -> String {
    let mut out = String::with_capacity(16 * 1024);
    out.push_str(HEAD);
    let _ = write!(out, "<w:styles {W}>");
    defaults(&mut out, cfg);
    latent_styles(&mut out);
    normal(&mut out, cfg);
    for p in paragraph_styles(cfg) {
        let _ = write!(
            out,
            "<w:style w:type=\"paragraph\"{} w:styleId=\"{}\"><w:name w:val=\"{}\"/><w:basedOn w:val=\"{}\"/>\
             <w:next w:val=\"{}\"/><w:uiPriority w:val=\"{}\"/><w:qFormat/><w:pPr>{}</w:pPr>",
            if is_custom(p.id) { " w:customStyle=\"1\"" } else { "" },
            p.id,
            p.name,
            p.based_on,
            p.next,
            p.priority,
            p.ppr
        );
        if !p.rpr.is_empty() {
            let _ = write!(out, "<w:rPr>{}</w:rPr>", p.rpr);
        }
        out.push_str("</w:style>");
    }
    character_styles(&mut out, cfg);
    table_styles(&mut out, cfg);
    out.push_str("</w:styles>");
    out
}

/// Styles that are not part of Word's built-in set.
fn is_custom(id: &str) -> bool {
    matches!(
        id,
        style::BODY_FLUSH
            | style::AUTHOR
            | style::ABSTRACT
            | style::CODE
            | style::FIGURE
            | style::EQUATION
            | style::TABLE_TEXT
            | style::TABLE_HEAD
            | style::TABLE_TEXT_SMALL
            | style::TABLE_HEAD_SMALL
            | style::RULE
            | style::SPACER
    )
}

fn defaults(out: &mut String, cfg: &Config) {
    let latin = escaped(&cfg.font.latin);
    let _ = write!(
        out,
        "<w:docDefaults><w:rPrDefault><w:rPr>\
         <w:rFonts w:ascii=\"{latin}\" w:eastAsia=\"{}\" w:hAnsi=\"{latin}\" w:cs=\"{latin}\"/>{}{}\
         <w:lang w:val=\"en-US\" w:eastAsia=\"zh-CN\" w:bidi=\"ar-SA\"/></w:rPr></w:rPrDefault>\
         <w:pPrDefault><w:pPr><w:spacing w:before=\"0\" w:after=\"0\"/></w:pPr></w:pPrDefault></w:docDefaults>",
        escaped(&cfg.font.body),
        color(&cfg.color.text.to_string()),
        size(cfg.size.body.half_points()),
    );
}

/// Black is left automatic so that it also works on dark page backgrounds.
fn color(hex: &str) -> String {
    if hex == "000000" { String::new() } else { format!("<w:color w:val=\"{hex}\"/>") }
}

fn latent_styles(out: &mut String) {
    out.push_str(
        "<w:latentStyles w:defLockedState=\"0\" w:defUIPriority=\"99\" w:defSemiHidden=\"0\" \
         w:defUnhideWhenUsed=\"0\" w:defQFormat=\"0\" w:count=\"376\">",
    );
    for (name, priority) in
        [("Normal", 0), ("heading 1", 9), ("Title", 10), ("Subtitle", 11), ("caption", 35)]
    {
        let _ =
            write!(out, "<w:lsdException w:name=\"{name}\" w:uiPriority=\"{priority}\" w:qFormat=\"1\"/>");
    }
    for name in ["heading 7", "heading 8", "heading 9"] {
        let _ = write!(
            out,
            "<w:lsdException w:name=\"{name}\" w:semiHidden=\"1\" w:uiPriority=\"9\" \
             w:unhideWhenUsed=\"1\" w:qFormat=\"1\"/>"
        );
    }
    out.push_str("</w:latentStyles>");
}

fn normal(out: &mut String, cfg: &Config) {
    let _ = write!(
        out,
        "<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/>\
         <w:qFormat/><w:pPr><w:widowControl/><w:kinsoku/><w:wordWrap/><w:overflowPunct/><w:autoSpaceDE/>\
         <w:autoSpaceDN/><w:adjustRightInd/><w:snapToGrid w:val=\"0\"/>{}<w:jc w:val=\"{}\"/></w:pPr></w:style>",
        text_spacing(cfg, 0.0, 0.0),
        if cfg.paragraph.justify { "both" } else { "left" },
    );
}

fn paragraph_styles(cfg: &Config) -> Vec<Paragraph<'static>> {
    let em = cfg.size.body.twips();
    let (font, sizes) = (&cfg.font, &cfg.size);
    let rule = &cfg.color.rule;
    let muted = color(&cfg.color.muted.to_string());
    let heading_color = color(&cfg.color.heading.to_string());
    let line = cfg.paragraph.line_spacing;
    // Compact text follows the body spacing, but less strongly.
    let compact = 1.0 + (line - 1.0) * 0.5;
    let width = cfg.text_width();
    let border = |side: &str, weight: i32, space: i32| {
        format!("<w:{side} w:val=\"single\" w:sz=\"{weight}\" w:space=\"{space}\" w:color=\"{rule}\"/>")
    };
    let centered = "<w:jc w:val=\"center\"/>";
    let flush = "<w:ind w:firstLineChars=\"0\" w:firstLine=\"0\"/>";
    let p = |id, name, based_on, next, priority, ppr, rpr| Paragraph {
        id,
        name,
        based_on,
        next,
        priority,
        ppr,
        rpr,
    };

    let chars = cfg.paragraph.first_line_indent;
    let mut styles = vec![
        p(
            style::BODY,
            "Body Text",
            "Normal",
            style::BODY,
            1,
            format!(
                "{}<w:ind w:firstLineChars=\"{}\" w:firstLine=\"{}\"/>",
                text_spacing(cfg, 0.0, cfg.paragraph.space_after),
                (chars * 100.0).round() as i32,
                (chars * em as f32).round() as i32
            ),
            String::new(),
        ),
        p(style::BODY_FLUSH, "Body Text Flush", style::BODY, style::BODY, 1, flush.into(), String::new()),
        p(
            style::TITLE,
            "Title",
            "Normal",
            style::BODY,
            10,
            format!("<w:keepNext/><w:keepLines/>{}{centered}", spacing(6.0, 12.0, 1.2)),
            format!("{}{heading_color}{}", east_asia(&font.heading), size(sizes.title.half_points())),
        ),
        p(
            style::SUBTITLE,
            "Subtitle",
            "Normal",
            style::AUTHOR,
            11,
            format!("<w:keepNext/><w:keepLines/>{}{centered}", spacing(0.0, 8.0, 1.2)),
            format!("{}{}", east_asia(&font.emphasis), size(sizes.h2.half_points())),
        ),
        p(
            style::AUTHOR,
            "Author",
            "Normal",
            style::BODY,
            12,
            format!("<w:keepNext/>{}{centered}", spacing(0.0, 4.0, 1.2)),
            east_asia(&font.emphasis),
        ),
        p(
            style::ABSTRACT,
            "Abstract",
            "Normal",
            style::ABSTRACT,
            13,
            format!(
                "{}<w:ind w:leftChars=\"200\" w:left=\"{ind}\" w:rightChars=\"200\" w:right=\"{ind}\"/>",
                spacing(3.0, 3.0, compact + 0.05),
                ind = em * 2
            ),
            size((sizes.body.half_points() - 3).max(15)),
        ),
    ];

    const HEADING_NAMES: [&str; 6] =
        ["heading 1", "heading 2", "heading 3", "heading 4", "heading 5", "heading 6"];
    let heading_sizes = [sizes.h1, sizes.h2, sizes.h3, sizes.h4, sizes.h5, sizes.h6];
    for level in 0..6 {
        let number = match cfg.heading.numbering {
            HeadingNumbering::None => String::new(),
            _ => format!("<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{HEADING_NUM}\"/></w:numPr>"),
        };
        let (before, after) = HEADING_SPACE[level];
        // Size alone no longer tells the lower levels apart: the last two are
        // indented like a paragraph, the very last one is also a shade lighter.
        let indent = if level < 4 {
            String::new()
        } else {
            let twips = (chars * heading_sizes[level].twips() as f32).round() as i32;
            format!(
                "<w:ind w:firstLineChars=\"{}\" w:firstLine=\"{twips}\"/>",
                (chars * 100.0).round() as i32
            )
        };
        let shade = if level == 5 && heading_color.is_empty() {
            "<w:color w:val=\"404040\"/>".to_owned()
        } else {
            heading_color.clone()
        };
        let align = if level == 0 && cfg.heading.center_h1 { "center" } else { "left" };
        let page_break = if level == 0 && cfg.heading.break_before_h1 { "<w:pageBreakBefore/>" } else { "" };
        styles.push(p(
            style::HEADINGS[level],
            HEADING_NAMES[level],
            "Normal",
            style::BODY,
            9,
            format!(
                "<w:keepNext/><w:keepLines/>{page_break}{number}{}{indent}<w:jc w:val=\"{align}\"/>\
                 <w:outlineLvl w:val=\"{level}\"/>",
                spacing(before, after, HEADING_LINE)
            ),
            format!("{}{shade}{}", east_asia(&font.heading), size(heading_sizes[level].half_points())),
        ));
    }

    let code_font = format!(
        "<w:rFonts w:ascii=\"{m}\" w:hAnsi=\"{m}\" w:cs=\"{m}\"/><w:noProof/>{}",
        size(sizes.code.half_points()),
        m = escaped(&font.mono)
    );
    let code_box: String = ["top", "left", "bottom", "right"].map(|s| border(s, 4, 3)).concat();
    let mut code_tab_xml = String::from("<w:tabs>");
    for pos in code_tabs(cfg, CODE_INSET) {
        let _ = write!(code_tab_xml, "<w:tab w:val=\"left\" w:pos=\"{pos}\"/>");
    }
    code_tab_xml.push_str("</w:tabs>");

    let running_tabs = format!(
        "<w:tabs><w:tab w:val=\"center\" w:pos=\"{}\"/><w:tab w:val=\"right\" w:pos=\"{width}\"/></w:tabs>",
        width / 2
    );
    let note = sizes.footnote.twips();
    styles.extend([
        p(style::LIST, "List Paragraph", "Normal", style::LIST, 34, text_spacing(cfg, 0.0, 0.0), String::new()),
        p(
            style::QUOTE,
            "Quote",
            "Normal",
            style::QUOTE,
            29,
            format!(
                "<w:pBdr>{}</w:pBdr>{}<w:ind w:left=\"{}\" w:right=\"{em}\"/><w:contextualSpacing/>",
                border("left", 12, 9),
                text_spacing(cfg, 4.0, 4.0),
                em * 2
            ),
            format!("{}{}", east_asia(&font.emphasis), size(sizes.quote.half_points())),
        ),
        p(
            style::CODE,
            "Source Code",
            "Normal",
            style::CODE,
            30,
            format!(
                "<w:pBdr>{code_box}</w:pBdr>\
                 <w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>{code_tab_xml}<w:suppressAutoHyphens/>\
                 <w:kinsoku w:val=\"0\"/><w:wordWrap w:val=\"0\"/><w:overflowPunct w:val=\"0\"/>\
                 <w:autoSpaceDE w:val=\"0\"/><w:autoSpaceDN w:val=\"0\"/>{}\
                 <w:ind w:left=\"{CODE_INSET}\" w:right=\"{CODE_INSET}\"/><w:contextualSpacing/><w:jc w:val=\"left\"/>",
                cfg.color.code_background,
                spacing(6.0, 6.0, 1.1),
            ),
            code_font,
        ),
        p(
            style::FIGURE,
            "Figure",
            "Normal",
            style::CAPTION,
            31,
            format!("{}{centered}", spacing(6.0, 3.0, 1.0)),
            String::new(),
        ),
        p(
            style::CAPTION,
            "caption",
            "Normal",
            style::BODY,
            35,
            format!("<w:keepLines/>{}{centered}", spacing(0.0, 8.0, 1.2)),
            size(sizes.caption.half_points()),
        ),
        p(
            style::EQUATION,
            "Equation",
            "Normal",
            style::BODY,
            32,
            format!("{}{centered}", spacing(4.0, 4.0, 1.15)),
            String::new(),
        ),
        p(
            style::TABLE_TEXT,
            "Table Text",
            "Normal",
            style::TABLE_TEXT,
            33,
            format!("{}<w:jc w:val=\"left\"/>", spacing(0.0, 0.0, TABLE_LINE)),
            size(sizes.table.half_points()),
        ),
        p(
            style::TABLE_HEAD,
            "Table Head",
            style::TABLE_TEXT,
            style::TABLE_TEXT,
            33,
            "<w:keepNext/>".into(),
            format!("{}{heading_color}", east_asia(&font.heading)),
        ),
        p(
            style::TABLE_TEXT_SMALL,
            "Table Text Small",
            style::TABLE_TEXT,
            style::TABLE_TEXT_SMALL,
            33,
            String::new(),
            size(small_table(cfg)),
        ),
        p(
            style::TABLE_HEAD_SMALL,
            "Table Head Small",
            style::TABLE_HEAD,
            style::TABLE_TEXT_SMALL,
            33,
            String::new(),
            size(small_table(cfg)),
        ),
        p(
            style::RULE,
            "Horizontal Rule",
            "Normal",
            style::BODY,
            36,
            format!(
                "<w:pBdr>{}</w:pBdr><w:spacing w:before=\"0\" w:after=\"160\" w:line=\"160\" w:lineRule=\"exact\"/>",
                border("bottom", 4, 1)
            ),
            size(4),
        ),
        p(
            style::SPACER,
            "Spacer",
            "Normal",
            style::BODY,
            98,
            "<w:spacing w:before=\"0\" w:after=\"0\" w:line=\"40\" w:lineRule=\"exact\"/>".into(),
            size(2),
        ),
        p(
            style::FOOTNOTE_TEXT,
            "footnote text",
            "Normal",
            style::FOOTNOTE_TEXT,
            99,
            format!(
                "{}<w:ind w:left=\"{note}\" w:hanging=\"{note}\"/><w:jc w:val=\"{}\"/>",
                spacing(0.0, 1.0, 1.1),
                if cfg.paragraph.justify { "both" } else { "left" }
            ),
            size(sizes.footnote.half_points()),
        ),
        p(
            style::HEADER,
            "header",
            "Normal",
            style::HEADER,
            99,
            format!("<w:pBdr>{}</w:pBdr>{running_tabs}{}{centered}", border("bottom", 4, 4), spacing(0.0, 0.0, 1.0)),
            format!("{muted}{}", size(18)),
        ),
        p(
            style::FOOTER,
            "footer",
            "Normal",
            style::FOOTER,
            99,
            format!("{running_tabs}{}{centered}", spacing(0.0, 0.0, 1.0)),
            size(18),
        ),
        p(
            style::TOC_HEADING,
            "TOC Heading",
            "Normal",
            style::BODY,
            39,
            format!("<w:keepNext/><w:keepLines/>{}{centered}", spacing(12.0, 8.0, 1.2)),
            format!("{}{heading_color}{}", east_asia(&font.heading), size(sizes.h1.half_points())),
        ),
    ]);

    const TOC_NAMES: [&str; 6] = ["toc 1", "toc 2", "toc 3", "toc 4", "toc 5", "toc 6"];
    for (level, name) in TOC_NAMES.into_iter().enumerate() {
        styles.push(p(
            style::TOC[level],
            name,
            "Normal",
            style::BODY,
            39,
            format!(
                "<w:tabs><w:tab w:val=\"right\" w:leader=\"dot\" w:pos=\"{width}\"/></w:tabs>{}\
                 <w:ind w:left=\"{}\" w:right=\"{}\"/><w:jc w:val=\"left\"/>",
                spacing(if level == 0 { 2.0 } else { 0.0 }, 0.0, compact),
                em * 2 * level as i32,
                em * 2
            ),
            // Chapters stand out in Heiti, as in printed theses.
            if level == 0 { east_asia(&font.heading) } else { String::new() },
        ));
    }
    styles
}

fn character_styles(out: &mut String, cfg: &Config) {
    out.push_str(
        "<w:style w:type=\"character\" w:default=\"1\" w:styleId=\"DefaultParagraphFont\">\
         <w:name w:val=\"Default Paragraph Font\"/><w:uiPriority w:val=\"1\"/><w:semiHidden/><w:unhideWhenUsed/></w:style>",
    );
    let mono = escaped(&cfg.font.mono);
    let styles = [
        (style::STRONG, "Strong", 22, format!("{}<w:b/><w:bCs/>", east_asia(&cfg.font.heading))),
        (style::EMPHASIS, "Emphasis", 20, format!("{}<w:i/><w:iCs/>", east_asia(&cfg.font.emphasis))),
        (
            style::INLINE_CODE,
            "Inline Code",
            30,
            format!(
                "<w:rFonts w:ascii=\"{mono}\" w:hAnsi=\"{mono}\" w:cs=\"{mono}\"/><w:noProof/>{}\
                 <w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>",
                size(mono_half_points(cfg.size.body.half_points())),
                cfg.color.code_background
            ),
        ),
        (
            style::HYPERLINK,
            "Hyperlink",
            99,
            format!(
                "{}<w:u w:val=\"single\" w:color=\"{}\"/>",
                color(&cfg.color.link.to_string()),
                cfg.color.rule
            ),
        ),
        (style::FOOTNOTE_REFERENCE, "footnote reference", 99, "<w:vertAlign w:val=\"superscript\"/>".into()),
    ];
    for (id, name, priority, rpr) in styles {
        let custom = if id == style::INLINE_CODE { " w:customStyle=\"1\"" } else { "" };
        let _ = write!(
            out,
            "<w:style w:type=\"character\"{custom} w:styleId=\"{id}\"><w:name w:val=\"{name}\"/>\
             <w:basedOn w:val=\"DefaultParagraphFont\"/><w:uiPriority w:val=\"{priority}\"/><w:qFormat/>\
             <w:rPr>{rpr}</w:rPr></w:style>"
        );
    }
}

fn table_styles(out: &mut String, cfg: &Config) {
    let rule = |side: &str, points: f32| {
        if points <= 0.0 {
            return format!("<w:{side} w:val=\"nil\"/>");
        }
        let eighths = (points * 8.0).round().max(2.0) as i32;
        format!(
            "<w:{side} w:val=\"single\" w:sz=\"{eighths}\" w:space=\"0\" w:color=\"{}\"/>",
            cfg.color.text
        )
    };
    let _ = write!(
        out,
        "<w:style w:type=\"table\" w:default=\"1\" w:styleId=\"TableNormal\"><w:name w:val=\"Normal Table\"/>\
         <w:uiPriority w:val=\"99\"/><w:semiHidden/><w:unhideWhenUsed/><w:tblPr><w:tblInd w:w=\"0\" w:type=\"dxa\"/>\
         <w:tblCellMar><w:top w:w=\"0\" w:type=\"dxa\"/><w:left w:w=\"108\" w:type=\"dxa\"/>\
         <w:bottom w:w=\"0\" w:type=\"dxa\"/><w:right w:w=\"108\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr></w:style>\
         <w:style w:type=\"table\" w:customStyle=\"1\" w:styleId=\"{}\"><w:name w:val=\"Three-Line Table\"/>\
         <w:basedOn w:val=\"TableNormal\"/><w:uiPriority w:val=\"40\"/><w:qFormat/>\
         <w:tblPr><w:tblBorders>{}{}</w:tblBorders></w:tblPr>\
         <w:tblStylePr w:type=\"firstRow\"><w:tblPr/><w:trPr><w:tblHeader/></w:trPr>\
         <w:tcPr><w:tcBorders>{}</w:tcBorders></w:tcPr></w:tblStylePr></w:style>\
         <w:style w:type=\"numbering\" w:default=\"1\" w:styleId=\"NoList\"><w:name w:val=\"No List\"/>\
         <w:uiPriority w:val=\"99\"/><w:semiHidden/><w:unhideWhenUsed/></w:style>",
        style::THREE_LINE,
        rule("top", cfg.table.top_rule),
        rule("bottom", cfg.table.bottom_rule),
        rule("bottom", cfg.table.header_rule),
    );
}

/// Footnote numbering shared by settings.xml and the section properties.
pub(super) fn footnote_format(cfg: &Config) -> &'static str {
    match cfg.footnote.marks {
        FootnoteMarks::Decimal => "",
        FootnoteMarks::Circled => {
            "<w:numFmt w:val=\"decimalEnclosedCircleChinese\"/><w:numRestart w:val=\"eachPage\"/>"
        }
    }
}

pub fn settings_xml(cfg: &Config, update_fields: bool) -> String {
    let mut compat = String::new();
    for (name, value) in [
        ("compatibilityMode", "15"),
        ("overrideTableStyleFontSizeAndJustification", "1"),
        ("enableOpenTypeFeatures", "1"),
        ("doNotFlipMirrorIndents", "1"),
        ("differentiateMultirowTableHeaders", "1"),
    ] {
        let _ = write!(
            compat,
            "<w:compatSetting w:name=\"{name}\" w:uri=\"http://schemas.microsoft.com/office/word\" w:val=\"{value}\"/>"
        );
    }
    format!(
        "{HEAD}<w:settings {W} xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\">\
         <w:zoom w:percent=\"100\"/>{embed}<w:bordersDoNotSurroundHeader/><w:bordersDoNotSurroundFooter/>\
         <w:defaultTabStop w:val=\"{tab}\"/>\
         <w:characterSpacingControl w:val=\"compressPunctuation\"/>{update}\
         <w:footnotePr>{notes}<w:footnote w:id=\"-1\"/><w:footnote w:id=\"0\"/></w:footnotePr>\
         <w:compat><w:spaceForUL/><w:balanceSingleByteDoubleByteWidth/><w:doNotLeaveBackslashAlone/>\
         <w:ulTrailSpace/><w:doNotExpandShiftReturn/><w:adjustLineHeightInTable/><w:useFELayout/>{compat}</w:compat>\
         <m:mathPr><m:mathFont m:val=\"{math}\"/><m:brkBin m:val=\"before\"/><m:brkBinSub m:val=\"--\"/>\
         <m:smallFrac m:val=\"0\"/><m:dispDef/><m:lMargin m:val=\"0\"/><m:rMargin m:val=\"0\"/>\
         <m:defJc m:val=\"centerGroup\"/><m:wrapIndent m:val=\"1440\"/><m:intLim m:val=\"subSup\"/>\
         <m:naryLim m:val=\"undOvr\"/></m:mathPr>\
         <w:themeFontLang w:val=\"en-US\" w:eastAsia=\"zh-CN\"/>\
         <w:decimalSymbol w:val=\".\"/><w:listSeparator w:val=\",\"/></w:settings>",
        embed =
            if cfg.font.embed { r#"<w:embedTrueTypeFonts/><w:saveSubsetFonts w:val="false"/>"# } else { "" },
        tab = cfg.size.body.twips() * 2,
        update = if update_fields { "<w:updateFields w:val=\"true\"/>" } else { "" },
        notes = footnote_format(cfg),
        math = escaped(&cfg.font.math),
    )
}

/// `(names, panose, charset, family, pitch)`: enough for Word to pick a close
/// substitute when a font is not installed.
type FontInfo = (&'static [&'static str], &'static str, &'static str, &'static str, &'static str);

const FONTS: &[FontInfo] = &[
    (&["宋体", "SimSun"], "02010600030101010101", "86", "auto", "variable"),
    (&["黑体", "SimHei"], "02010609060101010101", "86", "modern", "fixed"),
    (&["楷体", "KaiTi"], "02010609060101010101", "86", "modern", "fixed"),
    (&["仿宋", "FangSong"], "02010609060101010101", "86", "modern", "fixed"),
    (&["等线", "DengXian"], "02010600030101010101", "86", "auto", "variable"),
    (&["微软雅黑", "Microsoft YaHei"], "020B0503020204020204", "86", "swiss", "variable"),
    (&["Times New Roman"], "02020603050405020304", "00", "roman", "variable"),
    (&["Arial"], "020B0604020202020204", "00", "swiss", "variable"),
    (&["Consolas"], "020B0609020204030204", "00", "modern", "fixed"),
    (&["Courier New"], "02070309020205020404", "00", "modern", "fixed"),
    (&["Cambria Math"], "02040503050406030204", "00", "roman", "variable"),
];

pub fn font_table_xml(cfg: &Config) -> String {
    font_table_with_fonts(cfg, &[])
}

pub(super) fn font_table_with_fonts(cfg: &Config, embedded: &[super::fonts::Embedded]) -> String {
    let f = &cfg.font;
    // Fallback data for fonts that are not in the list, by role.
    let roles = [
        (&f.latin, ("00", "roman", "variable")),
        (&f.body, ("86", "auto", "variable")),
        (&f.heading, ("86", "auto", "variable")),
        (&f.emphasis, ("86", "auto", "variable")),
        (&f.mono, ("00", "modern", "fixed")),
        (&f.math, ("00", "roman", "variable")),
    ];
    let r = if embedded.is_empty() {
        ""
    } else {
        r#" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#
    };
    let mut out = format!("{HEAD}<w:fonts {W}{r}>");
    let mut seen: Vec<&str> = Vec::new();
    for (name, fallback) in roles {
        if seen.contains(&name.as_str()) {
            continue;
        }
        seen.push(name);
        let _ = write!(out, "<w:font w:name=\"{}\">", escaped(name));
        let known = FONTS.iter().find(|i| i.0.iter().any(|n| n.eq_ignore_ascii_case(name)));
        let (charset, family, pitch) = match known {
            Some(&(names, panose, charset, family, pitch)) => {
                if let Some(alt) = names.iter().find(|n| !n.eq_ignore_ascii_case(name)) {
                    let _ = write!(out, "<w:altName w:val=\"{alt}\"/>");
                }
                let _ = write!(out, "<w:panose1 w:val=\"{panose}\"/>");
                (charset, family, pitch)
            }
            None => fallback,
        };
        let _ = write!(
            out,
            "<w:charset w:val=\"{charset}\"/><w:family w:val=\"{family}\"/><w:pitch w:val=\"{pitch}\"/>"
        );
        for (i, face) in embedded.iter().enumerate().filter(|(_, e)| &e.family == name) {
            let _ = write!(
                out,
                r#"<w:embed{} r:id="rId{}" w:fontKey="{}" w:subsetted="false"/>"#,
                face.style,
                i + 1,
                face.key
            );
        }
        out.push_str("</w:font>");
    }
    out.push_str("</w:fonts>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_id_is_defined_exactly_once_and_references_resolve() {
        let mut cfg = Config::default();
        cfg.heading.numbering = HeadingNumbering::Decimal;
        let xml = styles_xml(&cfg);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
        let ids: Vec<&str> = doc
            .descendants()
            .filter(|n| n.has_tag_name((w, "style")))
            .map(|n| n.attribute((w, "styleId")).unwrap())
            .collect();
        let mut wanted = vec![
            style::BODY,
            style::BODY_FLUSH,
            style::TITLE,
            style::SUBTITLE,
            style::AUTHOR,
            style::ABSTRACT,
            style::LIST,
            style::QUOTE,
            style::CODE,
            style::FIGURE,
            style::CAPTION,
            style::EQUATION,
            style::TABLE_TEXT,
            style::TABLE_HEAD,
            style::RULE,
            style::SPACER,
            style::FOOTNOTE_TEXT,
            style::HEADER,
            style::FOOTER,
            style::TOC_HEADING,
            style::THREE_LINE,
            style::STRONG,
            style::EMPHASIS,
            style::INLINE_CODE,
            style::HYPERLINK,
            style::FOOTNOTE_REFERENCE,
        ];
        wanted.extend(style::HEADINGS);
        wanted.extend(style::TOC);
        for id in wanted {
            assert_eq!(ids.iter().filter(|i| **i == id).count(), 1, "{id}");
        }
        for tag in ["basedOn", "next"] {
            for n in doc.descendants().filter(|n| n.has_tag_name((w, tag))) {
                assert!(ids.contains(&n.attribute((w, "val")).unwrap()));
            }
        }
    }

    #[test]
    fn settings_and_fonts_are_well_formed() {
        let mut cfg = Config::default();
        cfg.font.mono = "Maple Mono NF CN".into();
        cfg.font.heading = cfg.font.body.clone();
        assert!(settings_xml(&cfg, true).contains("updateFields"));
        roxmltree::Document::parse(&settings_xml(&cfg, false)).unwrap();
        let fonts = font_table_xml(&cfg);
        assert_eq!(roxmltree::Document::parse(&fonts).unwrap().root_element().children().count(), 5);
        assert!(fonts.contains("<w:altName w:val=\"SimSun\"/>"));
    }
}
