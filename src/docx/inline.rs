//! Inline content: text, links, pictures, inline equations and footnote marks.

use std::fmt::Write;

use super::body::{Body, Context, Part, note_mark};
use super::drawing::Drawing;
use super::equation;
use super::package::{Media, Relations, uri};
use super::runs;
use super::xml::{Face, RunFormat, escaped, field, style, text_element};
use crate::assets::Target;
use crate::config::{Label, SoftBreak};
use crate::markdown::ast::{Image, Inline, InlineStyle, Length};
use crate::picture::{self, Picture};
use crate::text::{has_cjk, is_cjk, is_cjk_punctuation};

/// The runs of one paragraph while they are being written.
#[derive(Debug, Default)]
pub(super) struct Line {
    pub xml: String,
    pub face: Face,
    /// The paragraph contains Chinese.
    pub cjk: bool,
    /// Last character written; stands in for equations and pictures as `x`.
    pub last: Option<char>,
    /// A soft line break waits for the character after it.
    soft_break: bool,
    /// Length of the current and the longest piece of text without a break opportunity.
    token: usize,
    pub longest_token: usize,
}

impl Line {
    pub fn new(face: Face, cjk: bool) -> Self {
        Self { face, cjk, ..Self::default() }
    }

    fn track(&mut self, text: &str) {
        for c in text.chars() {
            if c.is_whitespace() || c == '-' || is_cjk(c) || is_cjk_punctuation(c) {
                self.token = 0;
            } else {
                self.token += 1;
                self.longest_token = self.longest_token.max(self.token);
            }
        }
        self.last = text.chars().next_back().or(self.last);
    }

    /// An object that behaves like a Latin word.
    fn track_object(&mut self) {
        self.last = Some('x');
        self.token = 0;
    }
}

fn joins_without_space(c: char) -> bool {
    is_cjk(c) || is_cjk_punctuation(c)
}

/// The visible text of inline content.
pub(super) fn plain_text(inlines: &[Inline<'_>]) -> String {
    fn collect(inlines: &[Inline<'_>], out: &mut String) {
        for i in inlines {
            match i {
                Inline::Text(t) | Inline::Code(t) => out.push_str(t),
                Inline::Math { tex, .. } => out.push_str(tex),
                Inline::Styled { content, .. } | Inline::Link { content, .. } => collect(content, out),
                Inline::Image(image) => out.push_str(&image.alt),
                Inline::FootnoteReference(_) => {}
                Inline::SoftBreak | Inline::LineBreak => {
                    if !out.ends_with(joins_without_space) {
                        out.push(' ');
                    }
                }
            }
        }
    }
    let mut out = String::new();
    collect(inlines, &mut out);
    out
}

pub(super) fn contains_cjk(inlines: &[Inline<'_>]) -> bool {
    inlines.iter().any(|i| match i {
        Inline::Text(t) => has_cjk(t),
        Inline::Styled { content, .. } | Inline::Link { content, .. } => contains_cjk(content),
        _ => false,
    })
}

impl Body<'_> {
    pub(super) fn text(&mut self, line: &mut Line, text: &str, format: RunFormat) {
        let Some(first) = text.chars().next() else { return };
        if self.resolve_soft_break(line, Some(first), format) {
            let joined = format!(" {text}");
            runs::write_text(&mut line.xml, &joined, format, line.face, line.cjk, self.env.cfg);
            line.token = 0;
        } else {
            runs::write_text(&mut line.xml, text, format, line.face, line.cjk, self.env.cfg);
        }
        line.track(text);
    }

    /// Decides what a pending soft break becomes. Returns true if a space is due.
    fn resolve_soft_break(&self, line: &mut Line, next: Option<char>, format: RunFormat) -> bool {
        if !std::mem::take(&mut line.soft_break) {
            return false;
        }
        let Some(last) = line.last else { return false };
        match self.env.cfg.paragraph.soft_break {
            SoftBreak::Line => {
                self.line_break(line, format);
                false
            }
            SoftBreak::Space => !last.is_whitespace(),
            // Word adds the quarter-em gap between Chinese and Latin by itself.
            SoftBreak::Auto => {
                !last.is_whitespace() && !joins_without_space(last) && !next.is_some_and(joins_without_space)
            }
        }
    }

    fn line_break(&self, line: &mut Line, _format: RunFormat) {
        line.xml.push_str("<w:r><w:br/></w:r>");
        line.last = Some(' ');
        line.token = 0;
    }

    /// A pending soft break in front of something that is not text.
    fn before_object(&mut self, line: &mut Line, format: RunFormat) {
        if self.resolve_soft_break(line, None, format) {
            runs::write_text(&mut line.xml, " ", format, line.face, line.cjk, self.env.cfg);
        }
    }

    pub(super) fn inlines(
        &mut self,
        line: &mut Line,
        inlines: &[Inline<'_>],
        format: RunFormat,
        ctx: Context,
    ) {
        for inline in inlines {
            match inline {
                Inline::Text(t) => self.text(line, t, format),
                Inline::Code(t) => self.text(line, t, RunFormat { mono: true, ..format }),
                Inline::Math { tex, .. } => {
                    self.before_object(line, format);
                    let math = self.convert_math(tex, false);
                    equation::write_inline(&mut line.xml, &math);
                    line.track_object();
                }
                Inline::Styled { style, content } => {
                    let mut f = format;
                    match style {
                        InlineStyle::Strong => f.bold = true,
                        InlineStyle::Emphasis => f.italic = true,
                        InlineStyle::Strikethrough => f.strike = true,
                        InlineStyle::Underline => f.underline = true,
                        InlineStyle::Superscript => (f.superscript, f.subscript) = (true, false),
                        InlineStyle::Subscript => (f.superscript, f.subscript) = (false, true),
                        InlineStyle::Mark => f.mark = true,
                    }
                    self.inlines(line, content, f, ctx);
                }
                Inline::Link { dest, title, content } => self.link(line, dest, title, content, format, ctx),
                Inline::Image(image) => {
                    self.before_object(line, format);
                    self.image(line, image, format, ctx);
                }
                Inline::FootnoteReference(label) => {
                    line.soft_break = false;
                    self.footnote_reference(line, label);
                }
                Inline::SoftBreak => line.soft_break = true,
                Inline::LineBreak => {
                    line.soft_break = false;
                    self.line_break(line, format);
                }
            }
        }
    }

    pub(super) fn relations(&mut self) -> &mut Relations {
        match self.part {
            Part::Document => &mut self.parts.document_relations,
            Part::Footnotes => &mut self.parts.footnote_relations,
        }
    }

    fn link(
        &mut self,
        line: &mut Line,
        dest: &str,
        title: &str,
        content: &[Inline<'_>],
        format: RunFormat,
        ctx: Context,
    ) {
        if let Some(spec) = dest.strip_prefix("mdpack:") {
            return self.field_link(line, spec, content, format, ctx);
        }
        let attributes = if format.link || dest.trim().is_empty() {
            None // hyperlinks do not nest
        } else if let Some(fragment) = dest.strip_prefix('#') {
            let bookmark = self.bookmark_for(fragment);
            if bookmark.is_none() && !fragment.is_empty() {
                self.warn(format!("link target #{fragment} does not exist, kept as plain text"));
            }
            bookmark.map(|b| format!("w:anchor=\"{b}\""))
        } else {
            let url = self.link_target(dest);
            Some(format!("r:id=\"{}\"", self.relations().hyperlink(&url)))
        };
        let Some(attributes) = attributes else {
            return self.inlines(line, content, format, ctx);
        };
        self.before_object(line, format);
        let _ = write!(line.xml, "<w:hyperlink {attributes}");
        if !title.is_empty() {
            let _ = write!(line.xml, " w:tooltip=\"{}\"", escaped(title));
        }
        line.xml.push_str(" w:history=\"1\">");
        let start = line.xml.len();
        self.inlines(line, content, RunFormat { link: true, ..format }, ctx);
        if line.xml.len() == start {
            self.text(line, dest, RunFormat { link: true, ..format });
        }
        line.xml.push_str("</w:hyperlink>");
    }

    /// Cross-references resolved by a project build, written as Markdown links
    /// with the reserved `mdpack:` scheme:
    ///
    /// * `mdpack:mark:NAME` wraps the text in a bookmark;
    /// * `mdpack:ref:NAME` is a `REF NAME \h` field whose cached result is the text;
    /// * `mdpack:seq:LABEL:NAME` is a caption number: the text, its last
    ///   number as a `SEQ LABEL` field inside a bookmark.
    fn field_link(
        &mut self,
        line: &mut Line,
        spec: &str,
        content: &[Inline<'_>],
        format: RunFormat,
        ctx: Context,
    ) {
        let text = crate::markdown::parse::plain_text(content);
        let mut parts = spec.split(':');
        let kind = parts.next().unwrap_or_default();
        let ok = |n: &str| {
            !n.is_empty() && n.len() <= 40 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        };
        match (kind, parts.next(), parts.next()) {
            ("mark", Some(name), None) if ok(name) => {
                self.before_object(line, format);
                let id = self.next_id();
                let _ = write!(line.xml, "<w:bookmarkStart w:id=\"{id}\" w:name=\"{name}\"/>");
                self.inlines(line, content, format, ctx);
                let _ = write!(line.xml, "<w:bookmarkEnd w:id=\"{id}\"/>");
            }
            ("link", Some(name), None) if ok(name) => {
                self.before_object(line, format);
                let _ = write!(line.xml, "<w:hyperlink w:anchor=\"{name}\" w:history=\"1\">");
                self.inlines(line, content, RunFormat { link: true, ..format }, ctx);
                line.xml.push_str("</w:hyperlink>");
            }
            ("ref", Some(name), None) if ok(name) => {
                self.before_object(line, format);
                let mut props = String::new();
                runs::write_props(&mut props, format, line.face, self.env.cfg);
                field(&mut line.xml, &format!("REF {name} \\h"), &text, &props);
                line.track(&text);
            }
            ("seq", Some(label), Some(name))
                if ok(name) && !label.is_empty() && !label.contains(['"', '\\']) =>
            {
                self.before_object(line, format);
                let id = self.next_id();
                // "图 2-1": everything before the last number is plain text. The
                // bookmark holds the number only, so that a REF field to it shows
                // the same text as the reference in the source ("图 [1]").
                let cut = text
                    .rfind(|c: char| !c.is_ascii_digit())
                    .map_or(0, |i| i + text[i..].chars().next().map_or(1, char::len_utf8));
                let (prefix, number) = text.split_at(cut);
                if !prefix.is_empty() {
                    self.text(line, prefix, format);
                }
                let _ = write!(line.xml, "<w:bookmarkStart w:id=\"{id}\" w:name=\"{name}\"/>");
                if !number.is_empty() {
                    let mut props = String::new();
                    runs::write_props(&mut props, format, line.face, self.env.cfg);
                    let reset = if prefix.contains(['-', '.']) { " \\s 1" } else { "" };
                    field(&mut line.xml, &format!("SEQ {label} \\* ARABIC{reset}"), number, &props);
                    line.track(number);
                }
                let _ = write!(line.xml, "<w:bookmarkEnd w:id=\"{id}\"/>");
            }
            _ => {
                self.warn(format!("unknown cross-reference link mdpack:{spec}, kept as text"));
                self.inlines(line, content, format, ctx);
            }
        }
    }

    fn link_target(&mut self, dest: &str) -> String {
        // Replay emitted URIs as data only. Never open a path from a manifest.
        if let Some(uri) = self.env.links.targets.borrow().get(dest) {
            return uri.clone();
        }
        match self.env.resolver.resolve(dest, dest) {
            Target::File { path, suffix }
                if self.env.links.dir.is_some()
                    && !dest.starts_with("file:")
                    && !std::path::Path::new(dest).is_absolute() =>
            {
                if let Some(rel) = self.env.links.target(&path) {
                    let url = uri(&(rel + &suffix));
                    if !self.env.links.originals.is_empty() {
                        self.env.links.targets.borrow_mut().insert(dest.to_owned(), url.clone());
                    }
                    return url;
                }
                self.warn(format!("cannot make a relative file link from the output directory: {dest}"));
            }
            Target::Missing => {
                self.warn(format!("linked file not found: {dest}"));
            }
            Target::Data => self.warn("link to embedded data: some versions of Word cannot open it"),
            _ => {}
        }
        // Windows paths are not URIs; `C:` would be taken for a scheme.
        let b = dest.as_bytes();
        if b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/') {
            return uri(&format!("file:///{}", dest.replace('\\', "/")));
        }
        uri(dest)
    }

    /// Text in square brackets that stands in for a picture.
    fn placeholder(&mut self, line: &mut Line, label: Label, detail: &str, format: RunFormat) {
        let separator = if self.env.cfg.zh { "：" } else { ": " };
        let text = format!("[{}{separator}{detail}]", self.env.cfg.label(label));
        self.text(line, &text, format);
    }

    /// Writes a picture, or a visible placeholder if there is nothing to embed.
    fn image(&mut self, line: &mut Line, image: &Image<'_>, format: RunFormat, ctx: Context) {
        let dest = image.dest.trim();
        let shown = if image.alt.trim().is_empty() { dest } else { image.alt.trim() };
        let index = match self.picture(dest) {
            Found::Embedded(index) => index,
            Found::Remote => {
                self.warn(format!("remote image is linked, not embedded: {dest}"));
                if format.link {
                    return self.placeholder(line, Label::RemoteImage, shown, format);
                }
                let id = self.relations().hyperlink(&uri(dest));
                let _ = write!(line.xml, "<w:hyperlink r:id=\"{id}\" w:history=\"1\">");
                self.placeholder(line, Label::RemoteImage, shown, RunFormat { link: true, ..format });
                line.xml.push_str("</w:hyperlink>");
                return;
            }
            Found::Failed(reason) => {
                let brief: String = dest.chars().take(120).collect();
                self.warn(format!("image left out, {reason}: {brief}"));
                let detail = if dest.starts_with("data:") { shown.to_owned() } else { brief };
                return self.placeholder(line, Label::MissingImage, &detail, format);
            }
        };
        let picture = &self.parts.media.pictures[index];
        let (width, height) = self.picture_size(image, picture.width, picture.height, ctx);
        self.drawing(line, index, shown, width, height, ctx);
    }

    /// A picture that does not come from the document's own images.
    pub(super) fn embedded(&mut self, line: &mut Line, picture: Picture, alt: &str, ctx: Context) {
        let (width, height) = self.picture_size(&Image::default(), picture.width, picture.height, ctx);
        let index = self.parts.media.add(picture);
        self.drawing(line, index, alt, width, height, ctx);
    }

    fn drawing(&mut self, line: &mut Line, index: usize, alt: &str, width: f32, height: f32, ctx: Context) {
        let (name, svg_name) = (self.parts.media.name(index), self.parts.media.svg_name(index));
        let embed = self.relations().image(&name);
        let svg = svg_name.map(|n| self.relations().image(&n));
        let id = self.next_id();
        Drawing { id, alt, width, height, embed: &embed, svg: svg.as_deref() }.write(&mut line.xml);
        line.track_object();
        if width * 60.0 > self.available(ctx) as f32 {
            line.longest_token = usize::MAX; // wider than a third of the line: do not justify
        }
    }

    /// Requested or natural size in points, scaled down to the space available.
    fn picture_size(&self, image: &Image<'_>, natural_w: f32, natural_h: f32, ctx: Context) -> (f32, f32) {
        let figure = &self.env.cfg.figure;
        let available = self.available(ctx) as f32 / 20.0;
        let (natural_w, natural_h) = (natural_w.max(1.0), natural_h.max(1.0));
        let points = |l: Length, whole: f32| match l {
            Length::Pixels(px) => px * 0.75,
            Length::Relative(f) => f * whole,
        };
        let text_height = self.env.cfg.text_height() as f32 / 20.0;
        let width = image.width.map(|l| points(l, available)).filter(|v| *v > 0.0);
        let height = image.height.map(|l| points(l, text_height)).filter(|v| *v > 0.0);
        let zoom = image.zoom.filter(|z| *z > 0.0).unwrap_or(1.0);
        let (w, h) = match (width, height) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, w * natural_h / natural_w),
            (None, Some(h)) => (h * natural_w / natural_h, h),
            (None, None) => (natural_w * zoom, natural_h * zoom),
        };
        let max_w = if ctx.cell.is_some() { available } else { available * figure.max_width };
        let scale = (max_w / w).min(text_height * figure.max_height / h).min(1.0);
        (w * scale, h * scale)
    }

    fn picture(&mut self, dest: &str) -> Found {
        if let Some(found) = self.pictures.get(dest) {
            return found.clone();
        }
        let dpi = self.env.cfg.figure.dpi;
        let loaded = match self.env.resolver.resolve(dest, dest) {
            Target::Remote => return Found::Remote,
            Target::Data => picture::from_data_uri(dest, dpi),
            Target::File { path, .. } => {
                let key = path.to_string_lossy().into_owned();
                if let Some(found) = self.pictures.get(&key) {
                    return found.clone();
                }
                let loaded = picture::from_file(&path, dpi);
                if key != dest {
                    let found = self.embed(loaded);
                    self.pictures.insert(key, found.clone());
                    self.pictures.insert(dest.to_owned(), found.clone());
                    return found;
                }
                loaded
            }
            Target::Directory(_) => Err("it is a folder".into()),
            Target::Blank | Target::Anchor(_) => Err("it has no source".into()),
            Target::Missing => Err("file not found".into()),
        };
        let found = self.embed(loaded);
        self.pictures.insert(dest.to_owned(), found.clone());
        found
    }

    fn embed(&mut self, loaded: Result<picture::Picture, String>) -> Found {
        match loaded {
            Ok(picture) => Found::Embedded(Media::add(&mut self.parts.media, picture)),
            Err(reason) => Found::Failed(reason),
        }
    }

    fn footnote_reference(&mut self, line: &mut Line, label: &str) {
        let key = label.to_lowercase();
        if self.part == Part::Footnotes {
            self.warn(format!("footnote [^{label}] is used inside another footnote, which Word cannot link"));
            let format = RunFormat { superscript: true, ..RunFormat::default() };
            return self.text(line, &format!("[{label}]"), format);
        }
        let props = format!("<w:rPr><w:rStyle w:val=\"{}\"/></w:rPr>", style::FOOTNOTE_REFERENCE);
        let repeated = self.env.outline.footnote_uses.get(&key).is_some_and(|n| *n > 1);
        let (id, first) = self.note_id(&key);
        if first {
            let mark = format!("<w:r>{props}<w:footnoteReference w:id=\"{id}\"/></w:r>");
            if repeated {
                let bookmark = self.next_id();
                let _ = write!(
                    line.xml,
                    "<w:bookmarkStart w:id=\"{bookmark}\" w:name=\"_RefNote{id}\"/>{mark}<w:bookmarkEnd w:id=\"{bookmark}\"/>"
                );
            } else {
                line.xml.push_str(&mark);
            }
        } else {
            let mark = note_mark(id, self.env.cfg.footnote.marks);
            field(&mut line.xml, &format!("NOTEREF _RefNote{id} \\f \\h"), &mark, &props);
        }
        line.token = 0;
    }

    /// A native, clickable check box followed by a tab.
    pub(super) fn checkbox(&mut self, line: &mut Line, checked: bool) {
        let (state, glyph) = if checked { (1, "☑") } else { (0, "☐") };
        let _ = write!(
            line.xml,
            "<w:sdt><w:sdtPr><w:id w:val=\"{}\"/><w14:checkbox><w14:checked w14:val=\"{state}\"/>\
             <w14:checkedState w14:val=\"2611\" w14:font=\"Segoe UI Symbol\"/>\
             <w14:uncheckedState w14:val=\"2610\" w14:font=\"Segoe UI Symbol\"/></w14:checkbox></w:sdtPr>\
             <w:sdtContent><w:r><w:rPr><w:rFonts w:ascii=\"Segoe UI Symbol\" w:eastAsia=\"Segoe UI Symbol\" \
             w:hAnsi=\"Segoe UI Symbol\" w:cs=\"Segoe UI Symbol\"/></w:rPr>",
            self.next_id()
        );
        text_element(&mut line.xml, glyph);
        line.xml.push_str("</w:r></w:sdtContent></w:sdt><w:r><w:tab/></w:r>");
    }
}

/// Result of looking up a picture; remembered per destination.
#[derive(Debug, Clone)]
pub(super) enum Found {
    Embedded(usize),
    Remote,
    Failed(String),
}
