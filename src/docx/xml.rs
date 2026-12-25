//! Building blocks for WordprocessingML: escaping and properties in schema order.

use std::fmt::Write;

/// Style ids defined in styles.xml.
pub mod style {
    pub const BODY: &str = "BodyText";
    /// Body text without first-line indent.
    pub const BODY_FLUSH: &str = "BodyTextFlush";
    pub const TITLE: &str = "Title";
    pub const SUBTITLE: &str = "Subtitle";
    pub const AUTHOR: &str = "Author";
    pub const ABSTRACT: &str = "Abstract";
    /// `Heading1` to `Heading6`.
    pub const HEADINGS: [&str; 6] = ["Heading1", "Heading2", "Heading3", "Heading4", "Heading5", "Heading6"];
    pub const LIST: &str = "ListParagraph";
    pub const QUOTE: &str = "Quote";
    pub const CODE: &str = "SourceCode";
    pub const FIGURE: &str = "Figure";
    pub const CAPTION: &str = "Caption";
    pub const EQUATION: &str = "Equation";
    pub const TABLE_TEXT: &str = "TableText";
    pub const TABLE_HEAD: &str = "TableHead";
    /// For tables with many columns.
    pub const TABLE_TEXT_SMALL: &str = "TableTextSmall";
    pub const TABLE_HEAD_SMALL: &str = "TableHeadSmall";
    pub const RULE: &str = "HorizontalRule";
    /// An almost invisible paragraph that keeps tables and boxes apart.
    pub const SPACER: &str = "Spacer";
    pub const FOOTNOTE_TEXT: &str = "FootnoteText";
    pub const HEADER: &str = "Header";
    pub const FOOTER: &str = "Footer";
    pub const TOC_HEADING: &str = "TOCHeading";
    /// `TOC1` to `TOC6`.
    pub const TOC: [&str; 6] = ["TOC1", "TOC2", "TOC3", "TOC4", "TOC5", "TOC6"];
    /// Table style.
    pub const THREE_LINE: &str = "ThreeLineTable";
    // Character styles.
    pub const STRONG: &str = "Strong";
    pub const EMPHASIS: &str = "Emphasis";
    pub const INLINE_CODE: &str = "InlineCode";
    pub const HYPERLINK: &str = "Hyperlink";
    pub const FOOTNOTE_REFERENCE: &str = "FootnoteReference";
}

/// Character formatting requested by the document.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunFormat {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub underline: bool,
    pub superscript: bool,
    pub subscript: bool,
    pub mono: bool,
    pub mark: bool,
    pub link: bool,
    /// Size of the surrounding text in half points if it is not body text.
    pub size: u8,
}

/// The typographic context a run stands in; decides how Latin letters pair with
/// the Chinese font of the paragraph style.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Face {
    #[default]
    Body,
    /// Heiti paragraphs (titles, headings, table heads): Latin is set bold to match.
    Heading,
    /// Kaiti paragraphs.
    Quote,
}

/// Append `s` as XML character data or attribute value.
pub fn escape(out: &mut String, s: &str) {
    let mut start = 0;
    for (i, b) in s.bytes().enumerate() {
        let replacement = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            // Not allowed in XML 1.0: show the Unicode control picture instead.
            0..=8 | 11 | 12 | 14..=31 => {
                out.push_str(&s[start..i]);
                out.push(char::from_u32(0x2400 + u32::from(b)).unwrap_or('\u{FFFD}'));
                start = i + 1;
                continue;
            }
            0xEF if s[i..].starts_with(['\u{FFFE}', '\u{FFFF}']) => "\u{FFFD}",
            _ => continue,
        };
        out.push_str(&s[start..i]);
        out.push_str(replacement);
        start = i + if b == 0xEF { 3 } else { 1 };
    }
    out.push_str(&s[start..]);
}

pub fn escaped(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    escape(&mut out, s);
    out
}

/// `<w:t>` with whitespace preserved where necessary.
pub fn text_element(out: &mut String, s: &str) {
    let edge = |c: Option<char>| c.is_some_and(char::is_whitespace);
    if edge(s.chars().next()) || edge(s.chars().next_back()) || s.contains("  ") {
        out.push_str("<w:t xml:space=\"preserve\">");
    } else {
        out.push_str("<w:t>");
    }
    escape(out, s);
    out.push_str("</w:t>");
}

/// Twips.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Indent {
    pub left: i32,
    pub right: i32,
    /// Positive: first-line indent; negative: hanging.
    pub first: i32,
}

/// Direct paragraph formatting. Only what is set is written.
#[derive(Debug, Clone, Default)]
pub struct ParaProps<'a> {
    pub style: &'a str,
    pub keep_next: bool,
    pub keep_lines: bool,
    pub page_break_before: bool,
    /// Switch off a page break that the style asks for.
    pub no_page_break: bool,
    /// `(numId, level)`
    pub number: Option<(u32, u8)>,
    /// `(position, "left"|"center"|"right", "none"|"dot")`
    pub tabs: &'a [(i32, &'a str, &'a str)],
    pub space_before: Option<i32>,
    pub space_after: Option<i32>,
    pub indent: Option<Indent>,
    /// `left`, `center`, `right` or `both`.
    pub align: Option<&'a str>,
}

impl ParaProps<'_> {
    pub fn new(style: &str) -> ParaProps<'_> {
        ParaProps { style, ..ParaProps::default() }
    }

    /// Writes `<w:pPr>` with its children in the order the schema demands.
    pub fn write(&self, out: &mut String) {
        out.push_str("<w:pPr>");
        if !self.style.is_empty() {
            let _ = write!(out, "<w:pStyle w:val=\"{}\"/>", self.style);
        }
        for (on, element) in [
            (self.keep_next, "<w:keepNext/>"),
            (self.keep_lines, "<w:keepLines/>"),
            (self.page_break_before, "<w:pageBreakBefore/>"),
            (self.no_page_break && !self.page_break_before, "<w:pageBreakBefore w:val=\"0\"/>"),
        ] {
            if on {
                out.push_str(element);
            }
        }
        if let Some((id, level)) = self.number {
            let _ = write!(out, "<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{id}\"/></w:numPr>");
        }
        if !self.tabs.is_empty() {
            out.push_str("<w:tabs>");
            for (pos, kind, leader) in self.tabs {
                let _ = write!(out, "<w:tab w:val=\"{kind}\" w:leader=\"{leader}\" w:pos=\"{pos}\"/>");
            }
            out.push_str("</w:tabs>");
        }
        if self.space_before.is_some() || self.space_after.is_some() {
            out.push_str("<w:spacing");
            if let Some(v) = self.space_before {
                let _ = write!(out, " w:before=\"{v}\"");
            }
            if let Some(v) = self.space_after {
                let _ = write!(out, " w:after=\"{v}\"");
            }
            out.push_str("/>");
        }
        if let Some(i) = self.indent {
            // The *Chars attributes of the style would win over the twips given here.
            let _ = write!(
                out,
                "<w:ind w:leftChars=\"0\" w:left=\"{}\" w:rightChars=\"0\" w:right=\"{}\"",
                i.left, i.right
            );
            let _ = if i.first < 0 {
                write!(out, " w:hangingChars=\"0\" w:hanging=\"{}\"/>", -i.first)
            } else {
                write!(out, " w:firstLineChars=\"0\" w:firstLine=\"{}\"/>", i.first)
            };
        }
        if let Some(a) = self.align {
            let _ = write!(out, "<w:jc w:val=\"{a}\"/>");
        }
        out.push_str("</w:pPr>");
    }
}

/// A complex field with a cached result; `props` is a complete `<w:rPr>` or empty.
pub fn field(out: &mut String, instruction: &str, result: &str, props: &str) {
    let _ = write!(
        out,
        "<w:r>{props}<w:fldChar w:fldCharType=\"begin\"/></w:r><w:r>{props}<w:instrText xml:space=\"preserve\"> "
    );
    escape(out, instruction);
    let _ = write!(
        out,
        " </w:instrText></w:r><w:r>{props}<w:fldChar w:fldCharType=\"separate\"/></w:r><w:r>{props}"
    );
    text_element(out, result);
    let _ = write!(out, "</w:r><w:r>{props}<w:fldChar w:fldCharType=\"end\"/></w:r>");
}

/// An empty paragraph that separates tables, code boxes and similar blocks.
pub fn spacer(out: &mut String) {
    let _ = write!(out, "<w:p><w:pPr><w:pStyle w:val=\"{}\"/></w:pPr></w:p>", style::SPACER);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping() {
        assert_eq!(
            escaped("a<b>&\"c\" 中\u{1b}[0m\u{FFFE}x"),
            "a&lt;b&gt;&amp;&quot;c&quot; 中␛[0m\u{FFFD}x"
        );
    }

    #[test]
    fn whitespace_is_preserved_only_where_needed() {
        let t = |s| {
            let mut o = String::new();
            text_element(&mut o, s);
            o
        };
        assert_eq!(t("a b"), "<w:t>a b</w:t>");
        assert!(t(" a").contains("preserve") && t("a  b").contains("preserve"));
    }

    #[test]
    fn hanging_indent() {
        let mut out = String::new();
        let p =
            ParaProps { indent: Some(Indent { left: 400, right: 0, first: -200 }), ..ParaProps::new("X") };
        p.write(&mut out);
        assert!(out.contains("w:left=\"400\"") && out.contains("w:hanging=\"200\""), "{out}");
    }
}
