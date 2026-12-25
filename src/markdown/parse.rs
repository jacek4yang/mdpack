//! Builds the document tree, one top-level block at a time.
//!
//! The builder keeps an explicit stack of open elements. Markdown events and
//! HTML tags (see `rich_html.rs`) push and pop the same stack, which is what
//! lets `<div align="center">` or `<td>` contain Markdown.

use crate::config::Config;
use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::Range;

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, CowStr, Event, LinkType, OffsetIter, Options, Parser, Tag,
    TagEnd,
};

use super::ast::{
    Alert, Align, Block, BlockKind, Cell, Image, Inline, InlineStyle, Length, List, ListItem, Row, Str, Table,
};
use super::slug::Slugger;
use super::{autolink, front_matter, options};

/// Open elements beyond this depth are flattened into their parent, so that
/// neither parsing nor writing can exhaust the stack.
pub(super) const MAX_DEPTH: usize = 64;

/// Iterator over the top-level blocks of a document.
pub struct Blocks<'a> {
    events: OffsetIter<'a>,
    builder: Builder<'a>,
    done: bool,
}

impl std::fmt::Debug for Blocks<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Blocks").field("depth", &self.builder.frames.len()).finish_non_exhaustive()
    }
}

/// Front matter is skipped (see `outline`); footnote definitions are yielded where they stand.
pub fn blocks<'a>(text: &'a str, cfg: &Config) -> Blocks<'a> {
    let base = front_matter::split(text).map_or(0, |(_, end)| end);
    let src = &text[base..];
    let mut options = options() - Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    if cfg.syntax.superscript {
        options.insert(Options::ENABLE_SUPERSCRIPT);
    }
    if cfg.syntax.subscript {
        options.insert(Options::ENABLE_SUBSCRIPT);
    }
    Blocks {
        events: Parser::new_ext(src, options).into_offset_iter(),
        builder: Builder::new(src, base),
        done: false,
    }
}

impl Blocks<'_> {
    /// What had to be approximated since the last call: (byte offset, message).
    pub fn take_problems(&mut self) -> Vec<(usize, String)> {
        std::mem::take(&mut self.builder.problems)
    }
}

impl<'a> Iterator for Blocks<'a> {
    type Item = Block<'a>;

    fn next(&mut self) -> Option<Block<'a>> {
        loop {
            if let Some(block) = self.builder.ready.pop_front() {
                return Some(block);
            }
            if self.done {
                return None;
            }
            match self.events.next() {
                Some((event, range)) => self.builder.event(event, range),
                None => {
                    self.builder.truncate(1);
                    self.done = true;
                }
            }
        }
    }
}

/// Text content without any formatting, as used for anchors and titles.
pub fn plain_text(inlines: &[Inline<'_>]) -> String {
    fn walk(inlines: &[Inline<'_>], out: &mut String) {
        for i in inlines {
            match i {
                Inline::Text(t) | Inline::Code(t) | Inline::Math { tex: t, .. } => out.push_str(t),
                Inline::Styled { content, .. } | Inline::Link { content, .. } => walk(content, out),
                Inline::Image(image) => out.push_str(&image.alt),
                Inline::FootnoteReference(_) => {}
                Inline::SoftBreak | Inline::LineBreak => out.push(' '),
            }
        }
    }
    let mut out = String::new();
    walk(inlines, &mut out);
    out
}

/// An open element.
#[derive(Debug)]
pub(super) struct Frame<'a> {
    pub kind: Kind<'a>,
    /// Name of the HTML element that opened it; empty for Markdown.
    pub tag: &'static str,
    pub offset: usize,
    pub blocks: Vec<Block<'a>>,
    pub inlines: Vec<Inline<'a>>,
}

#[derive(Debug)]
pub(super) enum Kind<'a> {
    // Block containers.
    Root,
    Group {
        align: Option<Align>,
        break_after: bool,
    },
    Figure {
        caption: Option<Vec<Inline<'a>>>,
    },
    Quote(Option<Alert>),
    List {
        start: Option<u64>,
        loose: bool,
        items: Vec<ListItem<'a>>,
    },
    Item {
        task: Option<bool>,
    },
    Footnote(Str<'a>),
    Table {
        aligns: Vec<Align>,
        head: Vec<Row<'a>>,
        body: Vec<Row<'a>>,
    },
    Section {
        head: bool,
        rows: Vec<(bool, Row<'a>)>,
    },
    Row {
        head: bool,
        cells: Row<'a>,
        aligns: Vec<Option<Align>>,
    },
    Cell {
        head: bool,
        align: Option<Align>,
        col_span: u32,
        row_span: u32,
    },
    // Containers of inline content.
    Paragraph,
    /// `<summary>`, `<dt>`: a paragraph in bold.
    StrongParagraph,
    /// `<figcaption>`, `<caption>`.
    Caption,
    Heading(u8),
    // Inline elements.
    Styled(InlineStyle),
    Link {
        dest: Str<'a>,
        title: Str<'a>,
    },
    Capture(Capture<'a>, String),
}

/// Elements of which only the text is kept.
#[derive(Debug)]
pub(super) enum Capture<'a> {
    Image {
        dest: Str<'a>,
        title: Str<'a>,
    },
    Code,
    /// `<pre>`, with the language of a nested `<code class="language-…">`.
    Pre(String),
    /// `<video>` and friends: becomes a link; the fallback text is dropped.
    Media {
        dest: String,
    },
}

impl Kind<'_> {
    pub fn is_block_container(&self) -> bool {
        matches!(
            self,
            Self::Root
                | Self::Group { .. }
                | Self::Figure { .. }
                | Self::Quote(_)
                | Self::List { .. }
                | Self::Item { .. }
                | Self::Footnote(_)
                | Self::Table { .. }
                | Self::Section { .. }
                | Self::Row { .. }
                | Self::Cell { .. }
        )
    }
}

/// Mark of a Markdown element for which no frame was opened.
const NO_FRAME: usize = usize::MAX;

pub(super) struct Builder<'a> {
    pub src: &'a str,
    /// Offset of `src` in the whole text.
    pub base: usize,
    pub frames: Vec<Frame<'a>>,
    /// Frame index per open Markdown element.
    marks: Vec<usize>,
    pub ready: VecDeque<Block<'a>>,
    pub problems: Vec<(usize, String)>,
    slugger: Slugger,
    /// Text not yet added to the tree; consecutive events are joined first.
    pending: Str<'a>,
    /// Source range of `pending` while it is a plain slice of the source.
    pending_range: Range<usize>,
    code: Option<(Str<'a>, String, usize)>,
    /// Text of the current HTML block and whether it is one slice of the source.
    html: Option<Str<'a>>,
    html_range: Range<usize>,
    /// Inside an element whose content is dropped (`<svg>`).
    pub skip: Option<&'static str>,
}

impl<'a> Builder<'a> {
    fn new(src: &'a str, base: usize) -> Self {
        let root = Frame { kind: Kind::Root, tag: "", offset: 0, blocks: Vec::new(), inlines: Vec::new() };
        Self {
            src,
            base,
            frames: vec![root],
            marks: Vec::new(),
            ready: VecDeque::new(),
            problems: Vec::new(),
            slugger: Slugger::default(),
            pending: Cow::Borrowed(""),
            pending_range: 0..0,
            code: None,
            html: None,
            html_range: 0..0,
            skip: None,
        }
    }

    pub fn top(&mut self) -> &mut Frame<'a> {
        self.frames.last_mut().expect("the root frame is never popped")
    }

    pub fn full(&self) -> bool {
        self.frames.len() >= MAX_DEPTH
    }

    pub fn problem(&mut self, offset: usize, message: impl Into<String>) {
        self.problems.push((self.base + offset, message.into()));
    }

    // --- events -----------------------------------------------------------

    fn event(&mut self, event: Event<'a>, range: Range<usize>) {
        let at = range.start;
        match event {
            Event::Start(tag) => self.start(tag, range),
            Event::End(tag) => self.end(tag),
            Event::Text(t) => match (&mut self.code, self.skip) {
                (Some((_, code, _)), _) => code.push_str(&t),
                (None, Some(_)) => {}
                (None, None) => self.push_text(t, range),
            },
            Event::Html(t) => {
                if let Some(html) = &mut self.html {
                    append(html, self.src, &mut self.html_range, into_str(t), range);
                }
            }
            Event::InlineHtml(t) => self.inline_html(&t, at),
            _ if self.skip.is_some() => {}
            Event::Code(t) => self.push_inline(Inline::Code(into_str(t)), at),
            Event::InlineMath(t) => {
                if self.src.as_bytes().get(range.end).is_some_and(u8::is_ascii_digit) {
                    // Prices, not math: `$5/月,$6`.
                    self.push_text(CowStr::Borrowed(&self.src[range.clone()]), range);
                    return;
                }
                let mut tex = into_str(t);
                if tex.len() > 2 && tex.starts_with('`') && tex.ends_with('`') {
                    tex = match tex {
                        Cow::Borrowed(s) => Cow::Borrowed(&s[1..s.len() - 1]),
                        Cow::Owned(s) => Cow::Owned(s[1..s.len() - 1].to_owned()),
                    };
                }
                self.push_inline(Inline::Math { tex, display: false }, at);
            }
            Event::DisplayMath(t) => {
                self.push_inline(Inline::Math { tex: into_str(t), display: true }, at);
            }
            Event::FootnoteReference(label) => {
                self.push_inline(Inline::FootnoteReference(into_str(label)), at);
            }
            Event::SoftBreak => self.push_inline(Inline::SoftBreak, at),
            Event::HardBreak => self.push_inline(Inline::LineBreak, at),
            Event::Rule => {
                self.close_inline();
                self.push_block(BlockKind::Rule, at);
            }
            Event::TaskListMarker(checked) => {
                let item = self.frames.iter_mut().rev().find_map(|f| match &mut f.kind {
                    Kind::Item { task } => Some(task),
                    _ => None,
                });
                if let Some(task) = item {
                    *task = Some(checked);
                }
            }
        }
    }

    fn start(&mut self, tag: Tag<'a>, range: Range<usize>) {
        let at = range.start;
        match tag {
            Tag::Paragraph => {
                self.close_inline();
                if let Kind::Item { .. } = self.top().kind {
                    let parent = self.frames.len() - 2;
                    if let Kind::List { loose, .. } = &mut self.frames[parent].kind {
                        *loose = true;
                    }
                }
                self.open_marked(Kind::Paragraph, at);
            }
            Tag::Heading { level, .. } => self.start_block(Kind::Heading(level as u8), at),
            Tag::BlockQuote(kind) => {
                let alert = kind.map(|k| match k {
                    BlockQuoteKind::Note => Alert::Note,
                    BlockQuoteKind::Tip => Alert::Tip,
                    BlockQuoteKind::Important => Alert::Important,
                    BlockQuoteKind::Warning => Alert::Warning,
                    BlockQuoteKind::Caution => Alert::Caution,
                });
                if self.full() {
                    self.skip_frame();
                } else {
                    self.start_block(Kind::Quote(alert), at);
                }
            }
            Tag::CodeBlock(kind) => {
                self.close_inline();
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => language(into_str(info)),
                    CodeBlockKind::Indented => Cow::Borrowed(""),
                };
                self.code = Some((lang, String::with_capacity(range.len()), at));
            }
            Tag::HtmlBlock => self.html = Some(Cow::Borrowed("")),
            Tag::List(start) => {
                // A list needs room for its items, too.
                if self.frames.len() + 2 > MAX_DEPTH {
                    self.skip_frame();
                } else {
                    self.start_block(Kind::List { start, loose: false, items: Vec::new() }, at);
                }
            }
            Tag::Item => {
                self.close_inline();
                if matches!(self.top().kind, Kind::List { .. }) {
                    self.start_block(Kind::Item { task: None }, at);
                } else {
                    self.skip_frame();
                }
            }
            Tag::FootnoteDefinition(label) => self.start_block(Kind::Footnote(into_str(label)), at),
            Tag::Table(aligns) => {
                let aligns = aligns
                    .into_iter()
                    .map(|a| match a {
                        Alignment::None => Align::None,
                        Alignment::Left => Align::Left,
                        Alignment::Center => Align::Center,
                        Alignment::Right => Align::Right,
                    })
                    .collect();
                self.start_block(Kind::Table { aligns, head: Vec::new(), body: Vec::new() }, at);
            }
            Tag::TableHead | Tag::TableRow => {
                let head = matches!(tag, Tag::TableHead);
                self.start_block(Kind::Row { head, cells: Vec::new(), aligns: Vec::new() }, at);
            }
            Tag::TableCell => {
                self.start_block(Kind::Cell { head: true, align: None, col_span: 1, row_span: 1 }, at);
            }
            Tag::Emphasis => self.start_inline(Kind::Styled(InlineStyle::Emphasis), at),
            Tag::Strong => self.start_inline(Kind::Styled(InlineStyle::Strong), at),
            Tag::Strikethrough => self.start_inline(Kind::Styled(InlineStyle::Strikethrough), at),
            Tag::Superscript => self.start_inline(Kind::Styled(InlineStyle::Superscript), at),
            Tag::Subscript => self.start_inline(Kind::Styled(InlineStyle::Subscript), at),
            Tag::Link { link_type, dest_url, title, .. } => {
                let mut dest = into_str(dest_url);
                if link_type == LinkType::Email && !dest.starts_with("mailto:") {
                    dest = Cow::Owned(format!("mailto:{dest}"));
                }
                self.start_inline(Kind::Link { dest, title: into_str(title) }, at);
            }
            Tag::Image { dest_url, title, .. } => {
                let capture = Capture::Image { dest: into_str(dest_url), title: into_str(title) };
                self.flush();
                if matches!(self.top().kind, Kind::Capture(..)) {
                    self.marks.push(NO_FRAME);
                } else {
                    // Even at the depth limit: an image is a leaf.
                    self.ensure_paragraph(at);
                    self.open_marked(Kind::Capture(capture, String::new()), at);
                }
            }
            Tag::DefinitionList | Tag::DefinitionListTitle | Tag::DefinitionListDefinition => {
                self.skip_frame()
            }
            Tag::MetadataBlock(_) => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::CodeBlock => {
                if let Some((lang, mut code, at)) = self.code.take() {
                    if code.ends_with('\n') {
                        code.pop();
                        if code.ends_with('\r') {
                            code.pop();
                        }
                    }
                    self.push_code(lang, code, at);
                }
            }
            TagEnd::HtmlBlock => {
                if let Some(html) = self.html.take() {
                    let at = self.html_range.start;
                    self.html_block(&html, at);
                }
            }
            TagEnd::MetadataBlock(_) => {}
            _ => {
                let mark = self.marks.pop().unwrap_or(NO_FRAME);
                if mark != NO_FRAME {
                    self.truncate(mark);
                } else if !is_inline(tag) {
                    self.close_inline();
                }
            }
        }
    }

    // --- opening ----------------------------------------------------------

    fn open_marked(&mut self, kind: Kind<'a>, offset: usize) {
        self.marks.push(self.frames.len());
        self.open(kind, "", offset);
    }

    pub fn open(&mut self, kind: Kind<'a>, tag: &'static str, offset: usize) {
        self.frames.push(Frame { kind, tag, offset, blocks: Vec::new(), inlines: Vec::new() });
    }

    fn start_block(&mut self, kind: Kind<'a>, offset: usize) {
        self.close_inline();
        self.open_marked(kind, offset);
    }

    fn start_inline(&mut self, kind: Kind<'a>, offset: usize) {
        self.flush();
        if self.full() {
            if let Kind::Link { dest, .. } = &kind {
                let message = format!("nesting too deep, link target dropped: {dest}");
                self.problem(offset, message);
            }
            self.marks.push(NO_FRAME);
        } else if matches!(self.top().kind, Kind::Capture(..)) {
            self.marks.push(NO_FRAME);
        } else {
            self.ensure_paragraph(offset);
            self.open_marked(kind, offset);
        }
    }

    /// Flatten an element into its parent, still separating it as a block.
    fn skip_frame(&mut self) {
        self.close_inline();
        self.marks.push(NO_FRAME);
    }

    pub fn ensure_paragraph(&mut self, offset: usize) {
        if self.top().kind.is_block_container() {
            self.open(Kind::Paragraph, "", offset);
        }
    }

    // --- content ----------------------------------------------------------

    fn push_text(&mut self, text: CowStr<'a>, range: Range<usize>) {
        let mut pending = std::mem::replace(&mut self.pending, Cow::Borrowed(""));
        append(&mut pending, self.src, &mut self.pending_range, into_str(text), range);
        self.pending = pending;
    }

    /// Text that is not a slice of the source.
    pub fn push_owned(&mut self, text: &str, offset: usize) {
        if self.pending.is_empty() {
            self.pending_range = offset..offset;
        }
        self.pending.to_mut().push_str(text);
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let text = std::mem::replace(&mut self.pending, Cow::Borrowed(""));
        self.ensure_paragraph(self.pending_range.start);
        let in_link = self
            .frames
            .iter()
            .rev()
            .take_while(|f| !f.kind.is_block_container())
            .any(|f| matches!(f.kind, Kind::Link { .. }));
        let top = self.top();
        match &mut top.kind {
            Kind::Capture(_, buffer) => buffer.push_str(&text),
            _ if in_link => top.inlines.push(Inline::Text(text)),
            _ => autolink::push_linked(text, &mut top.inlines),
        }
    }

    pub fn push_inline(&mut self, inline: Inline<'a>, offset: usize) {
        self.flush();
        if let Kind::Capture(kind, buffer) = &mut self.top().kind {
            match (kind, inline) {
                (Capture::Pre(_), Inline::SoftBreak | Inline::LineBreak) => buffer.push('\n'),
                (_, i) => buffer.push_str(&plain_text(&[i])),
            }
            return;
        }
        self.ensure_paragraph(offset);
        self.top().inlines.push(inline);
    }

    pub fn push_code(&mut self, lang: Str<'a>, text: String, offset: usize) {
        let kind = if lang.eq_ignore_ascii_case("math") {
            BlockKind::Math(Cow::Owned(text))
        } else {
            BlockKind::Code { lang, text }
        };
        self.push_block(kind, offset);
    }

    pub fn push_block(&mut self, kind: BlockKind<'a>, offset: usize) {
        let block = Block { kind, offset: self.base + offset };
        self.deliver(block);
    }

    fn deliver(&mut self, block: Block<'a>) {
        let ready = &mut self.ready;
        let top = self.frames.last_mut().expect("the root frame is never popped");
        match &mut top.kind {
            Kind::Root => ready.push_back(block),
            // Stray content between `<li>` elements joins the previous item.
            Kind::List { items, .. } => match items.last_mut() {
                Some(item) => item.blocks.push(block),
                None => items.push(ListItem { task: None, blocks: vec![block] }),
            },
            _ => top.blocks.push(block),
        }
    }

    // --- closing ----------------------------------------------------------

    /// End everything that holds inline content.
    pub fn close_inline(&mut self) {
        self.flush();
        while !self.top().kind.is_block_container() {
            self.pop();
        }
    }

    pub fn truncate(&mut self, len: usize) {
        self.flush();
        while self.frames.len() > len.max(1) {
            self.pop();
        }
    }

    /// Close the innermost frame and hand its content to the parent.
    fn pop(&mut self) {
        let Some(frame) = self.frames.pop() else { return };
        let Frame { kind, offset, blocks, mut inlines, .. } = frame;
        match kind {
            Kind::Root => {}
            Kind::Paragraph => self.finish_paragraph(inlines, offset),
            Kind::StrongParagraph => {
                trim(&mut inlines);
                if !inlines.is_empty() {
                    let strong = Inline::Styled { style: InlineStyle::Strong, content: inlines };
                    self.push_block(BlockKind::Paragraph(vec![strong]), offset);
                }
            }
            Kind::Caption => {
                trim(&mut inlines);
                match &mut self.top().kind {
                    Kind::Figure { caption } if caption.is_none() => *caption = Some(inlines),
                    _ => self.finish_paragraph(inlines, offset),
                }
            }
            Kind::Heading(level) => {
                trim(&mut inlines);
                if !inlines.is_empty() {
                    let slug = self.slugger.slug(&plain_text(&inlines));
                    self.push_block(BlockKind::Heading { level, content: inlines, slug }, offset);
                }
            }
            Kind::Styled(style) => {
                if !inlines.is_empty() {
                    self.top().inlines.push(Inline::Styled { style, content: inlines });
                }
            }
            Kind::Link { dest, title } => {
                if dest.is_empty() {
                    self.top().inlines.append(&mut inlines);
                } else {
                    if inlines.is_empty() {
                        inlines.push(Inline::Text(dest.clone()));
                    }
                    self.top().inlines.push(Inline::Link { dest, title, content: inlines });
                }
            }
            Kind::Capture(capture, text) => self.finish_capture(capture, text, offset),
            Kind::Group { align, break_after } => {
                match align {
                    Some(align) if !blocks.is_empty() => {
                        self.push_block(BlockKind::Aligned { align, blocks }, offset);
                    }
                    _ => blocks.into_iter().for_each(|b| self.deliver(b)),
                }
                if break_after {
                    self.push_block(BlockKind::PageBreak, offset);
                }
            }
            Kind::Figure { caption } => self.finish_figure(blocks, caption, offset),
            Kind::Quote(alert) => {
                if !blocks.is_empty() || alert.is_some() {
                    self.push_block(BlockKind::Quote { alert, blocks }, offset);
                }
            }
            Kind::List { start, loose, items } => {
                if !items.is_empty() {
                    self.push_block(BlockKind::List(List { start, tight: !loose, items }), offset);
                }
            }
            Kind::Item { task } => {
                let item = ListItem { task, blocks: or_empty_paragraph(blocks, self.base + offset) };
                match &mut self.top().kind {
                    Kind::List { items, .. } => items.push(item),
                    _ => self.push_block(
                        BlockKind::List(List { start: None, tight: true, items: vec![item] }),
                        offset,
                    ),
                }
            }
            Kind::Footnote(label) => {
                // Always top-level, wherever it was written.
                let kind = BlockKind::FootnoteDefinition { label, blocks };
                self.ready.push_back(Block { kind, offset: self.base + offset });
            }
            Kind::Cell { head, align, col_span, row_span } => {
                let blocks = or_empty_paragraph(blocks, self.base + offset);
                match &mut self.top().kind {
                    Kind::Row { head: row_head, cells, aligns } => {
                        *row_head &= head;
                        cells.push(Cell { blocks, col_span, row_span });
                        aligns.push(align);
                        aligns.extend((1..col_span).map(|_| None));
                    }
                    _ => blocks.into_iter().for_each(|b| self.deliver(b)),
                }
            }
            Kind::Row { head, cells, aligns } => self.finish_row(head, cells, &aligns, blocks),
            Kind::Section { head, rows } => {
                for (row_head, row) in rows {
                    self.add_row(head || row_head, row);
                }
                blocks.into_iter().for_each(|b| self.deliver(b));
            }
            Kind::Table { mut aligns, head, body } => {
                blocks.into_iter().for_each(|b| self.deliver(b));
                if !(head.is_empty() && body.is_empty()) {
                    let width = |r: &Row<'_>| r.iter().map(|c| c.col_span as usize).sum::<usize>();
                    let columns = head.iter().chain(&body).map(width).max().unwrap_or(0);
                    aligns.resize(columns.max(aligns.len()), Align::None);
                    self.push_block(BlockKind::Table(Table { aligns, head, body }), offset);
                }
            }
        }
    }

    fn finish_row(
        &mut self,
        head: bool,
        cells: Row<'a>,
        cell_aligns: &[Option<Align>],
        stray: Vec<Block<'a>>,
    ) {
        for frame in self.frames.iter_mut().rev() {
            if let Kind::Table { aligns, .. } = &mut frame.kind {
                for (i, a) in cell_aligns.iter().enumerate() {
                    let Some(a) = a else { continue };
                    if aligns.len() <= i {
                        aligns.resize(i + 1, Align::None);
                    }
                    if aligns[i] == Align::None {
                        aligns[i] = *a;
                    }
                }
                break;
            }
        }
        stray.into_iter().for_each(|b| self.deliver(b));
        if cells.is_empty() {
            return;
        }
        match &mut self.top().kind {
            Kind::Section { rows, .. } => rows.push((head, cells)),
            _ => self.add_row(head, cells),
        }
    }

    fn add_row(&mut self, is_head: bool, row: Row<'a>) {
        match &mut self.top().kind {
            Kind::Table { head, body, .. } if is_head && body.is_empty() => head.push(row),
            Kind::Table { body, .. } => body.push(row),
            // A row outside of any table: keep its text.
            _ => row.into_iter().flat_map(|c| c.blocks).for_each(|b| self.deliver(b)),
        }
    }

    fn finish_paragraph(&mut self, mut inlines: Vec<Inline<'a>>, offset: usize) {
        trim(&mut inlines);
        if inlines.is_empty() {
            return;
        }
        if let [Inline::Text(t)] = &inlines[..] {
            let special = match t.trim() {
                t if t.eq_ignore_ascii_case("[toc]") => Some(BlockKind::Toc),
                "\\newpage" | "\\pagebreak" | "\\clearpage" => Some(BlockKind::PageBreak),
                _ => None,
            };
            if let Some(kind) = special {
                return self.push_block(kind, offset);
            }
        }
        let only_math = inlines.iter().any(|i| matches!(i, Inline::Math { display: true, .. }))
            && inlines.iter().all(|i| match i {
                Inline::Math { display, .. } => *display,
                Inline::SoftBreak | Inline::LineBreak => true,
                Inline::Text(t) => t.trim().is_empty(),
                _ => false,
            });
        if only_math {
            for i in inlines {
                if let Inline::Math { tex, .. } = i {
                    self.push_block(BlockKind::Math(tex), offset);
                }
            }
        } else {
            self.push_block(BlockKind::Paragraph(inlines), offset);
        }
    }

    fn finish_capture(&mut self, capture: Capture<'a>, text: String, offset: usize) {
        match capture {
            Capture::Image { dest, title } => {
                let (alt, width, height) = split_size(text);
                let image = Image { dest, title, alt, width, height, zoom: None };
                self.top().inlines.push(Inline::Image(image));
            }
            Capture::Code => {
                if !text.trim().is_empty() {
                    self.top().inlines.push(Inline::Code(Cow::Owned(text)));
                }
            }
            Capture::Pre(lang) => {
                let text = text.strip_prefix('\n').unwrap_or(&text).trim_end().to_owned();
                // `<pre>` may have been opened inside a paragraph.
                self.close_inline();
                self.push_code(Cow::Owned(lang), text, offset);
            }
            Capture::Media { dest } => {
                if !dest.is_empty() {
                    let name = dest.rsplit(['/', '\\']).next().unwrap_or(&dest).to_owned();
                    let content =
                        vec![Inline::Text(Cow::Owned(if name.is_empty() { dest.clone() } else { name }))];
                    self.top().inlines.push(Inline::Link {
                        dest: Cow::Owned(dest),
                        title: Cow::Borrowed(""),
                        content,
                    });
                }
            }
        }
    }

    /// A plain-text caption becomes the title of the image it belongs to.
    fn finish_figure(&mut self, mut blocks: Vec<Block<'a>>, caption: Option<Vec<Inline<'a>>>, offset: usize) {
        if let Some(caption) = caption.filter(|c| !c.is_empty()) {
            let plain = caption.iter().all(|i| matches!(i, Inline::Text(_) | Inline::SoftBreak));
            match &mut blocks[..] {
                [Block { kind: BlockKind::Paragraph(p), .. }] if plain => match &mut p[..] {
                    [Inline::Image(image)] => image.title = Cow::Owned(plain_text(&caption)),
                    _ => {
                        blocks.push(Block { kind: BlockKind::Paragraph(caption), offset: self.base + offset })
                    }
                },
                _ => blocks.push(Block { kind: BlockKind::Paragraph(caption), offset: self.base + offset }),
            }
        }
        if !blocks.is_empty() {
            self.push_block(BlockKind::Aligned { align: Align::Center, blocks }, offset);
        }
    }
}

fn or_empty_paragraph(mut blocks: Vec<Block<'_>>, offset: usize) -> Vec<Block<'_>> {
    if blocks.is_empty() {
        blocks.push(Block { kind: BlockKind::Paragraph(Vec::new()), offset });
    }
    blocks
}

fn is_inline(tag: TagEnd) -> bool {
    matches!(
        tag,
        TagEnd::Emphasis
            | TagEnd::Strong
            | TagEnd::Strikethrough
            | TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::Link
            | TagEnd::Image
    )
}

fn into_str(s: CowStr<'_>) -> Str<'_> {
    match s {
        CowStr::Borrowed(s) => Cow::Borrowed(s),
        other => Cow::Owned(other.into_string()),
    }
}

/// Append `text`, which came from `range`, to `buffer`. As long as everything is
/// one contiguous slice of the source, nothing is copied.
fn append<'a>(buffer: &mut Str<'a>, src: &'a str, at: &mut Range<usize>, text: Str<'a>, range: Range<usize>) {
    if buffer.is_empty() {
        *at = range;
        *buffer = text;
        return;
    }
    let contiguous = matches!((&*buffer, &text), (Cow::Borrowed(a), Cow::Borrowed(b))
        if at.end == range.start && a.len() == at.len() && b.len() == range.len());
    if contiguous {
        at.end = range.end;
        *buffer = Cow::Borrowed(&src[at.clone()]);
    } else {
        buffer.to_mut().push_str(&text);
    }
}

/// First word of the info string; `{.python}` and `python{1,3}` occur, too.
fn language(info: Str<'_>) -> Str<'_> {
    fn pick(s: &str) -> &str {
        let s = s.trim_start().trim_start_matches(['{', '.']);
        s.split([' ', '\t', ',', '{', '}']).next().unwrap_or("")
    }
    match info {
        Cow::Borrowed(s) => Cow::Borrowed(pick(s)),
        Cow::Owned(s) => Cow::Owned(pick(&s).to_owned()),
    }
}

/// `alt|300` and `alt|300x200` give an image size, as in Obsidian.
fn split_size(alt: String) -> (String, Option<Length>, Option<Length>) {
    let parsed = alt.rsplit_once('|').and_then(|(text, size)| {
        let number = |s: &str| {
            (!s.is_empty() && s.len() < 6 && s.bytes().all(|b| b.is_ascii_digit()))
                .then(|| s.parse().ok().map(Length::Pixels))
                .flatten()
        };
        let (w, h) = match size.split_once('x') {
            Some((w, h)) => (number(w)?, Some(number(h)?)),
            None => (number(size)?, None),
        };
        Some((text.to_owned(), Some(w), h))
    });
    parsed.unwrap_or((alt, None, None))
}

/// Remove leading and trailing blank text and breaks.
pub(super) fn trim(inlines: &mut Vec<Inline<'_>>) {
    fn blank(i: &Inline<'_>) -> bool {
        match i {
            Inline::SoftBreak | Inline::LineBreak => true,
            Inline::Text(t) => t.bytes().all(|b| b.is_ascii_whitespace()),
            _ => false,
        }
    }
    let ascii_space = |c: char| c.is_ascii_whitespace();
    while inlines.last().is_some_and(blank) {
        inlines.pop();
    }
    let lead = inlines.iter().take_while(|i| blank(i)).count();
    inlines.drain(..lead);
    if let Some(Inline::Text(t)) = inlines.last_mut() {
        shrink(t, |s| s.trim_end_matches(ascii_space));
    }
    if let Some(Inline::Text(t)) = inlines.first_mut() {
        shrink(t, |s| s.trim_start_matches(ascii_space));
    }
}

fn shrink(text: &mut Str<'_>, f: impl Fn(&str) -> &str) {
    match text {
        Cow::Borrowed(s) => *s = f(s),
        Cow::Owned(s) => {
            let t = f(s);
            if t.len() != s.len() {
                *s = t.to_owned();
            }
        }
    }
}
