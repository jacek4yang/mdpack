//! The resolved document as Typst source.
//!
//! The PDF is laid out from the same parsed Markdown, the same heading
//! numbers and the same math tree as the DOCX. Every top-level block is
//! wrapped in a labelled element (`<mdp-b12>`, `<mdp-n-cover.core_paper.title>`)
//! so that the placement map can say where it landed. Text always reaches
//! Typst as string literals, so nothing in a document is read as Typst syntax,
//! and no document can run code or read files: the world serves only the
//! assets this writer registered.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write;
use std::path::Path;

use crate::assets::{Resolver, Target};
use crate::config::{Config, HeadingNumbering, Label, Lang, LineRule};
use crate::markdown::ast::{
    Alert, Align, Block, BlockKind, Cell, Image, Inline, InlineStyle, Length, List, Table,
};
use crate::markdown::{normalize, outline, parse};
use crate::math::MathContext;
use crate::picture::{self, Bytes, Picture};
use crate::template::expand::{Expanded, Node, Run};
use crate::template::{self, Template};

use super::fonts::Families;

/// A file the document refers to, served to Typst under `path`.
#[derive(Debug, Clone)]
pub struct Asset {
    pub path: String,
    pub data: Vec<u8>,
}

/// One labelled element of the source.
#[derive(Debug, Clone)]
pub struct Marked {
    pub label: String,
    /// Block index in the resolved Markdown or semantic id of a template node.
    pub id: String,
    pub kind: String,
    /// Line in the resolved Markdown (0-based), for blocks.
    pub line: Option<usize>,
    pub heading: Option<u8>,
    pub caption: bool,
    /// Display equation: its height must not be clipped.
    pub inline_math: usize,
}

#[derive(Debug, Default)]
pub struct Written {
    pub source: String,
    pub assets: Vec<Asset>,
    pub marked: Vec<Marked>,
    /// (resolved-Markdown line, message)
    pub problems: Vec<(Option<usize>, String, &'static str)>,
    /// Inline formulas, by label, for the leading check.
    pub inline_math: Vec<String>,
}

#[derive(Debug)]
pub struct Input<'a> {
    pub markdown: &'a str,
    pub base_dir: &'a Path,
    pub cfg: &'a Config,
    pub template: Option<&'a Template>,
    pub front: Vec<FrontPart<'a>>,
    pub fonts: &'a Families,
    pub title: Option<String>,
    pub authors: Vec<String>,
}

#[derive(Debug)]
pub enum FrontPart<'a> {
    Component(&'a Expanded),
    Toc,
    Body,
}

struct Writer<'a> {
    cfg: Config,
    input: &'a Input<'a>,
    out: String,
    written: Written,
    math: MathContext,
    resolver: Resolver,
    labels: BTreeSet<String>,
    notes: HashMap<String, Vec<Block<'a>>>,
    /// Footnotes already placed, by lower-cased label, with their Typst label.
    noted: HashMap<String, String>,
    heading_numbers: std::vec::IntoIter<Option<String>>,
    picture_cache: HashMap<String, Option<(String, f32, f32)>>,
    line_of: Vec<usize>,
    block_index: usize,
    /// A heading body is repeated by outlines and running heads, so its
    /// marks are placed once, just before the heading.
    in_heading: bool,
    /// Roman front matter is still open: the contents end it.
    roman_open: bool,
}

/// Typst string literal.
pub fn lit(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' | '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Names of the `mdpack:mark:` anchors directly inside a heading.
fn marks<'b>(content: &'b [Inline<'_>]) -> Vec<&'b str> {
    content
        .iter()
        .filter_map(|i| match i {
            Inline::Link { dest, .. } => dest.strip_prefix("mdpack:mark:"),
            _ => None,
        })
        .collect()
}

/// A label name Typst accepts.
pub fn label_name(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')) {
        return s.to_owned();
    }
    format!("h-{:016x}", fnv(s))
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn pt(v: f64) -> String {
    format!("{:.2}pt", v)
}

fn color(c: &crate::config::Color) -> String {
    format!("rgb(\"#{c}\")")
}

pub fn write(input: &Input<'_>) -> Written {
    let mut cfg = input.cfg.clone();
    let normalized = normalize::normalize(input.markdown, &cfg);
    let outline = outline::outline(&normalized.text, &cfg);
    cfg.zh = match cfg.lang {
        Lang::Auto => outline.cjk,
        Lang::Zh => true,
        Lang::En => false,
    };
    let headings: Vec<(u8, &str)> = outline.headings.iter().map(|h| (h.level, h.text.as_str())).collect();
    let numbers = crate::docx::numbering::heading_numbers(&cfg, &headings);
    // Labels that exist, so that a link never points at nothing.
    let mut labels = BTreeSet::new();
    for h in &outline.headings {
        labels.insert(label_name(&format!("h-{}", h.slug)));
    }
    for spec in mdpack_links(input.markdown) {
        if let Some(name) = spec.strip_prefix("mark:") {
            labels.insert(name.to_owned());
        } else if let Some(rest) = spec.strip_prefix("seq:")
            && let Some((_, name)) = rest.split_once(':')
        {
            labels.insert(name.to_owned());
        }
    }
    // Equation bookmarks come from \label + \tag.
    for eq in &outline.equations {
        let _ = eq;
    }
    let mut w = Writer {
        math: MathContext::new(&outline.equations, &cfg),
        cfg,
        input,
        out: String::with_capacity(input.markdown.len() * 2 + 4096),
        written: Written::default(),
        resolver: Resolver::new(
            input.base_dir,
            outline.front_matter.as_ref().and_then(|f| f.root_url.as_deref()),
        ),
        labels,
        notes: HashMap::new(),
        noted: HashMap::new(),
        heading_numbers: numbers.into_iter(),
        picture_cache: HashMap::new(),
        line_of: line_starts(input.markdown),
        block_index: 0,
        in_heading: false,
        roman_open: false,
    };
    let mut parsed = parse::blocks(&normalized.text, &w.cfg);
    let mut blocks = Vec::new();
    for b in parsed.by_ref() {
        blocks.push(b);
    }
    for (offset, message) in parsed.take_problems() {
        let line = w.line_at(normalized.source_offset(offset));
        w.written.problems.push((Some(line), message, "markdown.parse"));
    }
    // Equation labels in the text: \label inside display math with a \tag.
    for b in &blocks {
        if let BlockKind::Math(tex) = &b.kind
            && let Some(l) = tex_label(tex)
        {
            w.labels.insert(crate::xref::equation_bookmark(&l));
        }
    }
    for b in &blocks {
        if let BlockKind::FootnoteDefinition { label, blocks } = &b.kind {
            w.notes.insert(label.to_lowercase(), blocks.clone());
        }
    }
    w.preamble();
    let mut body_started = false;
    let parts: Vec<_> = input
        .front
        .iter()
        .map(|f| match f {
            FrontPart::Component(c) => FrontPart::Component(c),
            FrontPart::Toc => FrontPart::Toc,
            FrontPart::Body => FrontPart::Body,
        })
        .collect();
    // Front matter runs in roman numbers up to the contents, wherever they
    // stand, as the Word section break does; with no contents it is plain.
    let has_toc = parts.iter().any(|p| matches!(p, FrontPart::Toc))
        || blocks.iter().any(|b| matches!(b.kind, BlockKind::Toc));
    let roman = w.cfg.page.roman_front_matter && has_toc;
    let mut page_started = false;
    for part in &parts {
        match part {
            FrontPart::Component(c) => {
                w.component(c);
                if c.own_page && !page_started {
                    w.start_numbered_pages(roman);
                    page_started = true;
                }
            }
            FrontPart::Toc => {
                if !page_started {
                    w.start_numbered_pages(roman);
                    page_started = true;
                }
                w.toc();
            }
            FrontPart::Body => {
                if !page_started {
                    w.start_numbered_pages(roman);
                    page_started = true;
                }
                body_started = true;
                for (i, b) in blocks.iter().enumerate() {
                    let next = blocks.get(i + 1);
                    w.top_block(b, next, &normalized);
                }
            }
        }
    }
    if !body_started {
        for (i, b) in blocks.iter().enumerate() {
            w.top_block(b, blocks.get(i + 1), &normalized);
        }
    }
    w.written.source = std::mem::take(&mut w.out);
    w.written
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut v = vec![0];
    for (i, b) in text.bytes().enumerate() {
        if b == b'\n' {
            v.push(i + 1);
        }
    }
    v
}

fn tex_label(tex: &str) -> Option<String> {
    let at = tex.find("\\label{")?;
    let rest = &tex[at + 7..];
    let end = rest.find('}')?;
    tex.contains("\\tag{").then(|| rest[..end].trim().to_owned())
}

/// Every `mdpack:` link target in the text.
fn mdpack_links(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("](mdpack:") {
        let after = &rest[i + 9..];
        let end = after.find(')').unwrap_or(after.len());
        out.push(&after[..end]);
        rest = &after[end..];
    }
    out
}

impl<'a> Writer<'a> {
    fn line_at(&self, source_offset: usize) -> usize {
        match self.line_of.binary_search(&source_offset) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        }
    }

    fn fonts(&self) -> &Families {
        self.input.fonts
    }

    fn line_pitch(&self, size: f64) -> f64 {
        let p = &self.cfg.paragraph;
        if p.line_height > 0.0 {
            f64::from(p.line_height)
        } else {
            f64::from(p.line_spacing) * self.fonts().line_em * size
        }
    }

    fn preamble(&mut self) {
        let cfg = &self.cfg;
        let f = self.fonts();
        let (w, h) = cfg.paper();
        let body = f64::from(cfg.size.body.0);
        let pitch = self.line_pitch(body);
        let leading = (pitch - body).max(0.0);
        let mut o = String::new();
        let _ = writeln!(
            o,
            "// Generated by mdpack {}. Do not edit; edit the Markdown.",
            env!("CARGO_PKG_VERSION")
        );
        let title = self.input.title.clone().unwrap_or_default();
        let authors: Vec<String> = self.input.authors.iter().map(|a| lit(a)).collect();
        let _ = writeln!(
            o,
            "#set document(title: {}, author: ({}{}), date: none)",
            lit(&title),
            authors.join(", "),
            if authors.len() == 1 { "," } else { "" }
        );
        let _ = writeln!(
            o,
            "#set page(width: {}, height: {}, margin: (top: {}mm, bottom: {}mm, left: {}mm, right: {}mm), numbering: none, header: none, footer: none)",
            pt(f64::from(w) / 20.0),
            pt(f64::from(h) / 20.0),
            cfg.page.margin_top,
            cfg.page.margin_bottom,
            cfg.page.margin_left,
            cfg.page.margin_right
        );
        let lang = if cfg.zh { "lang: \"zh\", region: \"cn\"" } else { "lang: \"en\"" };
        let _ = writeln!(
            o,
            "#set super(typographic: false)\n#set sub(typographic: false)\n#set text(font: {}, size: {}, {lang}, top-edge: 0.8em, bottom-edge: -0.2em, fill: {}, cjk-latin-spacing: none)",
            f.body_list(),
            pt(body),
            color(&cfg.color.text)
        );
        let indent = f64::from(cfg.paragraph.first_line_indent);
        let _ = writeln!(
            o,
            "#set par(leading: {}, spacing: {}, first-line-indent: (amount: {indent}em, all: true), justify: {})",
            pt(leading),
            pt(leading + f64::from(cfg.paragraph.space_after)),
            cfg.paragraph.justify
        );
        let _ = writeln!(o, "#set block(spacing: {})", pt(leading + f64::from(cfg.paragraph.space_after)));
        let _ = writeln!(o, "#show math.equation: set text(font: {})", f.math_list());
        let _ = writeln!(
            o,
            "#show raw: set text(font: {}, size: {})",
            f.mono_list(),
            pt(f64::from(cfg.size.code.0))
        );
        let _ = writeln!(o, "#show emph: set text(font: {})", f.emphasis_list());
        let _ = writeln!(o, "#show strong: set text(font: {})", f.heading_list());
        if !f.no_bold.is_empty() {
            // The Chinese family has no bold face. Word thickens the outline of
            // its bold text; so does the PDF, for those characters only.
            let _ = writeln!(
                o,
                "#show regex(\"[\\p{{Han}}\\u{{3000}}-\\u{{303f}}\\u{{ff00}}-\\u{{ffef}}]+\"): it => context {{ let w = text.weight; if (type(w) == int and w >= 600) or (type(w) == str and w in (\"semibold\", \"bold\", \"extrabold\", \"black\")) {{ text(stroke: 0.028em + text.fill, it) }} else {{ it }} }}"
            );
        }
        let _ = writeln!(o, "#show link: set text(fill: {})", color(&cfg.color.link));
        let _ = writeln!(o, "#show footnote.entry: set text(size: {})", pt(f64::from(cfg.size.footnote.0)));
        let _ = writeln!(o, "#show footnote.entry: set par(first-line-indent: 0pt)");
        let sizes = [cfg.size.h1, cfg.size.h2, cfg.size.h3, cfg.size.h4, cfg.size.h5, cfg.size.h6];
        for (i, s) in sizes.iter().enumerate() {
            let level = i + 1;
            let center = level == 1 && cfg.heading.center_h1;
            let (before, after) = crate::docx::styles::HEADING_SPACE[i];
            let hsize = f64::from(s.0);
            let hlead = (f64::from(crate::docx::styles::HEADING_LINE) * f.line_em - 1.0).max(0.0) * hsize;
            // Word adds the previous paragraph's space after to this one's space before.
            let _ = writeln!(
                o,
                "#show heading.where(level: {level}): it => block(above: {}, below: {}, sticky: true, width: 100%)[#set par(first-line-indent: 0pt, justify: false, leading: {}); #set text(font: {}, size: {}, weight: \"bold\", fill: {}); #align({})[#it.body]]",
                pt(f64::from(before) + f64::from(cfg.paragraph.space_after) + hlead),
                pt(f64::from(after) + leading),
                pt(hlead),
                f.heading_list(),
                pt(f64::from(s.0)),
                color(&cfg.color.heading),
                if center { "center" } else { "left" }
            );
        }
        let _ = writeln!(o, "#show outline.entry: set par(first-line-indent: 0pt)");
        let _ = writeln!(o, "#show table: set par(first-line-indent: 0pt, justify: false)");
        let table_size = f64::from(cfg.size.table.0);
        let _ = writeln!(o, "#show table: set text(size: {})", pt(table_size));
        let _ = writeln!(
            o,
            "#show table: set par(leading: {})",
            pt((f64::from(crate::docx::styles::TABLE_LINE) * f.line_em - 1.0).max(0.0) * table_size)
        );
        o.push('\n');
        self.out.push_str(&o);
    }

    fn footer_or_header(&self, template: &str) -> String {
        if template.trim().is_empty() {
            return "none".into();
        }
        let mut out = String::from("context align(center)[");
        let mut rest = template;
        while let Some(i) = rest.find('{') {
            if i > 0 {
                out.push('#');
                out.push_str(&lit(&rest[..i]));
            }
            let after = &rest[i..];
            let end = after.find('}').map_or(after.len(), |e| e + 1);
            let key = &after[..end];
            match key {
                "{page}" => out.push_str("#counter(page).display()"),
                "{pages}" => out.push_str("#counter(page).final().first()"),
                "{title}" => {
                    out.push('#');
                    out.push_str(&lit(self.input.title.as_deref().unwrap_or("")));
                }
                "{author}" => {
                    out.push('#');
                    out.push_str(&lit(&self.input.authors.join(", ")));
                }
                "{date}" => {}
                other => {
                    out.push('#');
                    out.push_str(&lit(other));
                }
            }
            rest = &after[end..];
        }
        if !rest.is_empty() {
            out.push('#');
            out.push_str(&lit(rest));
        }
        out.push(']');
        out
    }

    fn start_numbered_pages(&mut self, roman: bool) {
        let footer = self.footer_or_header(&self.cfg.page.footer.clone());
        let header = self.footer_or_header(&self.cfg.page.header.clone());
        let numbering = if roman { "i" } else { "1" };
        self.roman_open = roman;
        let _ = writeln!(
            self.out,
            "#set page(numbering: \"{numbering}\", footer: {footer}, header: {header})\n#counter(page).update(1)"
        );
    }

    fn toc(&mut self) {
        let title = self.cfg.label(Label::Contents);
        if self.cfg.toc.new_page || self.roman_open {
            self.out.push_str("#pagebreak(weak: true)\n");
        }
        let _ = writeln!(
            self.out,
            "#outline(title: [#align(center)[#text(font: {}, size: {}, weight: \"bold\")[#{}]]], depth: {}, indent: auto) <mdp-toc>",
            self.fonts().heading_list(),
            pt(f64::from(self.cfg.size.h1.0)),
            lit(title),
            self.cfg.toc.depth.max(1)
        );
        if self.roman_open {
            self.roman_open = false;
            self.out
                .push_str("#pagebreak(weak: true)\n#set page(numbering: \"1\")\n#counter(page).update(1)\n");
        } else if self.cfg.toc.new_page || self.cfg.page.roman_front_matter {
            self.out.push_str("#pagebreak(weak: true)\n");
        }
    }

    fn component(&mut self, c: &Expanded) {
        let Some(t) = self.input.template else { return };
        let label = format!("mdp-c-{}", label_name(&c.component));
        if c.centered {
            self.out.push_str("#v(1fr)\n");
        }
        let _ = writeln!(self.out, "#block(width: 100%, breakable: true)[");
        for node in &c.nodes {
            match node {
                Node::Para { id, role, style, runs } => {
                    let s = t.resolved_style(style).map(|(s, _)| s).unwrap_or_default();
                    let size = s
                        .size
                        .map_or(f64::from(self.cfg.size.body.0), |l| l.pt(f64::from(self.cfg.size.body.0)));
                    let before = s.before.map_or(0.0, |l| l.pt(size));
                    let after = s.after.map_or(0.0, |l| l.pt(size));
                    let (leading, _) = match s.line.as_deref().map(template::LineRule::parse) {
                        Some(Ok(template::LineRule::Exact(p) | template::LineRule::AtLeast(p))) => {
                            ((p - size).max(0.0), p)
                        }
                        Some(Ok(template::LineRule::Multiple(m))) => (
                            (m * self.fonts().line_em * size - size).max(0.0),
                            m * self.fonts().line_em * size,
                        ),
                        _ => ((self.fonts().line_em - 1.0).max(0.0) * size, self.fonts().line_em * size),
                    };
                    let align = match s.align.unwrap_or_default() {
                        template::Align::Left => "left",
                        template::Align::Center => "center",
                        template::Align::Right => "right",
                        template::Align::Justify => "left",
                    };
                    let font =
                        self.fonts().style_list(s.font.as_deref().unwrap_or("body"), s.latin_font.as_deref());
                    let weight = if s.bold == Some(true) { "\"bold\"" } else { "\"regular\"" };
                    let style_ = if s.italic == Some(true) { "\"italic\"" } else { "\"normal\"" };
                    let indent = s.first_indent.map_or(0.0, |l| l.pt(size));
                    let _ = write!(
                        self.out,
                        "#block(above: {}, below: {}, width: 100%, sticky: {})[#set par(leading: {}, first-line-indent: (amount: {}, all: true), justify: {}); #set text(font: {font}, size: {}, weight: {weight}, style: {style_}); #align({align})[",
                        pt(before),
                        pt(after),
                        s.keep_with_next == Some(true),
                        pt(leading),
                        pt(indent),
                        s.align == Some(template::Align::Justify),
                        pt(size),
                    );
                    for r in runs {
                        self.run(r);
                    }
                    let _ = writeln!(self.out, "]] <mdp-n-{}>", label_name(id));
                    self.written.marked.push(Marked {
                        label: format!("mdp-n-{}", label_name(id)),
                        id: id.clone(),
                        kind: format!("template.{role}"),
                        line: None,
                        heading: None,
                        caption: false,
                        inline_math: 0,
                    });
                }
                Node::Spacer { height_pt, .. } => {
                    let _ = writeln!(self.out, "#v({})", pt(*height_pt));
                }
                Node::Slot { .. } => {}
            }
        }
        let _ = writeln!(self.out, "] <{label}>");
        if c.centered {
            self.out.push_str("#v(1fr)\n");
        }
        self.written.marked.push(Marked {
            label,
            id: c.component.clone(),
            kind: "template.component".into(),
            line: None,
            heading: None,
            caption: false,
            inline_math: 0,
        });
    }

    fn run(&mut self, r: &Run) {
        if r.text.is_empty() {
            return;
        }
        let mut s = format!("#{}", lit(&r.text));
        if r.bold {
            s = format!("#strong[{s}]");
        }
        if r.italic {
            s = format!("#emph[{s}]");
        }
        if r.sup {
            s = format!("#super[{s}]");
        } else if r.sub {
            s = format!("#sub[{s}]");
        }
        self.out.push_str(&s);
    }

    fn top_block(&mut self, b: &Block<'a>, next: Option<&Block<'a>>, normalized: &normalize::Normalized<'_>) {
        if matches!(b.kind, BlockKind::FootnoteDefinition { .. }) {
            return;
        }
        let index = self.block_index;
        self.block_index += 1;
        let line = self.line_at(normalized.source_offset(b.offset));
        let label = format!("mdp-b{index}");
        let (kind, heading) = match &b.kind {
            BlockKind::Heading { level, .. } => ("heading", Some(*level)),
            BlockKind::Paragraph(c) if is_caption(c) => ("caption", None),
            BlockKind::Paragraph(c) if standalone_image(c).is_some() => ("figure", None),
            BlockKind::Paragraph(_) => ("paragraph", None),
            BlockKind::Table(_) => ("table", None),
            BlockKind::List(_) => ("list", None),
            BlockKind::Quote { .. } => ("quote", None),
            BlockKind::Code { lang, .. }
                if crate::diagram::is_diagram(lang.split_whitespace().next().unwrap_or("")) =>
            {
                ("diagram", None)
            }
            BlockKind::Code { .. } => ("code", None),
            BlockKind::Math(_) => ("math", None),
            BlockKind::Aligned { .. } => ("aligned", None),
            BlockKind::Rule => ("rule", None),
            BlockKind::PageBreak => ("break", None),
            BlockKind::Toc => ("toc", None),
            BlockKind::FootnoteDefinition { .. } => ("footnote", None),
        };
        let before = self.written.inline_math.len();
        let caption = kind == "caption";
        // A figure keeps with the caption after it, a table caption with the table after it.
        let sticky = match (kind, next.map(|n| &n.kind)) {
            ("figure" | "diagram", Some(BlockKind::Paragraph(c))) => is_caption(c),
            ("caption", Some(BlockKind::Table(_))) => true,
            ("heading", _) => true,
            _ => false,
        };
        match &b.kind {
            BlockKind::Heading { level, content, slug } => {
                if *level == 1 && self.cfg.heading.break_before_h1 {
                    self.out.push_str("#pagebreak(weak: true)\n");
                }
                let number = self.heading_numbers.next().flatten();
                for name in marks(content) {
                    let _ = writeln!(self.out, "#metadata(none)<{}>", label_name(name));
                }
                let _ = write!(self.out, "#heading(level: {level}, numbering: none)[");
                if let Some(n) = number {
                    self.out.push('#');
                    self.out.push_str(&lit(&n));
                }
                self.in_heading = true;
                self.inlines(content, line);
                self.in_heading = false;
                let _ = writeln!(self.out, "] <{}>", label_name(&format!("h-{slug}")));
            }
            // The contents set page numbering, which a block may not hold.
            BlockKind::Toc => self.toc(),
            _ => {
                // Short tables stay on one page, as `keep_rows` makes Word keep them.
                let breakable = match &b.kind {
                    BlockKind::Table(t) => t.head.len() + t.body.len() > self.cfg.table.keep_rows,
                    _ => kind != "figure",
                };
                let _ = write!(self.out, "#block(width: 100%, sticky: {sticky}, breakable: {breakable})[");
                self.block(b, line, true);
                let _ = writeln!(self.out, "] <{label}>");
            }
        }
        let inline_math = self.written.inline_math.len() - before;
        // A heading is found by its own label, which `#slug` links use too.
        let label = match &b.kind {
            BlockKind::Heading { slug, .. } => label_name(&format!("h-{slug}")),
            _ => label,
        };
        self.written.marked.push(Marked {
            label,
            id: format!("b{index}"),
            kind: kind.to_owned(),
            line: Some(line),
            heading,
            caption,
            inline_math,
        });
    }

    fn block(&mut self, b: &Block<'a>, line: usize, top: bool) {
        match &b.kind {
            BlockKind::Heading { level, content, .. } => {
                let _ = write!(self.out, "#heading(level: {level}, numbering: none, outlined: false)[");
                self.inlines(content, line);
                self.out.push(']');
            }
            BlockKind::Paragraph(content) => {
                if let Some(img) = standalone_image(content) {
                    self.out.push_str("#align(center)[");
                    self.image(img, line, true);
                    self.out.push(']');
                } else if is_caption(content) {
                    let _ = write!(
                        self.out,
                        "#set par(first-line-indent: 0pt, justify: false); #align(center)[#text(size: {})[",
                        pt(f64::from(self.cfg.size.caption.0))
                    );
                    self.inlines(content, line);
                    self.out.push_str("]]");
                } else {
                    // An explicit paragraph: indent, leading and justification apply.
                    self.out.push_str("#par[");
                    self.inlines(content, line);
                    self.out.push(']');
                    let _ = top;
                }
            }
            BlockKind::Quote { alert, blocks } => {
                let _ = write!(
                    self.out,
                    "#block(inset: (left: 1em), stroke: (left: 1.5pt + {}))[",
                    color(&self.cfg.color.rule)
                );
                // A callout's kind, in the document's language, as in the DOCX.
                if let Some(alert) = alert {
                    let label = self.cfg.label(match alert {
                        Alert::Note => Label::Note,
                        Alert::Tip => Label::Tip,
                        Alert::Important => Label::Important,
                        Alert::Warning => Label::Warning,
                        Alert::Caution => Label::Caution,
                    });
                    let _ = write!(
                        self.out,
                        "#block(sticky: true)[#set par(first-line-indent: 0pt); #strong[#{}]]\n\n",
                        lit(label)
                    );
                }
                self.blocks(blocks, line);
                self.out.push(']');
            }
            BlockKind::List(list) => self.list(list, line),
            BlockKind::Code { lang, text } => {
                let first = lang.split_whitespace().next().unwrap_or("");
                if crate::diagram::is_diagram(first) {
                    match crate::diagram::render(first, text, &self.cfg) {
                        Ok(p) => {
                            let path = self.register(&p, None);
                            let (w, _) = self.fit(p.width, p.height, None);
                            let _ = write!(
                                self.out,
                                "#align(center)[#image({}, width: {})]",
                                lit(&path),
                                pt(f64::from(w))
                            );
                        }
                        Err(e) => {
                            self.written.problems.push((
                                Some(line),
                                format!("{first} diagram kept as source code: {e}"),
                                "diagram.raw",
                            ));
                            self.code(lang, text);
                        }
                    }
                } else {
                    self.code(lang, text);
                }
            }
            BlockKind::Math(tex) => self.display_math(tex, line),
            BlockKind::Table(t) => self.table(t, line),
            BlockKind::Aligned { align, blocks } => {
                let a = match align {
                    Align::Center => "center",
                    Align::Right => "right",
                    _ => "left",
                };
                let _ = write!(self.out, "#align({a})[");
                self.blocks(blocks, line);
                self.out.push(']');
            }
            BlockKind::FootnoteDefinition { .. } => {}
            BlockKind::Rule => {
                let _ =
                    write!(self.out, "#line(length: 100%, stroke: 0.5pt + {})", color(&self.cfg.color.rule));
            }
            BlockKind::PageBreak => self.out.push_str("#pagebreak()"),
            BlockKind::Toc => self.toc(),
        }
    }

    /// Blocks whose first paragraph continues the text before it, such as the
    /// box of a task item or the number of a footnote. A `#par` there would
    /// start a paragraph of its own and leave the marker on a line by itself.
    fn run_in_blocks(&mut self, blocks: &[Block<'a>], line: usize) {
        match blocks.split_first() {
            Some((first, rest)) if matches!(&first.kind, BlockKind::Paragraph(c) if !is_caption(c) && standalone_image(c).is_none()) =>
            {
                if let BlockKind::Paragraph(content) = &first.kind {
                    self.inlines(content, line);
                }
                for b in rest {
                    self.out.push_str("\n\n");
                    self.block(b, line, false);
                }
            }
            _ => self.blocks(blocks, line),
        }
    }

    fn blocks(&mut self, blocks: &[Block<'a>], line: usize) {
        for (i, b) in blocks.iter().enumerate() {
            if i > 0 {
                self.out.push_str("\n\n");
            }
            self.block(b, line, false);
        }
    }

    fn code(&mut self, lang: &str, text: &str) {
        let lines = text.lines().count();
        let keep = lines <= self.cfg.code.keep_lines;
        let lang = lang.split_whitespace().next().unwrap_or("");
        let _ = write!(
            self.out,
            "#block(fill: {}, inset: 6pt, width: 100%, breakable: {})[#set par(first-line-indent: 0pt, justify: false); #raw(block: true, lang: {}, {})]",
            color(&self.cfg.color.code_background),
            !keep,
            if lang.is_empty() { "none".to_owned() } else { lit(lang) },
            lit(text.trim_end_matches('\n'))
        );
    }

    fn list(&mut self, list: &List<'a>, line: usize) {
        match list.start {
            Some(start) => {
                let _ = write!(self.out, "#enum(start: {start}, tight: {}", list.tight);
            }
            None => {
                let _ = write!(self.out, "#list(tight: {}", list.tight);
            }
        }
        for item in &list.items {
            self.out.push_str(", [#set par(first-line-indent: 0pt); ");
            if let Some(done) = item.task {
                self.out.push_str(if done { "#\"\u{2611} \"" } else { "#\"\u{2610} \"" });
            }
            self.run_in_blocks(&item.blocks, line);
            self.out.push(']');
        }
        self.out.push(')');
    }

    fn display_math(&mut self, tex: &str, line: usize) {
        let m = self.math.convert_typst(tex, true, &self.cfg);
        for p in &m.problems {
            self.written.problems.push((Some(line), format!("equation: {p}"), "math.unsupported"));
        }
        if m.omml.trim().is_empty() {
            return;
        }
        if let (Some(l), Some(_)) = (&m.label, &m.tag) {
            let name = crate::xref::equation_bookmark(l);
            let _ = write!(self.out, "#metadata(none)<{name}>");
        }
        let number = m.tag.as_deref().map(|t| format!("#{}", lit(&format!("({t})")))).unwrap_or_default();
        // Centred formula, number flush right on the last line, as in Word.
        let _ = write!(
            self.out,
            "#grid(columns: (4em, 1fr, 4em), align: (left + horizon, center + horizon, right + horizon), [], math.equation(block: true, numbering: none, $ {} $), [{number}])",
            m.omml
        );
    }

    fn table(&mut self, t: &Table<'a>, line: usize) {
        let columns = t
            .head
            .first()
            .or(t.body.first())
            .map_or(0, |r| r.iter().map(|c| c.col_span.max(1) as usize).sum::<usize>());
        if columns == 0 {
            return;
        }
        let full = matches!(self.cfg.table.width, crate::config::TableWidth::Full);
        let cols = if full { "1fr" } else { "auto" };
        let aligns: Vec<&str> = (0..columns)
            .map(|i| match t.aligns.get(i) {
                Some(Align::Center) => "center",
                Some(Align::Right) => "right",
                Some(Align::Left) => "left",
                _ => match self.cfg.table.align {
                    crate::config::TableAlign::Center => "center",
                    _ => "left",
                },
            })
            .collect();
        let _ = write!(
            self.out,
            "#align(center)[#table(columns: ({}), align: ({}), stroke: none, inset: (x: {}pt, y: {}pt), table.hline(stroke: {}pt)",
            vec![cols; columns].join(", ") + ",",
            aligns.join(", ") + ",",
            f64::from(crate::docx::table::PADDING) / 20.0,
            f64::from(crate::docx::table::VERTICAL_PADDING) / 20.0
                + (f64::from(crate::docx::styles::TABLE_LINE) * self.fonts().line_em - 1.0).max(0.0)
                    * f64::from(self.cfg.size.table.0)
                    / 2.0,
            self.cfg.table.top_rule
        );
        if !t.head.is_empty() {
            self.out.push_str(", table.header(repeat: true");
            for row in &t.head {
                for c in row {
                    self.out.push_str(", ");
                    self.cell(c, line, true);
                }
            }
            let _ = write!(self.out, "), table.hline(stroke: {}pt)", self.cfg.table.header_rule);
        }
        for row in &t.body {
            for c in row {
                self.out.push_str(", ");
                self.cell(c, line, false);
            }
        }
        let _ = write!(self.out, ", table.hline(stroke: {}pt))]", self.cfg.table.bottom_rule);
    }

    fn cell(&mut self, c: &Cell<'a>, line: usize, head: bool) {
        let _ =
            write!(self.out, "table.cell(colspan: {}, rowspan: {})[", c.col_span.max(1), c.row_span.max(1));
        if head {
            self.out.push_str("#strong[");
        }
        self.blocks(&c.blocks, line);
        if head {
            self.out.push(']');
        }
        self.out.push(']');
    }

    fn inlines(&mut self, content: &[Inline<'a>], line: usize) {
        for (i, x) in content.iter().enumerate() {
            match x {
                Inline::SoftBreak => {
                    let prev = content[..i].iter().rev().find_map(last_char);
                    let next = content[i + 1..].iter().find_map(first_char);
                    let cjk = |c: Option<char>| c.is_some_and(crate::text::is_cjk);
                    let space = match self.cfg.paragraph.soft_break {
                        crate::config::SoftBreak::Line => {
                            self.out.push_str("#linebreak()");
                            continue;
                        }
                        crate::config::SoftBreak::Space => true,
                        crate::config::SoftBreak::Auto => !(cjk(prev) || cjk(next)),
                    };
                    if space {
                        self.out.push_str("#\" \"");
                    }
                }
                other => self.inline(other, line),
            }
        }
    }

    fn inline(&mut self, x: &Inline<'a>, line: usize) {
        match x {
            Inline::Text(t) => {
                self.out.push('#');
                self.out.push_str(&lit(t));
            }
            Inline::Code(c) => {
                let _ = write!(self.out, "#raw({})", lit(c));
            }
            Inline::Math { tex, display } => {
                if *display {
                    self.display_math(tex, line);
                    return;
                }
                let m = self.math.convert_typst(tex, false, &self.cfg);
                for p in &m.problems {
                    self.written.problems.push((Some(line), format!("equation: {p}"), "math.unsupported"));
                }
                if !m.omml.trim().is_empty() {
                    let n = self.written.inline_math.len();
                    let label = format!("mdp-m{n}");
                    let _ =
                        write!(self.out, "#box[#math.equation(block: false, ${}$)]<{label}>", m.omml.trim());
                    self.written.inline_math.push(label);
                }
            }
            Inline::Styled { style, content } => {
                let f = match style {
                    InlineStyle::Strong => "strong",
                    InlineStyle::Emphasis => "emph",
                    InlineStyle::Strikethrough => "strike",
                    InlineStyle::Underline => "underline",
                    InlineStyle::Superscript => "super",
                    InlineStyle::Subscript => "sub",
                    InlineStyle::Mark => "highlight",
                };
                let _ = write!(self.out, "#{f}[");
                self.inlines(content, line);
                self.out.push(']');
            }
            Inline::Link { dest, content, .. } => self.link(dest, content, line),
            Inline::Image(img) => self.image(img, line, false),
            Inline::FootnoteReference(label) => {
                let blocks = self.notes.get(&label.to_lowercase()).cloned();
                match blocks {
                    Some(b) => {
                        let key = label.to_lowercase();
                        if let Some(name) = self.noted.get(&key) {
                            // The same note again: its number, not a second copy.
                            let _ = write!(self.out, "#footnote(<{name}>)");
                        } else {
                            self.out.push_str("#footnote[");
                            self.run_in_blocks(&b, line);
                            self.out.push(']');
                            // A heading is drawn twice (in the contents too), so
                            // a note there stays unlabelled.
                            if !self.in_heading {
                                let name = format!("mdp-fn{}", self.noted.len() + 1);
                                let _ = write!(self.out, "<{name}>");
                                self.noted.insert(key, name);
                            }
                        }
                    }
                    None => {
                        self.out.push('#');
                        self.out.push_str(&lit(&format!("[^{label}]")));
                    }
                }
            }
            Inline::SoftBreak => self.out.push_str("#\" \""),
            Inline::LineBreak => self.out.push_str("#linebreak()"),
        }
    }

    fn link(&mut self, dest: &str, content: &[Inline<'a>], line: usize) {
        if let Some(spec) = dest.strip_prefix("mdpack:") {
            let (kind, rest) = spec.split_once(':').unwrap_or((spec, ""));
            match kind {
                "mark" => {
                    if !self.in_heading {
                        let _ = write!(self.out, "#metadata(none)<{}>", label_name(rest));
                    }
                    self.inlines(content, line);
                }
                "seq" => {
                    let name = rest.split_once(':').map_or(rest, |(_, n)| n);
                    let _ = write!(self.out, "#metadata(none)<{}>", label_name(name));
                    self.inlines(content, line);
                }
                "ref" | "link" if self.labels.contains(rest) => {
                    let _ = write!(self.out, "#link(<{}>)[", label_name(rest));
                    self.inlines(content, line);
                    self.out.push(']');
                }
                _ => self.inlines(content, line),
            }
            return;
        }
        if let Some(frag) = dest.strip_prefix('#') {
            let name = label_name(&format!("h-{}", frag.to_lowercase()));
            if self.labels.contains(&name) {
                let _ = write!(self.out, "#link(<{name}>)[");
                self.inlines(content, line);
                self.out.push(']');
            } else {
                self.inlines(content, line);
            }
            return;
        }
        let external = dest.contains("://") || dest.starts_with("mailto:");
        if external
            && (dest.starts_with("http://") || dest.starts_with("https://") || dest.starts_with("mailto:"))
        {
            let _ = write!(self.out, "#link({})[", lit(dest));
            self.inlines(content, line);
            self.out.push(']');
        } else {
            self.inlines(content, line);
        }
    }

    /// Registers a picture's bytes; returns the virtual path.
    fn register(&mut self, p: &Picture, key: Option<&str>) -> String {
        let (data, ext) = match &p.svg {
            Some(svg) => (bytes_of(svg), "svg"),
            None => (bytes_of(&p.data), p.extension),
        };
        let n = self.written.assets.len();
        let path = format!("/assets/{n}.{ext}");
        self.written.assets.push(Asset { path: path.clone(), data: data.unwrap_or_default() });
        if let Some(k) = key {
            self.picture_cache.insert(k.to_owned(), Some((path.clone(), p.width, p.height)));
        }
        path
    }

    fn fit(&self, w: f32, h: f32, image: Option<&Image<'_>>) -> (f32, f32) {
        let fig = &self.cfg.figure;
        let avail = self.cfg.text_width() as f32 / 20.0;
        let text_h = self.cfg.text_height() as f32 / 20.0;
        let (nw, nh) = (w.max(1.0), h.max(1.0));
        let points = |l: Length, whole: f32| match l {
            Length::Pixels(px) => px * 0.75,
            Length::Relative(f) => f * whole,
        };
        let (rw, rh) = match image {
            Some(i) => (
                i.width.map(|l| points(l, avail)).filter(|v| *v > 0.0),
                i.height.map(|l| points(l, text_h)).filter(|v| *v > 0.0),
            ),
            None => (None, None),
        };
        let zoom = image.and_then(|i| i.zoom).filter(|z| *z > 0.0).unwrap_or(1.0);
        let (mut w, mut h) = match (rw, rh) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w * nh / nw),
            (None, Some(h)) => (h * nw / nh, h),
            (None, None) => (nw * zoom, nh * zoom),
        };
        let max_w = avail * fig.max_width;
        let max_h = text_h * fig.max_height;
        if w > max_w {
            h *= max_w / w;
            w = max_w;
        }
        if h > max_h && rh.is_none() {
            w *= max_h / h;
            h = max_h;
        }
        (w, h)
    }

    fn image(&mut self, img: &Image<'_>, line: usize, block: bool) {
        let dest = img.dest.trim();
        let cached = self.picture_cache.get(dest).cloned();
        let found = match cached {
            Some(c) => c,
            None => {
                let pic = if dest.starts_with("data:") {
                    picture::from_data_uri(dest, self.cfg.figure.dpi).ok()
                } else {
                    let decoded = crate::assets::percent_decode(dest).unwrap_or_else(|| dest.to_owned());
                    match self.resolver.resolve(dest, &decoded) {
                        Target::File { path, .. } => picture::from_file(&path, self.cfg.figure.dpi).ok(),
                        _ => None,
                    }
                };
                match pic {
                    Some(p) => {
                        let path = self.register(&p, Some(dest));
                        Some((path, p.width, p.height))
                    }
                    None => {
                        self.picture_cache.insert(dest.to_owned(), None);
                        None
                    }
                }
            }
        };
        match found {
            Some((path, w, h)) => {
                let (w, _) = self.fit(w, h, Some(img));
                let alt = if img.alt.trim().is_empty() {
                    String::new()
                } else {
                    format!(", alt: {}", lit(img.alt.trim()))
                };
                let _ = write!(self.out, "#box(image({}, width: {}{alt}))", lit(&path), pt(f64::from(w)));
                let _ = block;
            }
            None => {
                let brief: String = dest.chars().take(120).collect();
                self.written.problems.push((Some(line), format!("image left out: {brief}"), "asset.missing"));
                let _ = write!(
                    self.out,
                    "#box(stroke: 0.5pt, inset: 4pt)[#{}]",
                    lit(&format!("{}: {}", self.cfg.label(Label::MissingImage), brief))
                );
            }
        }
    }
}

fn bytes_of(b: &Bytes) -> Option<Vec<u8>> {
    match b {
        Bytes::Memory(v) => Some(v.clone()),
        Bytes::File(p) => std::fs::read(p).ok(),
    }
}

fn first_char(x: &Inline<'_>) -> Option<char> {
    match x {
        Inline::Text(t) => t.chars().next(),
        Inline::Styled { content, .. } | Inline::Link { content, .. } => content.iter().find_map(first_char),
        Inline::Code(c) => c.chars().next(),
        _ => None,
    }
}

fn last_char(x: &Inline<'_>) -> Option<char> {
    match x {
        Inline::Text(t) => t.chars().next_back(),
        Inline::Styled { content, .. } | Inline::Link { content, .. } => {
            content.iter().rev().find_map(last_char)
        }
        Inline::Code(c) => c.chars().next_back(),
        _ => None,
    }
}

/// A paragraph that is only one image.
pub fn standalone_image<'s, 'a>(content: &'s [Inline<'a>]) -> Option<&'s Image<'a>> {
    let mut found = None;
    for x in content {
        match x {
            Inline::Image(i) if found.is_none() => found = Some(i),
            Inline::Text(t) if t.trim().is_empty() => {}
            Inline::SoftBreak | Inline::LineBreak => {}
            _ => return None,
        }
    }
    found
}

/// A caption written by the resolver: it starts with a `mdpack:seq:` link.
pub fn is_caption(content: &[Inline<'_>]) -> bool {
    matches!(content.first(), Some(Inline::Link { dest, .. }) if dest.starts_with("mdpack:seq:"))
}

#[allow(dead_code)]
fn unused(_: HeadingNumbering, _: LineRule) {}
