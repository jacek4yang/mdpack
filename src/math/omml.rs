//! Writes the parsed formula as Office Math, children in schema order.

use std::fmt::Write;

use super::parser::{ColumnAlign, Letter, Node, is_empty};
use super::symbols::Class;
use crate::config::Config;
use crate::docx::xml::escape;

/// Fills arguments that would otherwise be empty; Word shows those as dotted boxes.
const FILLER: &str = "\u{200B}";
/// Between the column pairs of `align`.
const PAIR_GAP: &str = "\u{2003}\u{2003}";

/// Operators whose `m:nary` LibreOffice understands; it drops the sign of all others.
const NARY: [&str; 9] = ["∑", "∏", "∐", "∫", "∬", "∭", "∮", "∯", "∰"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    Math(Letter),
    Text {
        bold: bool,
        italic: bool,
    },
    /// An operator without operands, as in `x^+`: no spacing around it.
    Bare,
    /// A large operator set as an enlarged character.
    Large,
    /// Upright Latin letters; from two letters on they are a word, not symbols.
    Word,
}

#[derive(Debug)]
pub struct Writer<'c> {
    out: String,
    cfg: &'c Config,
    display: bool,
    /// Avoid everything LibreOffice misreads, even where Word has something better.
    portable: bool,
    /// Something was written that LibreOffice misreads.
    word_only: bool,
    /// Text of the run being collected; neighbours of the same kind share a run.
    pending: String,
    run: Run,
    /// Whether `pending` holds letters, i.e. whether its style matters.
    committed: bool,
}

/// The formula for Word and, if LibreOffice would misread that, a portable variant.
pub fn write(node: &Node, display: bool, cfg: &Config) -> (String, Option<String>) {
    let run = |portable| {
        let mut w = Writer {
            out: String::with_capacity(512),
            cfg,
            display,
            portable,
            word_only: false,
            pending: String::new(),
            run: Run::Math(Letter::Default),
            committed: false,
        };
        w.content(node, true);
        (w.out, w.word_only)
    };
    let (word, word_only) = run(false);
    (word, word_only.then(|| run(true).0))
}

impl Writer<'_> {
    fn node(&mut self, n: &Node) {
        match n {
            Node::Symbol { text, letter: Letter::Upright, .. }
                if text.starts_with(|c: char| c.is_ascii_alphanumeric()) =>
            {
                self.push(text, Run::Word, false);
            }
            Node::Symbol { text, letter, .. } => {
                // Operators and digits look the same in every style except bold.
                let neutral = *letter == Letter::Default
                    && !text.chars().any(|c| c.is_alphabetic() || matches!(c, '∂' | '∇'));
                self.push(text, Run::Math(*letter), neutral);
            }
            Node::Text { text, bold, italic } => {
                self.push(text, Run::Text { bold: *bold, italic: *italic }, false)
            }
            Node::Space(s) => self.push(s, Run::Math(Letter::Default), true),
            Node::Row(nodes) => nodes.iter().for_each(|n| self.node(n)),
            structure => {
                self.flush();
                self.structure(structure);
            }
        }
    }

    fn structure(&mut self, n: &Node) {
        match n {
            Node::Fraction { num, den, bar } => {
                self.out.push_str(if *bar {
                    "<m:f>"
                } else {
                    "<m:f><m:fPr><m:type m:val=\"noBar\"/></m:fPr>"
                });
                self.argument("num", num);
                self.argument("den", den);
                self.out.push_str("</m:f>");
            }
            Node::Root { degree, body } => {
                self.out.push_str("<m:rad>");
                match degree.as_deref().filter(|d| !is_empty(d)) {
                    Some(d) => self.argument("deg", d),
                    None => self.out.push_str("<m:radPr><m:degHide m:val=\"1\"/></m:radPr><m:deg/>"),
                }
                self.argument("e", body);
                self.out.push_str("</m:rad>");
            }
            Node::Script { base, sub, sup, .. } => {
                let tag = match (sub, sup) {
                    (Some(_), Some(_)) => "sSubSup",
                    (Some(_), None) => "sSub",
                    _ => "sSup",
                };
                let _ = write!(self.out, "<m:{tag}>");
                self.argument("e", base);
                if let Some(sub) = sub {
                    self.argument("sub", sub);
                }
                if let Some(sup) = sup {
                    self.argument("sup", sup);
                }
                let _ = write!(self.out, "</m:{tag}>");
            }
            Node::PreScript { sub, sup, body } => {
                self.out.push_str("<m:sPre>");
                self.optional("sub", sub.as_deref());
                self.optional("sup", sup.as_deref());
                self.argument("e", body);
                self.out.push_str("</m:sPre>");
            }
            Node::Nary { symbol, limits, sub, sup, body } if self.portable && !NARY.contains(symbol) => {
                let beside = !(*limits && self.display);
                self.large_operator(symbol, beside, sub.as_deref(), sup.as_deref());
                self.node(body);
            }
            Node::Nary { symbol, limits, sub, sup, body } => {
                self.word_only |= !NARY.contains(symbol);
                // Limits stand beside the sign in running text, as TeX does it.
                let place = if *limits && self.display { "undOvr" } else { "subSup" };
                let _ = write!(
                    self.out,
                    "<m:nary><m:naryPr><m:chr m:val=\"{symbol}\"/><m:limLoc m:val=\"{place}\"/>{}{}</m:naryPr>",
                    if sub.is_none() { "<m:subHide m:val=\"1\"/>" } else { "" },
                    if sup.is_none() { "<m:supHide m:val=\"1\"/>" } else { "" },
                );
                for (tag, limit) in [("sub", sub), ("sup", sup)] {
                    match limit {
                        Some(l) => self.argument(tag, l),
                        None => {
                            let _ = write!(self.out, "<m:{tag}/>");
                        }
                    }
                }
                self.argument("e", body);
                self.out.push_str("</m:nary>");
            }
            Node::BigOperator { symbol, .. } => self.push(symbol, Run::Math(Letter::Default), true),
            Node::Function { name, .. } => self.node(name),
            Node::Apply { name, argument } => {
                self.out.push_str("<m:func>");
                self.argument("fName", name);
                self.argument("e", argument);
                self.out.push_str("</m:func>");
            }
            Node::Accent { mark, body } => {
                let _ = write!(self.out, "<m:acc><m:accPr><m:chr m:val=\"{mark}\"/></m:accPr>");
                self.argument("e", body);
                self.out.push_str("</m:acc>");
            }
            Node::Bar { top, body } => {
                let _ = write!(self.out, "<m:bar><m:barPr><m:pos m:val=\"{}\"/></m:barPr>", side(*top));
                self.argument("e", body);
                self.out.push_str("</m:bar>");
            }
            Node::Brace { symbol, top, body } => {
                let _ = write!(
                    self.out,
                    "<m:groupChr><m:groupChrPr><m:chr m:val=\"{symbol}\"/><m:pos m:val=\"{}\"/><m:vertJc m:val=\"{}\"/></m:groupChrPr>",
                    side(*top),
                    side(!*top)
                );
                self.argument("e", body);
                self.out.push_str("</m:groupChr>");
            }
            Node::Arrow { symbol, above, below } => self.arrow(symbol, above, below.as_deref()),
            Node::Limit { upper, base, limit } => {
                let tag = if *upper { "limUpp" } else { "limLow" };
                let _ = write!(self.out, "<m:{tag}>");
                self.argument("e", base);
                self.argument("lim", limit);
                let _ = write!(self.out, "</m:{tag}>");
            }
            Node::BigDelimiter { symbol, .. } => {
                // Unpaired, as in `f\big|_{x=0}`.
                let symbol = match symbol.as_str() {
                    "|" => "∣",
                    "‖" => "∥",
                    s => s,
                };
                self.push(symbol, Run::Bare, false);
            }
            Node::Fence { open, close, separator, parts } => {
                self.out.push_str("<m:d><m:dPr><m:begChr m:val=\"");
                escape(&mut self.out, open);
                if parts.len() > 1 {
                    self.out.push_str("\"/><m:sepChr m:val=\"");
                    escape(&mut self.out, separator);
                }
                self.out.push_str("\"/><m:endChr m:val=\"");
                escape(&mut self.out, close);
                self.out.push_str("\"/></m:dPr>");
                for p in parts {
                    self.argument("e", p);
                }
                self.out.push_str("</m:d>");
            }
            Node::Matrix { rows, columns } => self.matrix(rows, columns, false),
            Node::Lines(rows) => self.lines(rows),
            Node::Boxed(body) => {
                self.out.push_str("<m:borderBox>");
                self.argument("e", body);
                self.out.push_str("</m:borderBox>");
            }
            Node::Strike { rising, falling, horizontal, body } => {
                self.out.push_str(
                    "<m:borderBox><m:borderBoxPr><m:hideTop m:val=\"1\"/><m:hideBot m:val=\"1\"/>\
                     <m:hideLeft m:val=\"1\"/><m:hideRight m:val=\"1\"/>",
                );
                for (on, line) in [(horizontal, "strikeH"), (rising, "strikeBLTR"), (falling, "strikeTLBR")] {
                    if *on {
                        let _ = write!(self.out, "<m:{line} m:val=\"1\"/>");
                    }
                }
                self.out.push_str("</m:borderBoxPr>");
                self.argument("e", body);
                self.out.push_str("</m:borderBox>");
            }
            Node::Phantom { width, height, body } => {
                self.out.push_str("<m:phant><m:phantPr><m:show m:val=\"0\"/>");
                if !width {
                    self.out.push_str("<m:zeroWid m:val=\"1\"/>");
                }
                if !height {
                    self.out.push_str("<m:zeroAsc m:val=\"1\"/><m:zeroDesc m:val=\"1\"/>");
                }
                self.out.push_str("</m:phantPr>");
                self.argument("e", body);
                self.out.push_str("</m:phant>");
            }
            Node::Symbol { .. } | Node::Text { .. } | Node::Space(_) | Node::Row(_) => self.node(n),
        }
    }

    fn large_operator(&mut self, symbol: &str, beside: bool, sub: Option<&Node>, sup: Option<&Node>) {
        let elements = match (beside, sub, sup) {
            (_, None, None) => vec![],
            (true, Some(_), Some(_)) => vec![("sSubSup", vec![("sub", sub), ("sup", sup)])],
            (true, Some(_), None) => vec![("sSub", vec![("sub", sub)])],
            (true, None, _) => vec![("sSup", vec![("sup", sup)])],
            (false, _, None) => vec![("limLow", vec![("lim", sub)])],
            (false, None, _) => vec![("limUpp", vec![("lim", sup)])],
            (false, _, _) => vec![("limUpp", vec![("lim", sup)]), ("limLow", vec![("lim", sub)])],
        };
        for (tag, _) in &elements {
            let _ = write!(self.out, "<m:{tag}><m:e>");
        }
        self.push(symbol, Run::Large, false);
        self.flush();
        for (tag, limits) in elements.iter().rev() {
            self.out.push_str("</m:e>");
            for (name, limit) in limits {
                self.optional(name, *limit);
            }
            let _ = write!(self.out, "</m:{tag}>");
        }
    }

    /// An arrow with optional labels. In Word it stretches to the longer label;
    /// the portable form puts the labels around a long arrow character.
    fn arrow(&mut self, symbol: &str, above: &Node, below: Option<&Node>) {
        let above = Some(above).filter(|a| !is_empty(a));
        let below = below.filter(|b| !is_empty(b));
        if self.display && !self.portable && (above.is_some() || below.is_some()) {
            self.word_only = true;
            let both = below.filter(|_| above.is_some());
            if both.is_some() {
                self.out.push_str("<m:limLow><m:e>");
            }
            let place = if above.is_some() { "<m:vertJc m:val=\"bot\"/>" } else { "<m:pos m:val=\"top\"/>" };
            let _ = write!(
                self.out,
                "<m:box><m:boxPr><m:opEmu m:val=\"1\"/></m:boxPr><m:e><m:groupChr><m:groupChrPr>\
                 <m:chr m:val=\"{symbol}\"/>{place}</m:groupChrPr><m:e>"
            );
            self.push("\u{2002}", Run::Math(Letter::Default), true);
            above.or(below).into_iter().for_each(|label| self.node(label));
            self.push("\u{2002}", Run::Math(Letter::Default), true);
            self.flush();
            self.out.push_str("</m:e></m:groupChr></m:e></m:box>");
            if let Some(below) = both {
                self.out.push_str("</m:e>");
                self.argument("lim", below);
                self.out.push_str("</m:limLow>");
            }
            return;
        }
        let long = match symbol {
            "→" => "⟶",
            "←" => "⟵",
            "↔" => "⟷",
            "⇒" => "⟹",
            "⇐" => "⟸",
            "⇔" => "⟺",
            "↦" => "⟼",
            "=" => "══",
            other => other,
        };
        let limits = [(above, "limUpp"), (below, "limLow")];
        for (_, tag) in limits.iter().filter(|(label, _)| label.is_some()) {
            let _ = write!(self.out, "<m:{tag}><m:e>");
        }
        self.push(long, Run::Math(Letter::Default), true);
        if above.is_none() && below.is_none() {
            return;
        }
        self.flush();
        for (label, tag) in limits.iter().rev() {
            if let Some(label) = label {
                self.out.push_str("</m:e>");
                self.argument("lim", label);
                let _ = write!(self.out, "</m:{tag}>");
            }
        }
    }

    fn matrix(&mut self, rows: &[Vec<Node>], columns: &[ColumnAlign], tight: bool) {
        let count = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        self.out.push_str("<m:m><m:mPr><m:plcHide m:val=\"1\"/>");
        if tight {
            self.out.push_str("<m:cGpRule m:val=\"3\"/><m:cGp m:val=\"0\"/>");
        }
        self.out.push_str("<m:mcs>");
        let align = |i: usize| match columns.get(i) {
            Some(ColumnAlign::Left) => "left",
            Some(ColumnAlign::Right) => "right",
            _ => "center",
        };
        let mut i = 0;
        while i < count {
            let same = (i..count).take_while(|&k| align(k) == align(i)).count();
            let _ = write!(
                self.out,
                "<m:mc><m:mcPr><m:count m:val=\"{same}\"/><m:mcJc m:val=\"{}\"/></m:mcPr></m:mc>",
                align(i)
            );
            i += same;
        }
        self.out.push_str("</m:mcs></m:mPr>");
        let empty = Node::Row(Vec::new());
        for row in rows {
            self.out.push_str("<m:mr>");
            for i in 0..count {
                let cell = row.get(i).unwrap_or(&empty);
                self.out.push_str("<m:e>");
                if tight && i > 0 && i % 2 == 0 && !is_empty(cell) {
                    self.push(PAIR_GAP, Run::Math(Letter::Default), true);
                }
                self.content(cell, true);
                self.out.push_str("</m:e>");
            }
            self.out.push_str("</m:mr>");
        }
        self.out.push_str("</m:m>");
    }

    /// An equation array. Inside it Word reads `&` as alignment points: odd ones
    /// align, even ones separate column pairs, exactly as in `align`. LibreOffice
    /// prints the character, so the portable form is a matrix of right- and
    /// left-aligned columns.
    fn lines(&mut self, rows: &[Vec<Node>]) {
        let count = rows.iter().map(Vec::len).max().unwrap_or(1);
        if count > 1 && (self.portable || !self.display) {
            let columns: Vec<_> =
                (0..count).map(|i| if i % 2 == 0 { ColumnAlign::Right } else { ColumnAlign::Left }).collect();
            return self.matrix(rows, &columns, true);
        }
        self.word_only |= count > 1;
        let empty = Node::Row(Vec::new());
        self.out.push_str("<m:eqArr>");
        for row in rows {
            if row.len() <= 1 {
                self.argument("e", row.first().unwrap_or(&empty));
                continue;
            }
            self.out.push_str("<m:e>");
            for (i, cell) in row.iter().enumerate() {
                if i > 0 && i % 2 == 0 {
                    self.push(PAIR_GAP, Run::Math(Letter::Default), true);
                }
                if i > 0 {
                    self.push("&", Run::Math(Letter::Default), true);
                }
                self.node(cell);
            }
            self.flush();
            self.out.push_str("</m:e>");
        }
        self.out.push_str("</m:eqArr>");
    }

    /// `<m:tag>…</m:tag>`, never empty.
    fn argument(&mut self, tag: &str, n: &Node) {
        self.flush();
        let _ = write!(self.out, "<m:{tag}>");
        self.content(n, tag == "e");
        let _ = write!(self.out, "</m:{tag}>");
    }

    /// The content of an argument. An operator at its edge has no operand on that
    /// side. `spaced`: give it an invisible one, so that `= b` in an aligned cell
    /// is spaced like in `a = b`; otherwise set it as a plain character.
    fn content(&mut self, n: &Node, spaced: bool) {
        let start = self.out.len();
        let mut nodes = Vec::new();
        flatten(n, &mut nodes);
        // A half-open interval such as `[a,b)`: LibreOffice cannot read its
        // brackets as characters and drops the formula from them on, but it
        // keeps them as a delimiter pair.
        let pairs = mismatched_brackets(&nodes);
        if !pairs.is_empty() {
            if !self.portable {
                self.word_only = true;
            } else {
                let mut row = Vec::with_capacity(nodes.len());
                let mut i = 0;
                while i < nodes.len() {
                    if let Some(&(_, end)) = pairs.iter().find(|(s, _)| *s == i) {
                        let text = |n: &Node| match n {
                            Node::Symbol { text, .. } => text.clone(),
                            _ => String::new(),
                        };
                        row.push(Node::Fence {
                            open: text(nodes[i]),
                            close: text(nodes[end]),
                            separator: "|".into(),
                            parts: vec![Node::Row(nodes[i + 1..end].iter().map(|n| (*n).clone()).collect())],
                        });
                        i = end + 1;
                    } else {
                        row.push(nodes[i].clone());
                        i += 1;
                    }
                }
                self.content(&Node::Row(row), spaced);
                return;
            }
        }
        let lonely = |n: &&Node| matches!(n, Node::Symbol { class: Class::Op | Class::Rel, .. });
        let sign = |n: &Node| matches!(n, Node::Symbol { text, .. } if matches!(text.as_str(), "+" | "−" | "±" | "∓"));
        let solid = nodes.iter().filter(|n| !matches!(n, Node::Space(_))).count();
        let first = nodes.first().is_some_and(lonely) && (solid == 1 || !sign(nodes[0]));
        let last = nodes.last().is_some_and(lonely);
        let count = nodes.len();
        for (i, n) in nodes.into_iter().enumerate() {
            let at_edge = (i == 0 && first) || (i + 1 == count && last);
            if !at_edge {
                self.node(n);
            } else if spaced && solid > 1 {
                if i == 0 {
                    self.push(FILLER, Run::Math(Letter::Default), true);
                }
                self.node(n);
                if i > 0 {
                    self.push(FILLER, Run::Math(Letter::Default), true);
                }
            } else if let Node::Symbol { text, .. } = n {
                self.push(text, Run::Bare, false);
            }
        }
        self.flush();
        if self.out.len() == start {
            self.filler();
        }
    }

    fn optional(&mut self, tag: &str, n: Option<&Node>) {
        self.argument(tag, n.unwrap_or(&Node::Row(Vec::new())));
    }

    fn filler(&mut self) {
        self.push(FILLER, Run::Math(Letter::Default), true);
        self.flush();
    }

    fn push(&mut self, text: &str, run: Run, neutral: bool) {
        // Upright or italic does not matter for operators, so they join any math run.
        let joins = self.run == run
            || (matches!(self.run, Run::Math(Letter::Default | Letter::Upright))
                && neutral
                && run == Run::Math(Letter::Default));
        if !joins {
            if self.committed || !matches!(run, Run::Math(Letter::Default | Letter::Upright)) {
                self.flush();
            }
            self.run = run;
        }
        self.committed |= !neutral;
        self.pending.push_str(text);
    }

    fn flush(&mut self) {
        if self.pending.is_empty() {
            self.committed = false;
            return;
        }
        let font = &self.cfg.font;
        self.out.push_str("<m:r>");
        let run = match self.run {
            Run::Word if self.pending.chars().filter(|c| c.is_alphabetic()).count() > 1 => Run::Bare,
            Run::Word => Run::Math(Letter::Upright),
            run => run,
        };
        match run {
            Run::Word => {}
            Run::Math(letter) => {
                let (sty, bold) = match letter {
                    Letter::Default => ("", ""),
                    Letter::Upright => ("<m:rPr><m:sty m:val=\"p\"/></m:rPr>", ""),
                    Letter::Bold => ("<m:rPr><m:sty m:val=\"b\"/></m:rPr>", "<w:b/>"),
                    Letter::BoldItalic => ("<m:rPr><m:sty m:val=\"bi\"/></m:rPr>", "<w:b/>"),
                };
                self.out.push_str(sty);
                self.out.push_str("<w:rPr><w:rFonts w:ascii=\"");
                escape(&mut self.out, &font.math);
                self.out.push_str("\" w:hAnsi=\"");
                escape(&mut self.out, &font.math);
                let _ = write!(self.out, "\"/>{bold}</w:rPr>");
            }
            Run::Large => {
                self.out.push_str("<m:rPr><m:sty m:val=\"p\"/></m:rPr><w:rPr><w:rFonts w:ascii=\"");
                escape(&mut self.out, &font.math);
                self.out.push_str("\" w:hAnsi=\"");
                escape(&mut self.out, &font.math);
                let size = self.cfg.size.body.half_points() * 3 / 2;
                let _ = write!(self.out, "\"/><w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/></w:rPr>");
            }
            Run::Bare => {
                self.out.push_str("<m:rPr><m:nor/></m:rPr><w:rPr><w:rFonts w:ascii=\"");
                escape(&mut self.out, &font.math);
                self.out.push_str("\" w:hAnsi=\"");
                escape(&mut self.out, &font.math);
                self.out.push_str("\"/></w:rPr>");
            }
            Run::Text { bold, italic } => {
                self.out.push_str("<m:rPr><m:nor/></m:rPr><w:rPr><w:rFonts w:hint=\"eastAsia\" w:ascii=\"");
                escape(&mut self.out, &font.latin);
                self.out.push_str("\" w:eastAsia=\"");
                escape(&mut self.out, if bold { &font.heading } else { &font.body });
                self.out.push_str("\" w:hAnsi=\"");
                escape(&mut self.out, &font.latin);
                self.out.push_str("\"/>");
                if bold {
                    self.out.push_str("<w:b/>");
                }
                if italic {
                    self.out.push_str("<w:i/>");
                }
                self.out.push_str("</w:rPr>");
            }
        }
        self.out.push_str("<m:t xml:space=\"preserve\">");
        escape(&mut self.out, &self.pending);
        self.out.push_str("</m:t></m:r>");
        self.pending.clear();
        self.run = Run::Math(Letter::Default);
        self.committed = false;
    }
}

/// The atoms of nested rows in order.
/// Outermost pairs of an opening and a closing bracket of different kinds,
/// such as `[` … `)`, among the nodes of one row.
fn mismatched_brackets(nodes: &[&Node]) -> Vec<(usize, usize)> {
    let mut stack: Vec<(usize, char)> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let Node::Symbol { text, .. } = n else { continue };
        match text.as_str() {
            "(" => stack.push((i, '(')),
            "[" => stack.push((i, '[')),
            ")" | "]" => {
                let Some((open, kind)) = stack.pop() else { continue };
                let closes = if text == ")" { '(' } else { '[' };
                if kind != closes {
                    pairs.retain(|&(s, _)| s < open);
                    pairs.push((open, i));
                }
            }
            _ => {}
        }
    }
    pairs
}

fn flatten<'n>(n: &'n Node, out: &mut Vec<&'n Node>) {
    match n {
        Node::Row(nodes) => nodes.iter().for_each(|n| flatten(n, out)),
        n => out.push(n),
    }
}

fn side(top: bool) -> &'static str {
    if top { "top" } else { "bot" }
}
