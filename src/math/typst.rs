//! The parsed formula as Typst math, for the PDF.
//!
//! Both outputs come from the same tree, so a formula that Word shows is the
//! formula the PDF shows. Atoms are separated by spaces, which Typst ignores
//! in layout but which keep it from reading `ab` as one identifier or `->` as
//! an arrow. Every ASCII punctuation mark is escaped so that nothing in the
//! source reaches Typst as syntax.

use std::fmt::Write;

use super::parser::{ColumnAlign, Letter, Node};

pub fn write(n: &Node) -> String {
    let mut out = String::new();
    node(n, &mut out);
    out
}

fn node(n: &Node, out: &mut String) {
    match n {
        Node::Symbol { text, letter, .. } => symbol(text, *letter, out),
        Node::Text { text, bold, italic } => {
            let s = string(text);
            match (bold, italic) {
                (true, true) => {
                    let _ = write!(out, "bold(italic({s}))");
                }
                (true, false) => {
                    let _ = write!(out, "bold({s})");
                }
                (false, true) => {
                    let _ = write!(out, "italic({s})");
                }
                (false, false) => out.push_str(&s),
            }
        }
        Node::Space(s) => out.push_str(space(s)),
        Node::Row(v) => row(v, out),
        Node::Fraction { num, den, bar } => {
            if *bar {
                out.push_str("frac(");
                arg(num, out);
                out.push_str(", ");
                arg(den, out);
                out.push(')');
            } else {
                out.push_str("mat(delim: #none, ");
                arg(num, out);
                out.push_str("; ");
                arg(den, out);
                out.push(')');
            }
        }
        Node::Root { degree, body } => match degree {
            Some(d) => {
                out.push_str("root(");
                arg(d, out);
                out.push_str(", ");
                arg(body, out);
                out.push(')');
            }
            None => {
                out.push_str("sqrt(");
                arg(body, out);
                out.push(')');
            }
        },
        Node::Script { base, sub, sup, limits } => {
            out.push_str("attach(");
            match limits {
                Some(true) => {
                    out.push_str("limits(");
                    arg(base, out);
                    out.push(')');
                }
                Some(false) => {
                    out.push_str("scripts(");
                    arg(base, out);
                    out.push(')');
                }
                None => arg(base, out),
            }
            attachments(sub.as_deref(), sup.as_deref(), "b", "t", out);
            out.push(')');
        }
        Node::PreScript { sub, sup, body } => {
            out.push_str("attach(");
            arg(body, out);
            attachments(sub.as_deref(), sup.as_deref(), "bl", "tl", out);
            out.push(')');
        }
        Node::BigOperator { symbol, limits } => big(symbol, *limits, out),
        Node::Nary { symbol, limits, sub, sup, body } => {
            out.push_str("attach(");
            big(symbol, *limits, out);
            attachments(sub.as_deref(), sup.as_deref(), "b", "t", out);
            out.push_str(") ");
            node(body, out);
        }
        Node::Function { name, limits } => function(name, *limits, out),
        Node::Apply { name, argument } => {
            node(name, out);
            out.push(' ');
            node(argument, out);
        }
        Node::Accent { mark, body } => {
            let f = match mark {
                '\u{302}' => "hat",
                '\u{305}' => "macron",
                '\u{303}' => "tilde",
                '\u{20D7}' => "arrow",
                '\u{20D6}' => "arrow.l",
                '\u{20E1}' => "arrow.l.r",
                '\u{307}' => "dot",
                '\u{308}' => "dot.double",
                '\u{20DB}' => "dot.triple",
                '\u{20DC}' => "dot.quad",
                '\u{30C}' => "caron",
                '\u{306}' => "breve",
                '\u{301}' => "acute",
                '\u{300}' => "grave",
                '\u{30A}' => "circle",
                _ => "",
            };
            if f.is_empty() {
                let _ = write!(out, "accent(");
                arg(body, out);
                let _ = write!(out, ", \"{}\")", mark);
            } else {
                let _ = write!(out, "{f}(");
                arg(body, out);
                out.push(')');
            }
        }
        Node::Bar { top, body } => {
            out.push_str(if *top { "overline(" } else { "underline(" });
            arg(body, out);
            out.push(')');
        }
        Node::Brace { symbol, top, body } => {
            let f = match (symbol, top) {
                ('⏞', _) => "overbrace",
                ('⏟', _) => "underbrace",
                ('⎴', _) => "overbracket",
                ('⎵', _) => "underbracket",
                ('⏜', _) => "overparen",
                ('⏝', _) => "underparen",
                (_, true) => "overbrace",
                (_, false) => "underbrace",
            };
            let _ = write!(out, "{f}(");
            arg(body, out);
            out.push(')');
        }
        Node::Arrow { symbol, above, below } => {
            out.push_str("attach(stretch(");
            escaped_chars(symbol, out);
            out.push_str("), t: ");
            group(above, out);
            if let Some(b) = below {
                out.push_str(", b: ");
                group(b, out);
            }
            out.push(')');
        }
        Node::Limit { upper, base, limit } => {
            out.push_str("attach(limits(");
            arg(base, out);
            out.push_str(if *upper { "), t: " } else { "), b: " });
            group(limit, out);
            out.push(')');
        }
        Node::BigDelimiter { symbol, .. } => escaped_chars(symbol, out),
        Node::Fence { open, close, separator, parts } => {
            out.push_str("lr(");
            if open.is_empty() || open == "." {
                // Typst needs a delimiter to scale against; an empty one is invisible.
                out.push_str("#none ");
            }
            escaped_chars(open, out);
            out.push(' ');
            for (i, p) in parts.iter().enumerate() {
                if i > 0 {
                    out.push_str(" mid(");
                    escaped_chars(separator, out);
                    out.push_str(") ");
                }
                node(p, out);
            }
            out.push(' ');
            escaped_chars(close, out);
            out.push(')');
        }
        Node::Matrix { rows, columns } => {
            out.push_str("mat(delim: #none");
            let align = match columns.first() {
                Some(ColumnAlign::Left) if columns.iter().all(|c| *c == ColumnAlign::Left) => Some("left"),
                Some(ColumnAlign::Right) if columns.iter().all(|c| *c == ColumnAlign::Right) => Some("right"),
                _ => None,
            };
            if let Some(a) = align {
                let _ = write!(out, ", align: #{a}");
            }
            out.push_str(", ");
            for (r, cells) in rows.iter().enumerate() {
                if r > 0 {
                    out.push_str("; ");
                }
                for (c, cell) in cells.iter().enumerate() {
                    if c > 0 {
                        out.push_str(", ");
                    }
                    arg(cell, out);
                }
                if cells.is_empty() {
                    out.push_str("#none");
                }
            }
            out.push(')');
        }
        Node::Lines(rows) => {
            for (r, cells) in rows.iter().enumerate() {
                if r > 0 {
                    out.push_str(" \\\n");
                }
                for (c, cell) in cells.iter().enumerate() {
                    if c > 0 {
                        out.push_str(" & ");
                    }
                    node(cell, out);
                }
            }
        }
        Node::Boxed(body) => {
            out.push_str("#box(stroke: 0.5pt, inset: 3pt, $");
            node(body, out);
            out.push_str("$)");
        }
        Node::Strike { rising, falling, horizontal, body } => {
            out.push_str("cancel(");
            arg(body, out);
            match (rising, falling, horizontal) {
                (true, true, _) => out.push_str(", cross: #true"),
                (false, true, _) => out.push_str(", inverted: #true"),
                (false, false, true) => out.push_str(", angle: #90deg"),
                _ => {}
            }
            out.push(')');
        }
        Node::Phantom { body, .. } => {
            out.push_str("#hide($");
            node(body, out);
            out.push_str("$)");
        }
    }
}

fn row(v: &[Node], out: &mut String) {
    for (i, n) in v.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        node(n, out);
    }
    if v.is_empty() {
        out.push_str("#none");
    }
}

/// A function argument: commas and semicolons inside are escaped already.
fn arg(n: &Node, out: &mut String) {
    node(n, out);
}

/// A script given as a named argument of `attach`. Parentheses there are
/// drawn (only `x_(...)` drops them), and the argument needs none: commas
/// and semicolons inside are escaped already.
fn group(n: &Node, out: &mut String) {
    node(n, out);
}

fn attachments(sub: Option<&Node>, sup: Option<&Node>, b: &str, t: &str, out: &mut String) {
    if let Some(s) = sub {
        let _ = write!(out, ", {b}: ");
        group(s, out);
    }
    if let Some(s) = sup {
        let _ = write!(out, ", {t}: ");
        group(s, out);
    }
}

fn big(symbol: &str, limits: bool, out: &mut String) {
    out.push_str(if limits { "limits(" } else { "scripts(" });
    escaped_chars(symbol, out);
    out.push(')');
}

fn function(name: &Node, limits: bool, out: &mut String) {
    let text = plain(name);
    if text.is_empty() {
        node(name, out);
    } else {
        let _ = write!(out, "op({}, limits: #{limits})", string(&text));
    }
}

fn plain(n: &Node) -> String {
    match n {
        Node::Symbol { text, .. } => text.clone(),
        Node::Text { text, .. } => text.clone(),
        Node::Row(v) => v.iter().map(plain).collect(),
        _ => String::new(),
    }
}

fn symbol(text: &str, letter: Letter, out: &mut String) {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() > 1 && chars.iter().all(|c| c.is_alphabetic()) {
        // A word such as `mod`: upright text.
        let s = string(text);
        match letter {
            Letter::Bold | Letter::BoldItalic => {
                let _ = write!(out, "bold({s})");
            }
            _ => out.push_str(&s),
        }
        return;
    }
    for (i, c) in chars.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        let mut atom = String::new();
        escaped_char(*c, &mut atom);
        let letterlike = c.is_alphabetic();
        match (letter, letterlike) {
            (Letter::Upright, true) => {
                let _ = write!(out, "upright({atom})");
            }
            (Letter::Bold, true) => {
                let _ = write!(out, "bold(upright({atom}))");
            }
            (Letter::Bold, false) | (Letter::BoldItalic, _) => {
                let _ = write!(out, "bold({atom})");
            }
            _ => out.push_str(&atom),
        }
    }
}

fn escaped_chars(s: &str, out: &mut String) {
    for (i, c) in s.chars().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        escaped_char(c, out);
    }
}

fn escaped_char(c: char, out: &mut String) {
    if c.is_ascii_punctuation() {
        out.push('\\');
        out.push(c);
    } else if c.is_whitespace() || c.is_control() {
        out.push_str("space");
    } else {
        out.push(c);
    }
}

/// A Typst string literal.
fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn space(s: &str) -> &'static str {
    match s {
        "\u{200A}" | "\u{2006}" => "thin",
        "\u{2009}" => "thin",
        "\u{205F}" | "\u{2005}" => "med",
        "\u{2004}" => "thick",
        "\u{2003}" => "quad",
        "\u{2003}\u{2003}" => "wide",
        _ if s.chars().count() >= 2 => "quad",
        _ => "thin",
    }
}
