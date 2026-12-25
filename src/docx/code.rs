//! Code blocks: one paragraph per line, joined into a single box by Word.
//!
//! Separate paragraphs let long listings break across pages and stay pleasant
//! to edit; neighbouring paragraphs with equal borders share one frame.

use super::highlight::{Highlighter, Kind};
use super::styles::{CODE_INSET, code_tabs};
use super::xml::{Indent, ParaProps, style, text_element};
use crate::config::{Color, Config};
use crate::text::has_cjk;

/// `indent` in twips.
pub fn write_code_block(out: &mut String, text: &str, lang: &str, indent: i32, cfg: &Config) {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let text = text.strip_suffix('\r').unwrap_or(text);
    let count = text.bytes().filter(|&b| b == b'\n').count() + 1;

    // The properties repeat on every line, so build the two variants once.
    let tabs = code_tabs(cfg, CODE_INSET + indent).map(|pos| (pos, "left", "none"));
    let props = |keep_next| {
        let mut s = String::from("<w:p>");
        let mut p = ParaProps { keep_next, ..ParaProps::new(style::CODE) };
        if indent != 0 {
            p.indent = Some(Indent { left: indent + CODE_INSET, right: CODE_INSET, first: 0 });
            p.tabs = &tabs;
        }
        p.write(&mut s);
        s
    };
    let (loose, tied) = (props(false), props(true));
    out.reserve(text.len() + count * (loose.len() + 48));

    let looks = Looks::new(cfg);
    let mut highlighter = cfg.code.highlight.then(|| Highlighter::for_language(lang)).flatten();
    for (i, line) in text.split('\n').enumerate() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let last = i + 1 == count;
        // Longer listings flow across pages but leave at least three lines on either page.
        let keep = if count <= cfg.code.keep_lines { !last } else { i < 2 || (i + 3 >= count && !last) };
        out.push_str(if keep { &tied } else { &loose });
        match &mut highlighter {
            Some(h) => {
                // Neighbours that look the same share a run.
                let mut pending = (0, 0, "");
                h.line(line, |kind, part| {
                    let look = looks.of(kind, part);
                    if look != pending.2 {
                        write_run(out, pending.2, &line[pending.0..pending.1]);
                        (pending.0, pending.2) = (pending.1, look);
                    }
                    pending.1 += part.len();
                });
                write_run(out, pending.2, &line[pending.0..pending.1]);
            }
            None => write_run(out, "", line),
        }
        out.push_str("</w:p>");
    }
}

/// `<w:rPr>` for every kind of code; empty where nothing differs from the style.
struct Looks {
    keyword: String,
    string: String,
    number: String,
    comment: String,
    /// Slanting Chinese comments would only smear them.
    chinese_comment: String,
}

impl Looks {
    fn new(cfg: &Config) -> Self {
        let c = &cfg.color;
        let look = |extra: &str, color: &Color| {
            let color =
                if *color == c.text { String::new() } else { format!("<w:color w:val=\"{color}\"/>") };
            if extra.is_empty() && color.is_empty() {
                String::new()
            } else {
                format!("<w:rPr>{extra}{color}</w:rPr>")
            }
        };
        Self {
            keyword: look("<w:b/>", &c.code_keyword),
            string: look("", &c.code_string),
            number: look("", &c.code_number),
            comment: look("<w:i/>", &c.code_comment),
            chinese_comment: look("", &c.code_comment),
        }
    }

    fn of(&self, kind: Kind, text: &str) -> &str {
        match kind {
            Kind::Plain => "",
            Kind::Keyword => &self.keyword,
            Kind::String => &self.string,
            Kind::Number => &self.number,
            Kind::Comment if has_cjk(text) => &self.chinese_comment,
            Kind::Comment => &self.comment,
        }
    }
}

fn write_run(out: &mut String, look: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    out.push_str("<w:r>");
    out.push_str(look);
    for (i, part) in text.split('\t').enumerate() {
        if i > 0 {
            out.push_str("<w:tab/>");
        }
        if !part.is_empty() {
            text_element(out, part);
        }
    }
    out.push_str("</w:r>");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(text: &str, lang: &str) -> String {
        let mut out = String::new();
        write_code_block(&mut out, text, lang, 0, &Config::default());
        out
    }

    #[test]
    fn one_paragraph_per_line_without_the_final_newline() {
        let xml = block("a\r\n\r\n\tb  c\r\n", "");
        assert_eq!(xml.matches("<w:p>").count(), 3);
        assert!(xml.contains("<w:tab/><w:t xml:space=\"preserve\">b  c</w:t>") && !xml.contains('\r'));
        assert_eq!(block("", "").matches("<w:p>").count(), 1);
        assert_eq!(block("a\n\n", "").matches("<w:p>").count(), 2, "a trailing blank line is kept");
    }

    #[test]
    fn short_blocks_stay_together_and_long_ones_keep_their_edges() {
        let keeps = |n: usize| {
            let text = vec!["x"; n].join("\n");
            let xml = block(&text, "");
            xml.split("<w:p>").skip(1).map(|p| p.contains("keepNext")).collect::<Vec<_>>()
        };
        assert_eq!(keeps(1), [false]);
        assert_eq!(keeps(3), [true, true, false]);
        let long = keeps(40);
        // Three lines stay together at either end.
        assert_eq!(long.iter().filter(|k| **k).count(), 4);
        assert!(long[0] && long[1] && !long[2] && long[37] && long[38] && !long[39]);
    }

    #[test]
    fn nested_blocks_move_box_and_tabs() {
        let mut out = String::new();
        write_code_block(&mut out, "x", "", 400, &Config::default());
        assert!(out.contains("w:left=\"520\"") && out.contains("<w:tabs>"));
    }

    #[test]
    fn keywords_are_bold() {
        let xml = block("fn main() { \"a\"; 1 } // 注释", "rust");
        assert!(xml.contains("<w:r><w:rPr><w:b/></w:rPr><w:t>fn</w:t></w:r>"), "{xml}");
        assert!(xml.contains("<w:color w:val=\"404040\"/></w:rPr><w:t>&quot;a&quot;</w:t>"), "{xml}");
    }
}
