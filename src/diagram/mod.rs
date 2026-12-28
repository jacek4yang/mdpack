//! Diagrams from fenced code blocks, drawn without a browser.
//!
//! Mermaid is laid out by the `merman` crate. Typora's two older languages,
//! flowchart.js and js-sequence-diagrams, are translated to Mermaid first.

pub mod agent;
mod flow;
#[cfg(feature = "diagrams")]
pub mod geometry;
#[cfg(feature = "diagrams")]
mod mermaid;
mod sequence;

use crate::config::Config;
use crate::picture::Picture;

/// Longer sources are kept as code: no page could show the drawing.
const MAX_SOURCE: usize = 64 * 1024;

/// Fence languages that are drawn: `mermaid`, `flow`/`flowchart` and `sequence`.
pub fn is_diagram(lang: &str) -> bool {
    ["mermaid", "flow", "flowchart", "sequence"].iter().any(|l| lang.eq_ignore_ascii_case(l))
}

/// Draws a diagram. The error is one line, meant for a warning.
pub fn render(lang: &str, source: &str, cfg: &Config) -> Result<Picture, String> {
    render_markup(lang, source, cfg).map(|(picture, _)| picture)
}

/// Draws a diagram and keeps the SVG markup that the layout produced.
pub fn render_markup(lang: &str, source: &str, cfg: &Config) -> Result<(Picture, String), String> {
    if source.trim().is_empty() {
        return Err("the diagram is empty".into());
    }
    if source.len() > MAX_SOURCE {
        return Err(format!("the diagram source is longer than {} KiB", MAX_SOURCE / 1024));
    }
    if lang.eq_ignore_ascii_case("mermaid") {
        draw(source, cfg).map_err(|(message, line)| at_line(&message, line))
    } else {
        // Lines of the translation mean nothing to the author.
        let translate =
            if lang.eq_ignore_ascii_case("sequence") { sequence::to_mermaid } else { flow::to_mermaid };
        draw(&translate(source)?, cfg).map_err(|(message, _)| message)
    }
}

fn at_line(message: &str, line: Option<usize>) -> String {
    line.map_or_else(|| message.to_owned(), |n| format!("line {n}: {message}"))
}

#[cfg(feature = "diagrams")]
use mermaid::draw_markup as draw;

#[cfg(not(feature = "diagrams"))]
fn draw(_: &str, _: &Config) -> Result<(Picture, String), (String, Option<usize>)> {
    Err(("this build of mdpack cannot draw diagrams (cargo feature `diagrams`)".into(), None))
}

/// Text for a quoted Mermaid label: entities instead of characters with a meaning.
fn label(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    for (i, line) in text.split("\\n").enumerate() {
        if i > 0 {
            out.push_str("<br/>");
        }
        for c in line.trim().chars() {
            match c {
                '"' => out.push_str("#quot;"),
                '#' => out.push_str("#35;"),
                ';' => out.push_str("#59;"),
                '<' => out.push_str("#lt;"),
                '>' => out.push_str("#gt;"),
                c => out.push(c),
            }
        }
    }
    out
}
