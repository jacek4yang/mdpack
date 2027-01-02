//! Document style. Every value has a default; a TOML file may override any of them.

use serde::Deserialize;
use std::path::{Path, PathBuf};

use crate::{Error, Result};

/// The defaults as a commented TOML file, printed by `mdpack docx --print-config`.
pub const DEFAULT_TOML: &str = include_str!("default-config.toml");

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub lang: Lang,
    pub syntax: Syntax,
    pub page: Page,
    pub font: Fonts,
    pub size: Sizes,
    pub paragraph: Paragraph,
    pub heading: Heading,
    pub toc: Toc,
    pub table: TableStyle,
    pub code: Code,
    pub figure: Figure,
    pub footnote: Footnote,
    pub math: Math,
    pub diagram: Diagram,
    pub color: Colors,
    /// Resolved from `lang` and the document: labels are Chinese.
    #[serde(skip)]
    pub zh: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Auto,
    Zh,
    En,
}

/// Typora's optional Markdown extensions.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Syntax {
    /// `==marked==`
    pub highlight: bool,
    /// `x^2^`
    pub superscript: bool,
    /// `H~2~O`; a single `~` is strikethrough otherwise, as on GitHub.
    pub subscript: bool,
    /// `:smile:`
    pub emoji: bool,
    /// `$ x $` with inner spaces, Typora's "compatible mode".
    pub loose_math: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Page {
    pub size: PaperSize,
    pub landscape: bool,
    /// Millimetres.
    pub margin_top: f32,
    pub margin_bottom: f32,
    pub margin_left: f32,
    pub margin_right: f32,
    /// Templates: `{title}`, `{author}`, `{date}`, `{page}`, `{pages}`. Empty for none.
    pub header: String,
    pub footer: String,
    /// Number the pages up to the end of the table of contents i, ii, iii and
    /// start the text again at 1.
    pub roman_front_matter: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum PaperSize {
    A3,
    A4,
    A5,
    B5,
    Letter,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Fonts {
    /// Chinese body text.
    pub body: String,
    /// Chinese headings, bold text and table heads.
    pub heading: String,
    /// Chinese emphasis and quotations.
    pub emphasis: String,
    pub latin: String,
    pub mono: String,
    pub math: String,
    /// Embed entire faces in editable DOCX files, only when requested.
    pub embed: bool,
    /// Resolved by the caller, never accepted from a portable source snapshot.
    #[serde(skip)]
    pub paths: Vec<PathBuf>,
    #[serde(skip)]
    pub project_only: bool,
}

/// A font size in points; accepts a number or a Chinese size name such as `"小四"`.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(try_from = "SizeInput")]
pub struct Size(pub f32);

#[derive(Deserialize)]
#[serde(untagged)]
enum SizeInput {
    Points(f32),
    Name(String),
}

impl TryFrom<SizeInput> for Size {
    type Error = String;

    fn try_from(v: SizeInput) -> std::result::Result<Self, String> {
        #[rustfmt::skip]
        const NAMES: [(&str, f32); 16] = [
            ("初号", 42.0), ("小初", 36.0), ("一号", 26.0), ("小一", 24.0), ("二号", 22.0), ("小二", 18.0),
            ("三号", 16.0), ("小三", 15.0), ("四号", 14.0), ("小四", 12.0), ("五号", 10.5), ("小五", 9.0),
            ("六号", 7.5), ("小六", 6.5), ("七号", 5.5), ("八号", 5.0),
        ];
        let points = match v {
            SizeInput::Points(p) => p,
            SizeInput::Name(n) => {
                NAMES.iter().find(|(name, _)| *name == n).ok_or(format!("unknown font size {n:?}"))?.1
            }
        };
        if (4.0..=96.0).contains(&points) {
            Ok(Self(points))
        } else {
            Err(format!("font size {points} is outside 4 to 96 points"))
        }
    }
}

impl Size {
    /// `w:sz` counts half points.
    pub fn half_points(self) -> i32 {
        (self.0 * 2.0).round() as i32
    }

    pub fn twips(self) -> i32 {
        (self.0 * 20.0).round() as i32
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sizes {
    pub body: Size,
    pub title: Size,
    pub h1: Size,
    pub h2: Size,
    pub h3: Size,
    pub h4: Size,
    pub h5: Size,
    pub h6: Size,
    pub quote: Size,
    pub code: Size,
    pub table: Size,
    pub caption: Size,
    pub footnote: Size,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Paragraph {
    /// Multiple of the font's natural line height.
    pub line_spacing: f32,
    /// Points; a line height such as 20 instead of `line_spacing`. 0 for none.
    /// How it applies is `line_rule`.
    pub line_height: f32,
    /// `at-least` (the default): lines with taller inline formulas grow.
    /// `exact` (固定值): every line is exactly `line_height`; taller content is
    /// clipped, which `mdpack check` reports.
    pub line_rule: LineRule,
    /// In characters.
    pub first_line_indent: f32,
    /// Points.
    pub space_after: f32,
    pub justify: bool,
    pub soft_break: SoftBreak,
}

/// How `paragraph.line_height` applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LineRule {
    #[default]
    AtLeast,
    Exact,
}

impl LineRule {
    /// The `w:lineRule` value.
    pub fn word(self) -> &'static str {
        match self {
            LineRule::AtLeast => "atLeast",
            LineRule::Exact => "exact",
        }
    }
}

/// What a single line break inside a paragraph becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SoftBreak {
    /// Nothing next to Chinese, a space between Latin words.
    #[default]
    Auto,
    Space,
    /// A visible line break, as in Typora's editor.
    Line,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Heading {
    /// Set a leading, unique `# Heading` as document title and move the others up a level.
    pub title_from_h1: bool,
    pub numbering: HeadingNumbering,
    /// Centre first-level headings, as customary for thesis chapters.
    pub center_h1: bool,
    /// Start every first-level heading on a new page.
    pub break_before_h1: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HeadingNumbering {
    #[default]
    None,
    /// 1, 1.1, 1.1.1
    Decimal,
    /// 一、 （一） 1. （1）
    Chinese,
    /// 第1章, 1.1, 1.1.1 (Chapter 1, 1.1, 1.1.1 in English documents)
    Chapter,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Toc {
    /// Insert a table of contents even without `[TOC]` in the document.
    pub enabled: bool,
    pub depth: u8,
    /// Give the table of contents pages of its own.
    pub new_page: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TableStyle {
    pub width: TableWidth,
    /// Alignment of columns that do not specify one.
    pub align: TableAlign,
    /// Rule weights in points.
    pub top_rule: f32,
    pub header_rule: f32,
    pub bottom_rule: f32,
    /// Tables with at most this many rows are kept on one page.
    pub keep_rows: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TableWidth {
    /// As wide as the content needs, up to the full text width.
    #[default]
    Auto,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TableAlign {
    #[default]
    Left,
    Center,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Code {
    /// Bold keywords and grey comments.
    pub highlight: bool,
    /// Code blocks with at most this many lines are kept on one page.
    pub keep_lines: usize,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Figure {
    /// Limits as a fraction of the text area.
    pub max_width: f32,
    pub max_height: f32,
    /// Assumed resolution of images that do not state one.
    pub dpi: f32,
    /// Number captions ("图 1", "Figure 1").
    pub numbering: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Footnote {
    pub marks: FootnoteMarks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FootnoteMarks {
    #[default]
    Decimal,
    /// ① ② ③, restarting on every page.
    Circled,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Math {
    /// Also read `\(…\)` and `\[…\]` as math.
    pub tex_delimiters: bool,
    pub numbering: EquationNumbering,
    /// Macros of the LaTeX `physics` package (`\dv`, `\qty`, `\ket` …).
    pub physics: bool,
}

/// Which display equations get a number without `\tag`; the choices are Typora's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EquationNumbering {
    #[default]
    None,
    /// `equation`, `align`, `gather` … but not their starred forms.
    Ams,
    All,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Diagram {
    /// Render `mermaid`, `flow` and `sequence` blocks; otherwise they stay code.
    pub enabled: bool,
}

/// `RRGGBB`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Color(String);

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(s: String) -> std::result::Result<Self, String> {
        let hex = s.strip_prefix('#').unwrap_or(&s);
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            Ok(Self(hex.to_ascii_uppercase()))
        } else {
            Err(format!("{s:?} is not a colour like \"#404040\""))
        }
    }
}

impl std::fmt::Display for Color {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Colors {
    pub text: Color,
    pub heading: Color,
    /// Captions of code, comments, header and footer.
    pub muted: Color,
    pub link: Color,
    /// Quotation bars, horizontal rules, code borders.
    pub rule: Color,
    pub code_background: Color,
    pub code_keyword: Color,
    pub code_string: Color,
    pub code_number: Color,
    pub code_comment: Color,
}

impl Default for Syntax {
    fn default() -> Self {
        Self { highlight: true, superscript: true, subscript: true, emoji: true, loose_math: true }
    }
}

impl Default for Diagram {
    fn default() -> Self {
        Self { enabled: true }
    }
}

impl Default for Page {
    fn default() -> Self {
        Self {
            size: PaperSize::A4,
            landscape: false,
            margin_top: 25.4,
            margin_bottom: 25.4,
            margin_left: 24.5,
            margin_right: 24.5,
            header: String::new(),
            footer: "{page}".into(),
            roman_front_matter: false,
        }
    }
}

impl Default for Fonts {
    fn default() -> Self {
        Self {
            body: "宋体".into(),
            heading: "黑体".into(),
            emphasis: "楷体".into(),
            latin: "Times New Roman".into(),
            mono: "Consolas".into(),
            math: "Cambria Math".into(),
            embed: false,
            paths: Vec::new(),
            project_only: false,
        }
    }
}

impl Default for Sizes {
    fn default() -> Self {
        Self {
            body: Size(12.0),
            title: Size(22.0),
            h1: Size(16.0),
            h2: Size(14.0),
            h3: Size(13.0),
            h4: Size(12.0),
            h5: Size(12.0),
            h6: Size(12.0),
            quote: Size(12.0),
            code: Size(9.5),
            table: Size(10.5),
            caption: Size(10.5),
            footnote: Size(9.0),
        }
    }
}

impl Default for Paragraph {
    fn default() -> Self {
        Self {
            line_spacing: 1.5,
            line_height: 0.0,
            line_rule: LineRule::AtLeast,
            first_line_indent: 2.0,
            space_after: 0.0,
            justify: true,
            soft_break: SoftBreak::Auto,
        }
    }
}

impl Default for Heading {
    fn default() -> Self {
        Self {
            title_from_h1: true,
            numbering: HeadingNumbering::None,
            center_h1: false,
            break_before_h1: false,
        }
    }
}

impl Default for Toc {
    fn default() -> Self {
        Self { enabled: false, depth: 3, new_page: false }
    }
}

impl Default for TableStyle {
    fn default() -> Self {
        Self {
            width: TableWidth::Auto,
            align: TableAlign::Left,
            top_rule: 1.5,
            header_rule: 0.75,
            bottom_rule: 1.5,
            keep_rows: 4,
        }
    }
}

impl Default for Code {
    fn default() -> Self {
        Self { highlight: true, keep_lines: 12 }
    }
}

impl Default for Figure {
    fn default() -> Self {
        Self { max_width: 0.9, max_height: 0.4, dpi: 96.0, numbering: true }
    }
}

impl Default for Colors {
    fn default() -> Self {
        let c = |s: &str| Color(s.into());
        Self {
            text: c("000000"),
            heading: c("000000"),
            muted: c("595959"),
            link: c("000000"),
            rule: c("BFBFBF"),
            code_background: c("F7F7F7"),
            code_keyword: c("000000"),
            code_string: c("404040"),
            code_number: c("000000"),
            code_comment: c("707070"),
        }
    }
}

impl Config {
    pub fn parse(toml: &str) -> std::result::Result<Self, String> {
        let config: Self = toml::from_str(toml).map_err(|e| e.to_string())?;
        config.validate()?;
        Ok(config)
    }

    /// A configuration from an already parsed TOML table (project builds
    /// merge template and project tables before parsing).
    pub fn from_table(table: toml::Table) -> std::result::Result<Self, String> {
        let config: Self =
            toml::Value::Table(table).try_into().map_err(|e: toml::de::Error| e.to_string())?;
        config.validate()?;
        Ok(config)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| Error::at(path, e))?;
        Self::parse(&text).map_err(|e| Error::at(path, e))
    }

    pub(crate) fn user_dir() -> Option<PathBuf> {
        let user = if cfg!(windows) {
            std::env::var_os("APPDATA").map(PathBuf::from)
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")))
        };
        user.map(|u| u.join("mdpack"))
    }

    /// `mdpack.toml` next to the document, else the user-wide configuration.
    pub fn discover(md_dir: &Path) -> Option<PathBuf> {
        [Some(md_dir.join("mdpack.toml")), Self::user_dir().map(|u| u.join("config.toml"))]
            .into_iter()
            .flatten()
            .find(|p| p.is_file())
    }

    fn validate(&self) -> std::result::Result<(), String> {
        let within = |name: &str, v: f32, lo: f32, hi: f32| {
            if (lo..=hi).contains(&v) { Ok(()) } else { Err(format!("{name} = {v} is outside {lo} to {hi}")) }
        };
        let p = &self.page;
        for (name, v) in [
            ("page.margin_top", p.margin_top),
            ("page.margin_bottom", p.margin_bottom),
            ("page.margin_left", p.margin_left),
            ("page.margin_right", p.margin_right),
        ] {
            within(name, v, 0.0, 100.0)?;
        }
        within("paragraph.line_spacing", self.paragraph.line_spacing, 0.8, 4.0)?;
        if self.paragraph.line_height != 0.0 {
            within("paragraph.line_height", self.paragraph.line_height, 6.0, 72.0)?;
        }
        within("paragraph.first_line_indent", self.paragraph.first_line_indent, 0.0, 10.0)?;
        within("paragraph.space_after", self.paragraph.space_after, 0.0, 72.0)?;
        within("figure.max_width", self.figure.max_width, 0.05, 1.0)?;
        within("figure.max_height", self.figure.max_height, 0.05, 1.0)?;
        within("figure.dpi", self.figure.dpi, 36.0, 2400.0)?;
        for (name, v) in [
            ("table.top_rule", self.table.top_rule),
            ("table.header_rule", self.table.header_rule),
            ("table.bottom_rule", self.table.bottom_rule),
        ] {
            within(name, v, 0.0, 6.0)?;
        }
        if !(1..=6).contains(&self.toc.depth) {
            return Err("toc.depth must be 1 to 6".into());
        }
        if self.text_width() < 2000 || self.text_height() < 2000 {
            return Err("the margins leave too little room for text".into());
        }
        for (name, font) in [
            ("body", &self.font.body),
            ("heading", &self.font.heading),
            ("emphasis", &self.font.emphasis),
            ("latin", &self.font.latin),
            ("mono", &self.font.mono),
            ("math", &self.font.math),
        ] {
            if font.trim().is_empty() || font.contains(',') {
                return Err(format!("font.{name} must name exactly one font"));
            }
        }
        Ok(())
    }

    /// Paper size in twips, orientation applied.
    pub fn paper(&self) -> (i32, i32) {
        let (w, h) = match self.page.size {
            PaperSize::A3 => (16838, 23811),
            PaperSize::A4 => (11906, 16838),
            PaperSize::A5 => (8391, 11906),
            PaperSize::B5 => (9979, 14175),
            PaperSize::Letter => (12240, 15840),
        };
        if self.page.landscape { (h, w) } else { (w, h) }
    }

    /// Width between the margins in twips.
    pub fn text_width(&self) -> i32 {
        self.paper().0 - mm(self.page.margin_left) - mm(self.page.margin_right)
    }

    pub fn text_height(&self) -> i32 {
        self.paper().1 - mm(self.page.margin_top) - mm(self.page.margin_bottom)
    }

    pub fn label(&self, label: Label) -> &'static str {
        let (zh, en) = match label {
            Label::Figure => ("图", "Figure"),
            Label::Table => ("表", "Table"),
            Label::Contents => ("目　录", "Contents"),
            Label::Abstract => ("摘　要", "Abstract"),
            Label::Keywords => ("关键词", "Keywords"),
            Label::Note => ("注", "Note"),
            Label::Tip => ("提示", "Tip"),
            Label::Important => ("重要", "Important"),
            Label::Warning => ("警告", "Warning"),
            Label::Caution => ("注意", "Caution"),
            Label::MissingImage => ("图片缺失", "Missing image"),
            Label::RemoteImage => ("网络图片", "Remote image"),
        };
        if self.zh { zh } else { en }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    Figure,
    Table,
    Contents,
    Abstract,
    Keywords,
    Note,
    Tip,
    Important,
    Warning,
    Caution,
    MissingImage,
    RemoteImage,
}

/// Millimetres to twips.
pub fn mm(v: f32) -> i32 {
    (v * 1440.0 / 25.4).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printed_defaults_are_the_real_defaults() {
        assert_eq!(Config::parse(DEFAULT_TOML).unwrap(), Config::default());
    }

    #[test]
    fn sizes_accept_chinese_names() {
        let c = Config::parse("[size]\nbody = \"小四\"\nh1 = 16").unwrap();
        assert_eq!((c.size.body, c.size.h1), (Size(12.0), Size(16.0)));
        assert_eq!(c.size.body.half_points(), 24);
    }

    #[test]
    fn mistakes_are_reported() {
        for bad in [
            "[size]\nbody = \"大号\"",
            "[size]\nbody = 400",
            "[color]\ntext = \"red\"",
            "[page]\nmargin = 3",
            "[page]\nmargin_left = 99\nmargin_right = 99",
            "[font]\nbody = \"a, b\"",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }
}
