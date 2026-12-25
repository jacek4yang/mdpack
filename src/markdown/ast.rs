//! Document tree shared by the DOCX modules.
//!
//! The parser is meant to yield one top-level [`Block`] at a time, so only the
//! block being written is held in memory.

use std::borrow::Cow;

pub type Str<'a> = Cow<'a, str>;

#[derive(Debug, Clone, PartialEq)]
pub struct Block<'a> {
    pub kind: BlockKind<'a>,
    /// Byte offset in the parsed text, for warnings.
    pub offset: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BlockKind<'a> {
    Heading {
        level: u8,
        content: Vec<Inline<'a>>,
        slug: String,
    },
    Paragraph(Vec<Inline<'a>>),
    Quote {
        alert: Option<Alert>,
        blocks: Vec<Block<'a>>,
    },
    List(List<'a>),
    Code {
        lang: Str<'a>,
        text: String,
    },
    /// A display equation standing on its own.
    Math(Str<'a>),
    Table(Table<'a>),
    /// Content of `<div align="…">`, `<center>` and similar wrappers.
    Aligned {
        align: Align,
        blocks: Vec<Block<'a>>,
    },
    FootnoteDefinition {
        label: Str<'a>,
        blocks: Vec<Block<'a>>,
    },
    Rule,
    PageBreak,
    /// Typora's `[TOC]`.
    Toc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alert {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub struct List<'a> {
    /// First number of an ordered list; `None` for bullets.
    pub start: Option<u64>,
    pub tight: bool,
    pub items: Vec<ListItem<'a>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListItem<'a> {
    /// `Some(checked)` for task list items.
    pub task: Option<bool>,
    pub blocks: Vec<Block<'a>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Table<'a> {
    pub aligns: Vec<Align>,
    pub head: Vec<Row<'a>>,
    pub body: Vec<Row<'a>>,
}

pub type Row<'a> = Vec<Cell<'a>>;

/// Cells hold blocks because HTML tables may contain lists or code.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell<'a> {
    pub blocks: Vec<Block<'a>>,
    pub col_span: u32,
    pub row_span: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Inline<'a> {
    Text(Str<'a>),
    Code(Str<'a>),
    Math { tex: Str<'a>, display: bool },
    Styled { style: InlineStyle, content: Vec<Inline<'a>> },
    Link { dest: Str<'a>, title: Str<'a>, content: Vec<Inline<'a>> },
    Image(Image<'a>),
    FootnoteReference(Str<'a>),
    SoftBreak,
    LineBreak,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineStyle {
    Strong,
    Emphasis,
    Strikethrough,
    Underline,
    Superscript,
    Subscript,
    Mark,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Image<'a> {
    pub dest: Str<'a>,
    pub title: Str<'a>,
    pub alt: String,
    pub width: Option<Length>,
    pub height: Option<Length>,
    /// Typora's `style="zoom:50%"`, as a factor.
    pub zoom: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Length {
    /// CSS pixels, 96 per inch.
    Pixels(f32),
    /// Fraction of the text width.
    Relative(f32),
}
