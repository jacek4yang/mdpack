//! Turns blocks into WordprocessingML.
//!
//! Blocks arrive one at a time. Two kinds are held back until the next block is
//! known: figures and paragraphs that may be table captions, because both change
//! their form depending on what follows.

use std::collections::HashMap;
use std::fmt::Write;

use super::inline::{Found, Line, contains_cjk, plain_text};
use super::numbering::{Numbering, heading_numbers, list_indent};
use super::package::{Media, Relations};
use super::styles::small_table;
use super::table::{CellPlace, CellRenderer, write_table};
use super::xml::{Face, Indent, ParaProps, RunFormat, escaped, field, spacer, style, text_element};
use super::{DocInfo, code, equation};
use crate::Result;
use crate::assets::Resolver;
use crate::config::{Config, FootnoteMarks, HeadingNumbering, Label};
use crate::diag::Diagnostics;
use crate::diagram;
use crate::markdown::ast::{Alert, Align, Block, BlockKind, Cell, Inline, List, Row};
use crate::markdown::{normalize::Normalized, outline::Outline};
use crate::math::{MathContext, MathOutput};

/// Everything the body reads but does not change.
#[derive(Debug, Clone, Copy)]
pub struct Env<'a> {
    pub links: &'a super::LinkBase,
    pub cfg: &'a Config,
    pub outline: &'a Outline,
    pub source: &'a Normalized<'a>,
    pub resolver: &'a Resolver,
    pub info: &'a DocInfo,
}

#[derive(Debug, Default)]
pub struct BodyParts {
    pub footnotes: String,
    pub document_relations: Relations,
    pub footnote_relations: Relations,
    pub media: Media,
    pub numbering: Numbering,
    /// A table of contents was written, so Word must update fields.
    pub has_toc: bool,
    /// The front matter is a section of its own with roman page numbers.
    pub front_section: bool,
    /// Lower-case footnote labels in the order of their Word ids (id = index + 1).
    pub note_labels: Vec<String>,
}

#[derive(Debug)]
pub struct Body<'a> {
    pub(super) env: Env<'a>,
    diag: &'a mut Diagnostics,
    pub(super) parts: BodyParts,
    pub(super) part: Part,
    pub(super) pictures: HashMap<String, Found>,
    math: MathContext,
    /// Heading slug to position in the outline, for bookmark names.
    headings: HashMap<&'a str, usize>,
    /// Automatic number of each outline heading, `None` where it stays unnumbered.
    numbers: Vec<Option<String>>,
    /// Levels to subtract because the leading H1 became the document title.
    promoted: bool,
    title_due: bool,
    toc_due: bool,
    /// Offset of the current block, for warnings.
    offset: usize,
    last_id: u32,
    figures: u32,
    notes: HashMap<String, Note>,
    note_order: Vec<String>,
    /// Definitions nothing refers to; written at the end of the document.
    unused_notes: String,
    held: Option<Held>,
    last: Last,
    marker: Option<Marker>,
    note_mark: bool,
    page_break: bool,
    /// A section break has just started a new page.
    new_section: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Document,
    Footnotes,
}

#[derive(Debug, Default)]
struct Note {
    id: Option<u32>,
    xml: Option<String>,
}

/// Where a block stands.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Context {
    /// Left offset of the content in twips.
    indent: i32,
    quotes: u8,
    lists: u8,
    bullets: u8,
    loose: bool,
    align: Align,
    pub(super) cell: Option<CellPlace>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Last {
    #[default]
    Nothing,
    Text,
    Heading,
    Table,
    Code,
    Figure,
    Equation,
    /// An equation with a number, which Word would join with a following table.
    EquationTable,
    Quote,
}

impl Last {
    fn is_table(self) -> bool {
        matches!(self, Self::Table | Self::EquationTable)
    }
}

/// What the first paragraph of a list item starts with.
#[derive(Debug, Clone, Copy)]
struct Marker {
    number: Option<(u32, u8)>,
    task: Option<bool>,
}

#[derive(Debug)]
enum Held {
    Figure {
        line: Line,
        caption: Option<String>,
        ctx: Context,
    },
    /// A paragraph such as `表 1 …`; `below` if it follows a table.
    TableCaption {
        line: Line,
        ctx: Context,
        below: bool,
    },
}

/// The block after a held one, as far as it matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Table,
    /// `图 1 …`, written by hand under its figure.
    FigureCaption,
    Other,
}

/// How far each quotation level is indented, in body characters.
const QUOTE_INDENT: i32 = 2;
/// Space between a table and the text after it.
const AFTER_TABLE: i32 = 120;
/// Longer pieces of unbreakable text tear holes into justified lines.
const LONG_TOKEN: usize = 24;

impl<'a> Body<'a> {
    pub fn new(env: Env<'a>, diag: &'a mut Diagnostics) -> Self {
        let outline = env.outline;
        let front = outline.front_matter.as_ref().and_then(|f| f.title.as_deref());
        let same_title = |t: &str| outline.headings.first().is_some_and(|h| h.text.trim() == t.trim());
        let promoted = env.cfg.heading.title_from_h1 && outline.leading_title && front.is_none_or(same_title);
        let skip = usize::from(promoted);
        let levels: Vec<(u8, &str)> = outline
            .headings
            .iter()
            .skip(skip)
            .map(|h| ((h.level - u8::from(promoted)).clamp(1, 6), h.text.trim()))
            .collect();
        let mut numbers = vec![None; skip];
        numbers.extend(heading_numbers(env.cfg, &levels));
        Self {
            numbers,
            env,
            diag,
            parts: BodyParts::default(),
            part: Part::Document,
            pictures: HashMap::new(),
            math: MathContext::new(&env.outline.equations, env.cfg),
            headings: outline.headings.iter().enumerate().map(|(i, h)| (h.slug.as_str(), i)).collect(),
            promoted,
            title_due: promoted,
            toc_due: env.cfg.toc.enabled && !outline.has_toc,
            offset: 0,
            last_id: 0,
            figures: 0,
            notes: HashMap::new(),
            note_order: Vec::new(),
            unused_notes: String::new(),
            held: None,
            last: Last::default(),
            marker: None,
            note_mark: false,
            page_break: false,
            new_section: false,
        }
    }

    /// Title block from front matter, and the table of contents if configured.
    pub fn begin(&mut self, out: &mut String) -> Result<()> {
        if self.promoted {
            return Ok(()); // the leading heading brings its own title block
        }
        let title = self.env.outline.front_matter.as_ref().and_then(|f| f.title.as_deref());
        if let Some(title) = title {
            self.plain_paragraph(style::TITLE, Face::Heading, title, out);
        }
        self.title_details(out);
        self.configured_toc(out);
        Ok(())
    }

    // Flush a delayed figure/caption before starting the following source group.
    // The ordinary writer calls the same release logic inside write_block.
    pub(crate) fn release_before(&mut self, block: &Block<'_>, out: &mut String) {
        let next = match &block.kind {
            BlockKind::Table(_) => Next::Table,
            BlockKind::Paragraph(content) => self.next_after_figure(content),
            _ => Next::Other,
        };
        self.release(next, out);
    }

    pub(crate) fn release_end(&mut self, out: &mut String) {
        self.release(Next::Other, out);
    }

    pub fn block(&mut self, block: &Block<'_>, out: &mut String) -> Result<()> {
        self.write_block(block, Context::default(), out)
    }

    /// Unreferenced footnotes and a closing paragraph if needed.
    pub fn finish(mut self, out: &mut String) -> Result<BodyParts> {
        self.release(Next::Other, out);
        // Notes that only other notes refer to still need an anchor in the text.
        let mut orphans: Vec<String> =
            self.notes.iter().filter(|(_, n)| n.id.is_none()).map(|(k, _)| k.clone()).collect();
        orphans.sort();
        for label in orphans {
            let mut line = Line::new(Face::Body, false);
            self.text(&mut line, &format!("[{label}]"), RunFormat::default());
            self.inlines(
                &mut line,
                &[Inline::FootnoteReference(label.into())],
                RunFormat::default(),
                Context::default(),
            );
            self.put(ParaProps::new(style::BODY_FLUSH), line, Context::default(), out);
        }
        if !self.unused_notes.is_empty() {
            if self.last.is_table() {
                spacer(out);
            }
            out.push_str(&self.unused_notes);
            self.last = Last::Text;
        }
        if self.last.is_table() {
            spacer(out);
        }
        for label in &self.note_order {
            let note = &self.notes[label];
            let id = note.id.unwrap_or_default();
            let _ = write!(self.parts.footnotes, "<w:footnote w:id=\"{id}\">");
            self.parts.footnotes.push_str(note.xml.as_deref().unwrap_or("<w:p/>"));
            self.parts.footnotes.push_str("</w:footnote>");
        }
        self.parts.note_labels = self.note_order.clone();
        Ok(self.parts)
    }

    /// Warn about a place in the normalized text.
    pub fn warn_at(&mut self, offset: usize, message: impl Into<String>) {
        self.diag.warn(Some(self.env.source.line(offset)), message);
    }

    pub(super) fn warn(&mut self, message: impl Into<String>) {
        self.diag.warn(Some(self.env.source.line(self.offset)), message);
    }

    /// Ids are shared by drawings, bookmarks and content controls.
    pub(super) fn next_id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    /// Usable width in twips.
    pub(super) fn available(&self, ctx: Context) -> i32 {
        let whole = ctx.cell.map_or_else(|| self.env.cfg.text_width(), |c| c.width);
        (whole - ctx.indent).max(400)
    }

    pub(super) fn convert_math(&mut self, tex: &str, display: bool) -> MathOutput {
        let math = self.math.convert(tex, display, self.env.cfg);
        for problem in &math.problems {
            self.warn(format!("equation: {problem}"));
        }
        math
    }

    /// Id of a footnote, assigned on first use, and whether this was the first use.
    pub(super) fn note_id(&mut self, key: &str) -> (u32, bool) {
        let note = self.notes.entry(key.to_owned()).or_default();
        if let Some(id) = note.id {
            return (id, false);
        }
        self.note_order.push(key.to_owned());
        let id = self.note_order.len() as u32;
        note.id = Some(id);
        (id, true)
    }

    // ----- blocks ---------------------------------------------------------

    fn blocks(&mut self, blocks: &[Block<'_>], ctx: Context, out: &mut String) -> Result<()> {
        for block in blocks {
            self.write_block(block, ctx, out)?;
        }
        self.release(Next::Other, out);
        Ok(())
    }

    fn write_block(&mut self, block: &Block<'_>, ctx: Context, out: &mut String) -> Result<()> {
        let next = match &block.kind {
            BlockKind::Table(_) => Next::Table,
            BlockKind::Paragraph(content) => self.next_after_figure(content),
            _ => Next::Other,
        };
        self.release(next, out);
        self.offset = block.offset;
        self.new_section &= matches!(block.kind, BlockKind::Heading { .. });
        match &block.kind {
            BlockKind::Paragraph(content) => self.paragraph(content, ctx, out),
            BlockKind::Heading { level, content, slug } => self.heading(*level, content, slug, ctx, out),
            BlockKind::Quote { alert, blocks } => {
                // Two quotes in a row must not share one bar.
                self.separate(&[Last::Quote], out);
                let step = QUOTE_INDENT * self.env.cfg.size.body.twips();
                let inner = Context { indent: ctx.indent + step, quotes: ctx.quotes + 1, ..ctx };
                if let Some(alert) = alert {
                    let label = self.env.cfg.label(match alert {
                        Alert::Note => Label::Note,
                        Alert::Tip => Label::Tip,
                        Alert::Important => Label::Important,
                        Alert::Warning => Label::Warning,
                        Alert::Caution => Label::Caution,
                    });
                    let mut line = Line::new(Face::Quote, self.env.cfg.zh);
                    self.text(&mut line, label, RunFormat { bold: true, ..RunFormat::default() });
                    let props = ParaProps { keep_next: true, ..self.text_props(inner) };
                    self.put(props, line, inner, out);
                }
                self.blocks(blocks, inner, out)?;
                if self.last == Last::Text {
                    self.last = Last::Quote;
                }
            }
            BlockKind::List(list) => self.list(list, ctx, out)?,
            BlockKind::Code { lang, text } => {
                if self.env.cfg.diagram.enabled
                    && diagram::is_diagram(lang)
                    && self.diagram(lang, text, ctx, out)
                {
                    return Ok(());
                }
                self.settle(ctx, out);
                self.separate(&[Last::Code, Last::Table], out);
                code::write_code_block(out, text, lang, ctx.indent, self.env.cfg);
                self.last = Last::Code;
            }
            BlockKind::Math(tex) => self.display_math(tex, ctx, out),
            BlockKind::Table(table) => {
                self.settle(ctx, out);
                self.separate(&[Last::Table, Last::EquationTable], out);
                let cfg = self.env.cfg;
                let columns = |r: &Row<'_>| r.iter().map(|c| c.col_span as usize).sum::<usize>();
                let widest = table.head.iter().chain(&table.body).map(columns).max().unwrap_or(0);
                if widest > 63 {
                    self.warn(format!(
                        "the table has {widest} columns, Word allows 63: the rest is merged into the last one"
                    ));
                }
                write_table(out, table, self.available(ctx), ctx.indent, cfg, self)?;
                self.last = Last::Table;
            }
            BlockKind::Aligned { align, blocks } => {
                self.blocks(blocks, Context { align: *align, ..ctx }, out)?;
            }
            BlockKind::FootnoteDefinition { label, blocks } => self.footnote(label, blocks)?,
            BlockKind::Rule => {
                let line = Line::default();
                self.put(ParaProps::new(style::RULE), line, ctx, out);
            }
            BlockKind::PageBreak => self.page_break = true,
            BlockKind::Toc => self.toc(self.last != Last::Heading, out),
        }
        Ok(())
    }

    /// Draws a diagram as a figure. Returns false if it has to stay source code.
    fn diagram(&mut self, lang: &str, source: &str, ctx: Context, out: &mut String) -> bool {
        let picture = match diagram::render(lang, source, self.env.cfg) {
            Ok(picture) => picture,
            Err(reason) => {
                self.warn(format!("{lang} diagram kept as source code: {reason}"));
                return false;
            }
        };
        self.settle(ctx, out);
        let mut line = Line::new(Face::Body, false);
        // The source stays available to screen readers and to whoever has to redraw it.
        let alt = format!("{lang}: {}", source.trim());
        self.embedded(&mut line, picture, &alt, ctx);
        self.held = Some(Held::Figure { line, caption: None, ctx });
        true
    }

    fn list(&mut self, list: &List<'_>, ctx: Context, out: &mut String) -> Result<()> {
        let depth = ctx.lists.min(8);
        let base = ctx.indent - if ctx.lists > 0 { self.list_left(ctx.lists - 1) } else { 0 };
        let inner = Context {
            indent: base + self.list_left(depth),
            lists: ctx.lists + 1,
            bullets: ctx.bullets + u8::from(list.start.is_none()),
            loose: !list.tight,
            ..ctx
        };
        let mut id = None;
        for item in &list.items {
            // A marker left over from an enclosing item belongs on its own line.
            self.settle(ctx, out);
            let number = if item.task.is_some() && list.start.is_none() {
                None
            } else {
                let id = *id.get_or_insert_with(|| self.parts.numbering.list(list.start, depth, ctx.bullets));
                Some((id, depth))
            };
            self.marker = Some(Marker { number, task: item.task });
            self.blocks(&item.blocks, inner, out)?;
            self.settle(inner, out);
        }
        Ok(())
    }

    fn list_left(&self, depth: u8) -> i32 {
        list_indent(self.env.cfg, depth.min(8)).left
    }

    fn footnote(&mut self, label: &str, blocks: &[Block<'_>]) -> Result<()> {
        let key = label.to_lowercase();
        let used = self.env.outline.footnote_uses.get(&key).is_some_and(|n| *n > 0);
        let state = (self.last, self.marker.take(), std::mem::take(&mut self.page_break));
        self.last = Last::Nothing;
        let mut xml = String::new();
        if used {
            self.part = Part::Footnotes;
            self.note_mark = true;
            self.blocks(blocks, Context::default(), &mut xml)?;
            self.settle(Context::default(), &mut xml);
            self.part = Part::Document;
            if self.last.is_table() {
                spacer(&mut xml);
            }
            self.notes.entry(key).or_default().xml = Some(xml);
        } else {
            self.warn(format!("footnote [^{label}] is never used, its text is at the end of the document"));
            let mut line = Line::new(Face::Body, false);
            self.text(&mut line, &format!("[^{label}]"), RunFormat::default());
            self.put(
                ParaProps { keep_next: true, ..ParaProps::new(style::BODY_FLUSH) },
                line,
                Context::default(),
                &mut xml,
            );
            self.blocks(blocks, Context::default(), &mut xml)?;
            if self.last.is_table() {
                spacer(&mut xml);
            }
            self.unused_notes.push_str(&xml);
        }
        (self.last, self.marker, self.page_break) = state;
        Ok(())
    }

    fn display_math(&mut self, tex: &str, ctx: Context, out: &mut String) {
        self.settle(ctx, out);
        let math = self.convert_math(tex, true);
        if self.last.is_table() {
            spacer(out);
        }
        // A numbered equation is a table in the file.
        // Equations labelled by a project build get a bookmark around their number.
        let name = math.label.as_deref().filter(|_| math.tag.is_some()).map(crate::xref::equation_bookmark);
        let bookmark = name.as_deref().map(|n| (self.next_id(), n));
        let table =
            equation::write_display(out, &math, self.available(ctx), ctx.indent, self.env.cfg, bookmark);
        self.last = if table { Last::EquationTable } else { Last::Equation };
    }

    // ----- paragraphs -----------------------------------------------------

    /// Style and position of ordinary text in this context.
    fn text_props(&self, ctx: Context) -> ParaProps<'static> {
        let mut props = ParaProps::new(style::BODY);
        if let Some(place) = ctx.cell {
            props.style = match (place.header, place.small) {
                (true, false) => style::TABLE_HEAD,
                (true, true) => style::TABLE_HEAD_SMALL,
                (false, false) => style::TABLE_TEXT,
                (false, true) => style::TABLE_TEXT_SMALL,
            };
            props.keep_next = place.keep_next;
            props.align = alignment(place.align);
            if ctx.indent > 0 {
                props.indent = Some(Indent { left: ctx.indent, ..Indent::default() });
            }
        } else if self.part == Part::Footnotes {
            props.style = style::FOOTNOTE_TEXT;
            if ctx.indent > 0 {
                props.indent = Some(Indent { left: ctx.indent, ..Indent::default() });
            } else if !self.note_mark {
                // Later paragraphs line up with the text behind the mark.
                props.indent = Some(Indent { left: self.env.cfg.size.footnote.twips(), ..Indent::default() });
            }
        } else if ctx.quotes > 0 {
            props.style = style::QUOTE;
            if ctx.quotes > 1 || ctx.lists > 0 {
                let right = self.env.cfg.size.body.twips();
                props.indent = Some(Indent { left: ctx.indent, right, first: 0 });
            }
        } else if ctx.lists > 0 {
            props.style = style::LIST;
            props.indent = Some(Indent { left: ctx.indent, ..Indent::default() });
            if ctx.loose {
                props.space_after = Some(60);
            }
        } else if ctx.align != Align::None {
            props.style = style::BODY_FLUSH;
        }
        if ctx.align != Align::None {
            props.align = alignment(ctx.align);
        }
        props
    }

    /// Unformatted text in this context.
    fn format(&self, ctx: Context) -> RunFormat {
        let sizes = &self.env.cfg.size;
        let half_points = match ctx.cell {
            Some(place) if place.small => small_table(self.env.cfg),
            Some(_) => sizes.table.half_points(),
            None if self.part == Part::Footnotes => sizes.footnote.half_points(),
            None if ctx.quotes > 0 => sizes.quote.half_points(),
            None => 0,
        };
        self.sized(half_points)
    }

    fn sized(&self, half_points: i32) -> RunFormat {
        let body = self.env.cfg.size.body.half_points();
        let size = if half_points == body { 0 } else { u8::try_from(half_points).unwrap_or(0) };
        RunFormat { size, ..RunFormat::default() }
    }

    fn face(&self, ctx: Context) -> Face {
        match ctx.cell {
            Some(place) if place.header => Face::Heading,
            None if ctx.quotes > 0 && self.part == Part::Document => Face::Quote,
            _ => Face::Body,
        }
    }

    /// Writes a paragraph, consuming a pending list marker, note mark or page break.
    fn put(&mut self, mut props: ParaProps<'_>, line: Line, ctx: Context, out: &mut String) {
        props.page_break_before |= ctx.cell.is_none() && std::mem::take(&mut self.page_break);
        // The section break already began a page; a heading's own break would add an empty one.
        props.no_page_break |=
            ctx.cell.is_none() && self.part == Part::Document && std::mem::take(&mut self.new_section);
        let mut lead = Line::new(line.face, line.cjk);
        if std::mem::take(&mut self.note_mark) {
            let _ = write!(
                lead.xml,
                "<w:r><w:rPr><w:rStyle w:val=\"{}\"/></w:rPr><w:footnoteRef/></w:r>\
                 <w:r><w:t xml:space=\"preserve\"> </w:t></w:r>",
                style::FOOTNOTE_REFERENCE
            );
        }
        if let Some(marker) = self.marker.take() {
            let level = list_indent(self.env.cfg, ctx.lists.saturating_sub(1).min(8));
            props.number = marker.number;
            // The numbering level carries the indent unless the list itself is moved.
            props.indent = if marker.number.is_some() && ctx.indent == level.left {
                None
            } else {
                Some(Indent { left: ctx.indent, right: 0, first: level.first })
            };
            if let Some(checked) = marker.task {
                self.checkbox(&mut lead, checked);
            }
        }
        if self.last == Last::Table
            && props.space_before.is_none()
            && ctx.cell.is_none()
            && !style::HEADINGS.contains(&props.style)
        {
            props.space_before = Some(AFTER_TABLE);
        }
        out.push_str("<w:p>");
        props.write(out);
        out.push_str(&lead.xml);
        out.push_str(&line.xml);
        out.push_str("</w:p>");
        self.last = Last::Text;
    }

    /// Gives a pending marker or page break its own paragraph, because the next
    /// block cannot carry it.
    fn settle(&mut self, ctx: Context, out: &mut String) {
        if self.marker.is_some() || self.note_mark {
            let props = ParaProps { keep_next: true, ..self.text_props(ctx) };
            self.put(props, Line::default(), ctx, out);
        } else if self.page_break && ctx.cell.is_none() {
            let props = ParaProps { space_before: Some(0), ..ParaProps::new(style::SPACER) };
            self.put(props, Line::default(), ctx, out);
        }
    }

    /// Word merges adjacent tables and adjacent boxes with equal borders.
    fn separate(&mut self, after: &[Last], out: &mut String) {
        if after.contains(&self.last) && self.marker.is_none() {
            let gap = match self.last {
                Last::Table => AFTER_TABLE,
                Last::EquationTable => 0,
                _ => 60,
            };
            let props = ParaProps { space_before: Some(gap), ..ParaProps::new(style::SPACER) };
            self.put(props, Line::default(), Context::default(), out);
        }
    }

    /// Ordinary text: justified unless it contains something that cannot be broken.
    fn put_text(&mut self, line: Line, mut props: ParaProps<'_>, ctx: Context, out: &mut String) {
        if ctx.cell.is_none() {
            props.keep_next |= matches!(line.last, Some(':' | '：'));
            if props.align.is_none() && self.env.cfg.paragraph.justify && line.longest_token > LONG_TOKEN {
                props.align = Some("left");
            }
        }
        self.put(props, line, ctx, out);
    }

    fn plain_paragraph(&mut self, style: &str, face: Face, text: &str, out: &mut String) {
        let mut line = Line::new(face, crate::text::has_cjk(text));
        self.text(&mut line, text, RunFormat::default());
        self.put(ParaProps::new(style), line, Context::default(), out);
    }

    /// A picture on a line of its own becomes a figure even without blank lines
    /// around it, which is how pasted screenshots usually stand in lists.
    fn paragraph(&mut self, content: &[Inline<'_>], ctx: Context, out: &mut String) {
        let has_picture = content.iter().any(|i| matches!(i, Inline::Image(_) | Inline::Link { .. }));
        if !has_picture || ctx.cell.is_some() || self.part == Part::Footnotes {
            return self.text_paragraph(content, ctx, out);
        }
        let mut text_start = 0;
        let mut line_start = 0;
        for i in 0..=content.len() {
            if !matches!(content.get(i), None | Some(Inline::SoftBreak | Inline::LineBreak)) {
                continue;
            }
            let line = &content[line_start..i];
            if let Some(caption) = figure(line) {
                let text = &content[text_start..line_start];
                if !text.iter().all(is_blank) {
                    self.release(self.next_after_figure(text), out);
                    self.text_paragraph(text, ctx, out);
                }
                if self.marker.is_some() {
                    self.text_paragraph(line, ctx, out);
                } else {
                    self.release(Next::Other, out);
                    let mut runs = Line::new(Face::Body, false);
                    self.inlines(&mut runs, trim(line), RunFormat::default(), ctx);
                    self.held = Some(Held::Figure { line: runs, caption, ctx });
                }
                text_start = i + 1;
            }
            line_start = i + 1;
        }
        let rest = content.get(text_start..).unwrap_or_default();
        if !rest.iter().all(is_blank) || text_start == 0 {
            self.release(self.next_after_figure(rest), out);
            self.text_paragraph(rest, ctx, out);
        }
    }

    fn next_after_figure(&self, content: &[Inline<'_>]) -> Next {
        if matches!(self.held, Some(Held::Figure { .. })) && caption_kind(&plain_text(content)).0 {
            Next::FigureCaption
        } else {
            Next::Other
        }
    }

    fn text_paragraph(&mut self, content: &[Inline<'_>], ctx: Context, out: &mut String) {
        let cjk = contains_cjk(content);
        if self.marker.is_none() && ctx.cell.is_none() && self.part == Part::Document {
            let (is_figure, is_table) = caption_kind(&plain_text(content));
            if is_table || (is_figure && self.last == Last::Figure) {
                let mut line = Line::new(Face::Body, cjk);
                let format = self.sized(self.env.cfg.size.caption.half_points());
                self.inlines(&mut line, content, format, ctx);
                if is_table {
                    let below = self.last == Last::Table;
                    self.held = Some(Held::TableCaption { line, ctx, below });
                } else {
                    self.put(ParaProps::new(style::CAPTION), line, ctx, out);
                }
                return;
            }
        }

        // Display math inside a paragraph splits it.
        let mut rest = content;
        let mut continued = false;
        loop {
            let split = rest.iter().position(|i| matches!(i, Inline::Math { display: true, .. }));
            let split = split.filter(|_| ctx.cell.is_none());
            let (text, math) = split.map_or((rest, None), |i| (&rest[..i], Some(&rest[i])));
            let blank = text.iter().all(is_blank);
            if !blank || (math.is_none() && !continued) {
                let mut line = Line::new(self.face(ctx), cjk);
                let format = self.format(ctx);
                self.inlines(&mut line, trim(text), format, ctx);
                let mut props = self.text_props(ctx);
                if props.style == style::BODY && (continued || self.continues_equation(text)) {
                    props.style = style::BODY_FLUSH;
                }
                props.keep_next |= math.is_some();
                self.put_text(line, props, ctx, out);
            }
            let Some(Inline::Math { tex, .. }) = math else { return };
            self.display_math(tex, ctx, out);
            continued = true;
            rest = &rest[split.unwrap_or(0) + 1..];
        }
    }

    /// "其中 x 为…" after an equation goes on with the sentence before it.
    fn continues_equation(&self, content: &[Inline<'_>]) -> bool {
        matches!(self.last, Last::Equation | Last::EquationTable)
            && plain_text(content)
                .split(|c: char| c.is_whitespace() || c == ',' || c == '，')
                .next()
                .is_some_and(|w| {
                    ["其中", "式中", "这里"].iter().any(|p| w.starts_with(p))
                        || ["where", "with", "here"].iter().any(|p| w.eq_ignore_ascii_case(p))
                })
    }

    /// Writes what was held back, now that the following block is known.
    fn release(&mut self, next: Next, out: &mut String) {
        match self.held.take() {
            None => {}
            Some(Held::TableCaption { line, ctx, below }) => {
                if next == Next::Table {
                    let props = ParaProps {
                        keep_next: true,
                        space_before: Some(AFTER_TABLE + 40),
                        space_after: Some(60),
                        ..ParaProps::new(style::CAPTION)
                    };
                    self.put(props, line, ctx, out);
                } else if below {
                    self.last = Last::Text; // no gap between table and caption
                    self.put(ParaProps::new(style::CAPTION), line, ctx, out);
                } else {
                    let props = self.text_props(ctx);
                    self.put_text(line, props, ctx, out);
                }
            }
            Some(Held::Figure { line, caption, ctx }) => {
                let own_caption = next == Next::FigureCaption;
                let caption = caption.filter(|_| !own_caption);
                let props = ParaProps {
                    keep_next: own_caption || caption.is_some(),
                    indent: (ctx.indent > 0).then_some(Indent { left: ctx.indent, ..Indent::default() }),
                    align: alignment(ctx.align),
                    ..ParaProps::new(style::FIGURE)
                };
                self.put(props, line, ctx, out);
                if let Some(text) = caption {
                    self.caption(&text, ctx, out);
                }
                self.last = Last::Figure;
            }
        }
    }

    /// `图 1　…` with a native sequence field, unless the text brings its own number.
    fn caption(&mut self, text: &str, ctx: Context, out: &mut String) {
        let cfg = self.env.cfg;
        let mut line = Line::new(Face::Body, crate::text::has_cjk(text) || cfg.zh);
        if cfg.figure.numbering && !caption_kind(text).0 {
            self.figures += 1;
            let label = cfg.label(Label::Figure);
            self.text(&mut line, &format!("{label} "), RunFormat::default());
            field(&mut line.xml, &format!("SEQ {label} \\* ARABIC"), &self.figures.to_string(), "");
            // An em space, as is customary between number and title.
            self.text(&mut line, "\u{2003}", RunFormat::default());
        }
        self.text(&mut line, text, RunFormat::default());
        let props = ParaProps {
            indent: (ctx.indent > 0).then_some(Indent { left: ctx.indent, ..Indent::default() }),
            align: alignment(ctx.align),
            ..ParaProps::new(style::CAPTION)
        };
        self.put(props, line, ctx, out);
    }

    // ----- headings, title, contents ---------------------------------------

    fn heading(&mut self, level: u8, content: &[Inline<'_>], slug: &str, ctx: Context, out: &mut String) {
        let bookmark = self.bookmark_for(slug);
        let mut line = Line::new(Face::Heading, contains_cjk(content));
        let sizes = &self.env.cfg.size;
        let format = self.sized(if self.title_due {
            sizes.title.half_points()
        } else {
            [sizes.h1, sizes.h2, sizes.h3, sizes.h4, sizes.h5, sizes.h6]
                [usize::from(self.outline_level(level)) - 1]
                .half_points()
        });
        if let Some(name) = &bookmark {
            let id = self.next_id();
            let _ = write!(line.xml, "<w:bookmarkStart w:id=\"{id}\" w:name=\"{name}\"/>");
            self.inlines(&mut line, content, format, ctx);
            let _ = write!(line.xml, "<w:bookmarkEnd w:id=\"{id}\"/>");
        } else {
            self.inlines(&mut line, content, format, ctx);
        }

        if ctx.cell.is_some() || ctx.lists > 0 || ctx.quotes > 0 || self.part == Part::Footnotes {
            // A heading inside another block does not belong in the outline.
            let mut line = Line::new(self.face(ctx), contains_cjk(content));
            let format = RunFormat { bold: true, ..self.format(ctx) };
            self.inlines(&mut line, content, format, ctx);
            let props = ParaProps { keep_next: true, ..self.text_props(ctx) };
            return self.put(props, line, ctx, out);
        }
        if std::mem::take(&mut self.title_due) {
            self.put(ParaProps::new(style::TITLE), line, ctx, out);
            self.title_details(out);
            self.configured_toc(out);
            return;
        }
        let mut props =
            ParaProps { align: alignment(ctx.align), ..ParaProps::new(self.heading_style(level)) };
        if self.env.cfg.heading.numbering != HeadingNumbering::None
            && self.headings.get(slug).is_some_and(|&i| self.numbers.get(i).is_some_and(Option::is_none))
        {
            // numId 0 switches the numbering of the heading style off for this heading.
            props.number = Some((0, 0));
        }
        self.put(props, line, ctx, out);
        self.last = Last::Heading;
    }

    fn heading_style(&self, level: u8) -> &'static str {
        style::HEADINGS[usize::from(self.outline_level(level)) - 1]
    }

    fn outline_level(&self, level: u8) -> u8 {
        (level - u8::from(self.promoted)).clamp(1, 6)
    }

    /// Name of a heading's bookmark if anything refers to it.
    pub(super) fn bookmark_for(&self, fragment: &str) -> Option<String> {
        let decoded = decode_fragment(fragment);
        let slug = decoded.to_lowercase();
        let index = *self.headings.get(slug.as_str()).or_else(|| self.headings.get(decoded.as_str()))?;
        let wanted = self.env.cfg.toc.enabled
            || self.env.outline.has_toc
            || self.env.outline.anchors.contains(&slug)
            || self.env.outline.anchors.contains(&decoded);
        wanted.then(|| format!("_Toc{:06}", index + 1))
    }

    /// Subtitle, authors, date, abstract and keywords from the front matter.
    fn title_details(&mut self, out: &mut String) {
        let env = self.env;
        let Some(front) = &env.outline.front_matter else { return };
        let separator = if env.cfg.zh { "　" } else { ", " };
        if let Some(subtitle) = &front.subtitle {
            self.plain_paragraph(style::SUBTITLE, Face::Body, subtitle, out);
        }
        if !front.authors.is_empty() {
            self.plain_paragraph(style::AUTHOR, Face::Body, &front.authors.join(separator), out);
        }
        if let Some(date) = &front.date {
            self.plain_paragraph(style::AUTHOR, Face::Body, date, out);
        }
        let list_separator = if env.cfg.zh { "；" } else { "; " };
        let keywords = (!front.keywords.is_empty()).then(|| front.keywords.join(list_separator));
        for (label, text) in [(Label::Abstract, &front.summary), (Label::Keywords, &keywords)] {
            let Some(text) = text else { continue };
            for (i, part) in text.lines().filter(|l| !l.trim().is_empty()).enumerate() {
                let mut line = Line::new(Face::Body, env.cfg.zh);
                if i == 0 {
                    let colon = if env.cfg.zh { "：" } else { ": " };
                    let bold = RunFormat { bold: true, ..RunFormat::default() };
                    self.text(&mut line, &format!("{}{colon}", env.cfg.label(label)), bold);
                }
                self.text(&mut line, part.trim(), RunFormat::default());
                self.put(ParaProps::new(style::ABSTRACT), line, Context::default(), out);
            }
        }
    }

    fn configured_toc(&mut self, out: &mut String) {
        if std::mem::take(&mut self.toc_due) {
            self.toc(true, out);
        }
    }

    /// A native table of contents with ready-made entries. Page numbers are fields
    /// that Word fills in when it opens the document.
    fn toc(&mut self, label: bool, out: &mut String) {
        self.settle(Context::default(), out);
        let env = self.env;
        let depth = env.cfg.toc.depth;
        let skip = usize::from(self.promoted);
        let entries: Vec<_> = env
            .outline
            .headings
            .iter()
            .enumerate()
            .skip(skip)
            .map(|(i, h)| (i + 1, self.outline_level(h.level), h.text.trim()))
            .filter(|(_, level, _)| *level <= depth)
            .collect();
        if entries.is_empty() {
            self.warn("the table of contents is empty: there are no headings");
            return;
        }
        out.push_str(
            "<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val=\"Table of Contents\"/>\
             <w:docPartUnique/></w:docPartObj></w:sdtPr><w:sdtContent>",
        );
        let new_page = env.cfg.toc.new_page && label;
        if label {
            self.page_break |= new_page;
            self.plain_paragraph(style::TOC_HEADING, Face::Heading, env.cfg.label(Label::Contents), out);
        }
        let last = entries.len() - 1;
        for (n, (index, level, text)) in entries.into_iter().enumerate() {
            out.push_str("<w:p>");
            let tabs = [(env.cfg.text_width(), "right", "dot")];
            ParaProps { tabs: &tabs, ..ParaProps::new(style::TOC[usize::from(level) - 1]) }.write(out);
            if n == 0 {
                let _ = write!(
                    out,
                    "<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> \
                     TOC \\o &quot;1-{depth}&quot; \\h \\z \\u </w:instrText></w:r>\
                     <w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>"
                );
            }
            let _ = write!(out, "<w:hyperlink w:anchor=\"_Toc{index:06}\" w:history=\"1\"><w:r>");
            // Word rebuilds the entries with their numbers; other readers show these.
            if let Some(Some(number)) = self.numbers.get(index - 1) {
                text_element(out, number);
            }
            text_element(out, text);
            out.push_str("</w:r><w:r><w:tab/></w:r>");
            field(out, &format!("PAGEREF _Toc{index:06} \\h"), " ", "");
            out.push_str("</w:hyperlink>");
            if n == last {
                out.push_str("<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>");
            }
            out.push_str("</w:p>");
        }
        out.push_str("</w:sdtContent></w:sdt>");
        self.parts.has_toc = true;
        self.last = Last::Text;
        if self.env.cfg.page.roman_front_matter && !self.parts.front_section {
            // Everything so far is front matter: a section break ends it on its own page.
            out.push_str("<w:p><w:pPr>");
            let _ = write!(out, "<w:pStyle w:val=\"{}\"/>", style::SPACER);
            out.push_str(&super::page::section(self.env.cfg, super::page::Numbers::Roman));
            out.push_str("</w:pPr></w:p>");
            self.parts.front_section = true;
            self.page_break = false;
            self.new_section = true;
        } else {
            // The text after the contents starts on a new page too.
            self.page_break |= new_page;
        }
    }
}

impl CellRenderer for Body<'_> {
    fn render_cell(&mut self, cell: &Cell<'_>, place: CellPlace, out: &mut String) -> Result<()> {
        let outer = std::mem::replace(&mut self.last, Last::Nothing);
        let ctx = Context { cell: Some(place), ..Context::default() };
        self.blocks(&cell.blocks, ctx, out)?;
        self.settle(ctx, out);
        // Every cell must end in a paragraph.
        if self.last == Last::Nothing || self.last.is_table() {
            let props = self.text_props(ctx);
            self.put(props, Line::default(), ctx, out);
        }
        self.last = outer;
        Ok(())
    }
}

fn alignment(align: Align) -> Option<&'static str> {
    match align {
        Align::None => None,
        Align::Left => Some("left"),
        Align::Center => Some("center"),
        Align::Right => Some("right"),
    }
}

fn is_blank(inline: &Inline<'_>) -> bool {
    match inline {
        Inline::SoftBreak | Inline::LineBreak => true,
        Inline::Text(t) => t.trim().is_empty(),
        _ => false,
    }
}

/// Drop breaks and blank text at both ends.
fn trim<'s, 'a>(mut inlines: &'s [Inline<'a>]) -> &'s [Inline<'a>] {
    while let [first, rest @ ..] = inlines
        && is_blank(first)
    {
        inlines = rest;
    }
    while let [rest @ .., last] = inlines
        && is_blank(last)
    {
        inlines = rest;
    }
    inlines
}

/// If the paragraph holds nothing but pictures: the caption of a single one.
#[allow(clippy::option_option)]
fn figure(content: &[Inline<'_>]) -> Option<Option<String>> {
    fn image<'s, 'a>(i: &'s Inline<'a>) -> Option<&'s crate::markdown::ast::Image<'a>> {
        match i {
            Inline::Image(image) => Some(image),
            Inline::Link { content, .. } => match &content[..] {
                [one] => image(one),
                _ => None,
            },
            _ => None,
        }
    }
    let mut images = Vec::new();
    for inline in content.iter().filter(|i| !is_blank(i)) {
        images.push(image(inline)?);
    }
    match &images[..] {
        [] => None,
        [one] => {
            let title = one.title.trim();
            let alt = one.alt.trim();
            Some(if !title.is_empty() {
                Some(title.to_owned())
            } else if is_generated_alt(alt, &one.dest) {
                None
            } else {
                Some(alt.to_owned())
            })
        }
        _ => Some(None),
    }
}

/// Alt texts that editors insert, such as `image-20240518101500123`.
fn is_generated_alt(alt: &str, dest: &str) -> bool {
    let lower = alt.to_lowercase();
    let file = dest.rsplit(['/', '\\']).next().unwrap_or(dest);
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let has_image_extension = lower.rsplit_once('.').is_some_and(|(_, e)| {
        matches!(e, "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "tif" | "tiff")
    });
    let rest = [
        "pasted image",
        "screenshot",
        "untitled",
        "image",
        "img",
        "picture",
        "图片",
        "截图",
        "alt text",
        "alt",
    ]
    .iter()
    .find_map(|p| lower.strip_prefix(p))
    .unwrap_or(&lower);
    alt.is_empty()
        || alt == file
        || alt == stem
        || has_image_extension
        || !rest.chars().any(char::is_alphabetic)
}

/// Whether a short paragraph is a numbered (figure, table) caption: `图 1-2 系统结构`.
fn caption_kind(text: &str) -> (bool, bool) {
    let text = text.trim();
    let numbered = |labels: &[&str]| {
        labels.iter().any(|label| {
            let Some(rest) = text.strip_prefix(label) else { return false };
            let rest = rest.trim_start_matches(['.', ' ', '\u{A0}', '\u{3000}']);
            let after =
                rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '–'));
            rest.starts_with(|c: char| c.is_ascii_digit())
                && after.chars().next().is_none_or(|c| c.is_whitespace() || matches!(c, ':' | '：' | '、'))
        })
    };
    if text.chars().count() > 80 || text.ends_with(['。', '；', ';']) {
        return (false, false);
    }
    (numbered(&["图", "Figure", "Fig"]), numbered(&["表", "Table", "Tab"]))
}

/// Undo percent-encoding in a link fragment.
fn decode_fragment(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

/// Circled digits for cached cross-references to notes.
pub(super) fn note_mark(id: u32, marks: FootnoteMarks) -> String {
    match marks {
        FootnoteMarks::Circled if (1..=20).contains(&id) => {
            char::from_u32(0x245F + id).map_or_else(String::new, String::from)
        }
        _ => escaped(&id.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions_are_recognised() {
        assert_eq!(caption_kind("图 1 系统结构"), (true, false));
        assert_eq!(caption_kind("图1-2：流程"), (true, false));
        assert_eq!(caption_kind("表 3.1　参数"), (false, true));
        assert_eq!(caption_kind("Table 2. Results"), (false, true));
        assert_eq!(caption_kind("Fig. 4"), (true, false));
        for sentence in ["图1展示了系统结构", "表 1 列出了全部参数。", "表示方法", "Table of contents", "图"]
        {
            assert_eq!(caption_kind(sentence), (false, false), "{sentence}");
        }
    }

    #[test]
    fn generated_alt_texts_are_no_captions() {
        for (alt, dest) in [
            ("image-20240518101500123", "/x/image-20240518101500123.png"),
            ("", "a.png"),
            ("截图 2024", "a.png"),
            ("Pasted image 20240101", "b.png"),
            ("diagram", "img/diagram.svg"),
            ("a.JPG", "b.png"),
        ] {
            assert!(is_generated_alt(alt, dest), "{alt}");
        }
        assert!(!is_generated_alt("系统总体架构", "a.png") && !is_generated_alt("Image quality", "a.png"));
    }
}
