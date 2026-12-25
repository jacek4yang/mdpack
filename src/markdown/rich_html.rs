//! HTML inside Markdown: tags open and close the same frames as Markdown does.

use std::borrow::Cow;

use super::ast::{Align, BlockKind, Image, Inline, InlineStyle, Length};
use super::html::{self, Tag, Token};
use super::parse::{Builder, Capture, Kind};

impl Builder<'_> {
    /// An HTML block. `at` is its offset in the source.
    pub(super) fn html_block(&mut self, src: &str, at: usize) {
        for (token, range) in html::tokenize(src) {
            let at = at + range.start;
            if let Some(skip) = self.skip {
                if matches!(token, Token::Close(n) if n.eq_ignore_ascii_case(skip)) {
                    self.skip = None;
                }
                continue;
            }
            match token {
                Token::Text(t) => self.html_text(t, at),
                Token::Comment(_) => {}
                Token::Open(tag) => self.open_tag(&tag, &src[range], at),
                Token::Close(name) => self.close_tag(name, &src[range], at),
            }
        }
        self.flush();
    }

    /// A single tag or comment within Markdown text.
    pub(super) fn inline_html(&mut self, src: &str, at: usize) {
        for (token, range) in html::tokenize(src) {
            match token {
                Token::Close(name) if self.skip.is_some_and(|s| name.eq_ignore_ascii_case(s)) => {
                    self.skip = None
                }
                _ if self.skip.is_some() => {}
                Token::Text(t) => self.push_owned(t, at),
                Token::Comment(_) => {}
                Token::Open(tag) => self.open_tag(&tag, &src[range], at),
                Token::Close(name) => self.close_tag(name, &src[range], at),
            }
        }
    }

    /// Text between tags: entities are decoded and whitespace collapses.
    fn html_text(&mut self, text: &str, at: usize) {
        let text = html::unescape(text);
        if let Kind::Capture(Capture::Pre(_), _) = self.top().kind {
            self.push_owned(&text, at);
            self.flush();
            return;
        }
        let mut rest: &str = &text;
        while !rest.is_empty() {
            let space = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_whitespace()).len();
            if space > 0 {
                if self.has_content() {
                    if rest[..space].contains('\n') {
                        self.push_inline(Inline::SoftBreak, at);
                    } else {
                        self.push_owned(" ", at);
                    }
                }
                rest = &rest[space..];
            }
            let word = rest.find(|c: char| c.is_ascii_whitespace()).unwrap_or(rest.len());
            if word > 0 {
                self.push_owned(&rest[..word], at);
                rest = &rest[word..];
            }
        }
    }

    /// Whether whitespace matters here, i.e. something precedes it on the line.
    fn has_content(&mut self) -> bool {
        let pending = self.has_pending();
        let top = self.top();
        pending
            || match &top.kind {
                k if k.is_block_container() => false,
                Kind::Paragraph | Kind::StrongParagraph | Kind::Caption | Kind::Heading(_) => {
                    !matches!(top.inlines.last(), None | Some(Inline::SoftBreak | Inline::LineBreak))
                }
                _ => true,
            }
    }

    fn open_tag(&mut self, tag: &Tag<'_>, source: &str, at: usize) {
        let Some(name) = html::known_element(tag.name) else {
            return self.push_owned(source, at); // `Vec<String>`
        };
        let style = tag.attr("style").unwrap_or("");
        let attr = |n: &str| tag.attr(n).map(html::unescape).filter(|v| !v.trim().is_empty());
        match name {
            "b" | "strong" => self.open_inline(Kind::Styled(InlineStyle::Strong), name, at),
            "i" | "em" | "cite" | "var" | "dfn" => {
                self.open_inline(Kind::Styled(InlineStyle::Emphasis), name, at);
            }
            "u" | "ins" => self.open_inline(Kind::Styled(InlineStyle::Underline), name, at),
            "s" | "del" | "strike" => self.open_inline(Kind::Styled(InlineStyle::Strikethrough), name, at),
            "sup" => self.open_inline(Kind::Styled(InlineStyle::Superscript), name, at),
            "sub" => self.open_inline(Kind::Styled(InlineStyle::Subscript), name, at),
            "mark" => self.open_inline(Kind::Styled(InlineStyle::Mark), name, at),
            "code" | "kbd" | "samp" | "tt" => {
                self.flush();
                if let Kind::Capture(Capture::Pre(lang), _) = &mut self.top().kind {
                    if let Some(l) = attr("class").as_deref().and_then(code_language) {
                        *lang = l.to_owned();
                    }
                } else {
                    self.open_inline(Kind::Capture(Capture::Code, String::new()), name, at);
                }
            }
            "span" | "font" | "small" | "big" | "label" => {
                if let Some(s) = css_style(style) {
                    self.open_inline(Kind::Styled(s), name, at);
                }
            }
            "a" => {
                if let Some(dest) = attr("href") {
                    let title = Cow::Owned(attr("title").unwrap_or_default().into_owned());
                    let dest = Cow::Owned(dest.trim().to_owned());
                    self.open_inline(Kind::Link { dest, title }, name, at);
                }
            }
            "br" => {
                self.flush();
                if !self.top().kind.is_block_container() {
                    self.push_inline(Inline::LineBreak, at);
                }
            }
            "img" => {
                if let Some(image) = image(tag) {
                    self.push_inline(Inline::Image(image), at);
                }
            }
            "input" if tag.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox")) => {
                self.push_owned(if tag.attr("checked").is_some() { "☑ " } else { "☐ " }, at);
            }
            "q" => self.push_owned("“", at),
            "hr" => {
                self.close_inline();
                self.push_block(BlockKind::Rule, at);
            }
            "p" | "div" | "center" | "section" | "article" | "main" | "header" | "footer" | "aside"
            | "nav" | "address" | "form" | "fieldset" => {
                self.close_inline();
                if name == "p" {
                    self.close_open(&["p"], &["div", "td", "th", "li", "blockquote"]);
                }
                if breaks_page(style, "before") {
                    self.push_block(BlockKind::PageBreak, at);
                }
                let align = if name == "center" { Some(Align::Center) } else { alignment(tag) };
                let break_after = breaks_page(style, "after");
                if (align.is_some() || break_after) && !tag.self_closing && !self.full() {
                    self.open(Kind::Group { align, break_after }, name, at);
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.close_inline();
                self.open(Kind::Heading(name.as_bytes()[1] - b'0'), name, at);
            }
            "ul" | "ol" | "menu" => {
                self.close_inline();
                if self.frames.len() + 2 <= super::parse::MAX_DEPTH {
                    let start = (name == "ol")
                        .then(|| tag.attr("start").and_then(|s| s.trim().parse().ok()).unwrap_or(1));
                    self.open(Kind::List { start, loose: false, items: Vec::new() }, name, at);
                }
            }
            "li" => {
                self.close_inline();
                self.close_open(&["li"], &["ul", "ol", "menu"]);
                if !self.full() {
                    self.open(Kind::Item { task: None }, name, at);
                }
            }
            "dt" | "summary" => {
                self.close_inline();
                self.open(Kind::StrongParagraph, name, at);
            }
            "figcaption" | "caption" => {
                self.close_inline();
                self.open(Kind::Caption, name, at);
            }
            "blockquote" => {
                self.close_inline();
                if !self.full() {
                    self.open(Kind::Quote(None), name, at);
                }
            }
            "figure" => {
                self.close_inline();
                if !self.full() {
                    self.open(Kind::Figure { caption: None }, name, at);
                }
            }
            "pre" => {
                self.close_inline();
                let lang = attr("class").as_deref().and_then(code_language).unwrap_or("").to_owned();
                self.open(Kind::Capture(Capture::Pre(lang), String::new()), name, at);
            }
            "table" => {
                self.close_inline();
                // Room for section, row, cell and paragraph.
                if self.frames.len() + 5 <= super::parse::MAX_DEPTH {
                    self.open(
                        Kind::Table { aligns: Vec::new(), head: Vec::new(), body: Vec::new() },
                        name,
                        at,
                    );
                }
            }
            "thead" | "tbody" | "tfoot" => {
                self.close_inline();
                self.close_open(&["thead", "tbody", "tfoot"], &["table"]);
                if matches!(self.top().kind, Kind::Table { .. }) {
                    self.open(Kind::Section { head: name == "thead", rows: Vec::new() }, name, at);
                }
            }
            "tr" => {
                self.close_inline();
                self.close_open(&["tr"], &["table"]);
                if matches!(self.top().kind, Kind::Table { .. } | Kind::Section { .. }) {
                    self.open(Kind::Row { head: true, cells: Vec::new(), aligns: Vec::new() }, name, at);
                }
            }
            "td" | "th" => {
                self.close_inline();
                self.close_open(&["td", "th"], &["table"]);
                if matches!(self.top().kind, Kind::Table { .. } | Kind::Section { .. }) {
                    self.open(Kind::Row { head: true, cells: Vec::new(), aligns: Vec::new() }, "tr", at);
                }
                if matches!(self.top().kind, Kind::Row { .. }) {
                    let span = |n: &str| {
                        tag.attr(n).and_then(|v| v.trim().parse().ok()).unwrap_or(1u32).clamp(1, 1000)
                    };
                    let (col_span, row_span) = (span("colspan"), span("rowspan"));
                    let kind = Kind::Cell { head: name == "th", align: alignment(tag), col_span, row_span };
                    self.open(kind, name, at);
                }
            }
            "video" | "audio" | "iframe" | "embed" | "object" => {
                let dest = attr("src").or_else(|| attr("data")).unwrap_or_default().into_owned();
                self.problem(at, format!("<{name}> is not supported in Word, a link was written instead"));
                self.open_inline(Kind::Capture(Capture::Media { dest }, String::new()), name, at);
                if name == "embed" || tag.self_closing {
                    self.close_tag(name, source, at);
                }
            }
            "source" => {
                self.flush();
                if let Kind::Capture(Capture::Media { dest }, _) = &mut self.top().kind
                    && dest.is_empty()
                {
                    *dest = attr("src").unwrap_or_default().into_owned();
                }
            }
            "svg" => {
                self.problem(at, "inline <svg> dropped; save it as a file and link to it");
                self.skip = (!tag.self_closing).then_some("svg");
            }
            "script" | "style" => self.problem(at, format!("<{name}> dropped")),
            _ => {} // no visible effect of its own
        }
    }

    fn close_tag(&mut self, name: &str, source: &str, at: usize) {
        let Some(name) = html::known_element(name) else {
            return self.push_owned(source, at);
        };
        if name == "q" {
            return self.push_owned("”", at);
        }
        let inline = matches!(
            name,
            "b" | "strong"
                | "i"
                | "em"
                | "cite"
                | "var"
                | "dfn"
                | "u"
                | "ins"
                | "s"
                | "del"
                | "strike"
                | "sup"
                | "sub"
                | "mark"
                | "code"
                | "kbd"
                | "samp"
                | "tt"
                | "span"
                | "font"
                | "small"
                | "big"
                | "label"
                | "a"
                | "video"
                | "audio"
                | "iframe"
                | "embed"
                | "object"
        );
        let table_part = matches!(name, "table" | "thead" | "tbody" | "tfoot" | "tr" | "td" | "th");
        let found = self
            .frames
            .iter()
            .enumerate()
            .rev()
            .take_while(|(_, f)| {
                !f.kind.is_block_container()
                    || (!inline && !f.tag.is_empty() && (table_part || !matches!(f.kind, Kind::Cell { .. })))
            })
            .find(|(_, f)| f.tag == name)
            .map(|(i, _)| i);
        match found {
            Some(i) => self.truncate(i),
            None if matches!(
                name,
                "p" | "div"
                    | "section"
                    | "article"
                    | "details"
                    | "dd"
                    | "dl"
                    | "li"
                    | "td"
                    | "th"
                    | "tr"
                    | "table"
            ) =>
            {
                self.close_inline();
            }
            None => {}
        }
    }

    fn open_inline(&mut self, kind: Kind<'_>, tag: &'static str, at: usize) {
        self.flush();
        if self.full() || matches!(self.top().kind, Kind::Capture(..)) {
            return;
        }
        self.ensure_paragraph(at);
        self.open(own(kind), tag, at);
    }

    /// Close the innermost of `names` unless one of `barriers` is met first.
    fn close_open(&mut self, names: &[&str], barriers: &[&str]) {
        for i in (1..self.frames.len()).rev() {
            let frame = &self.frames[i];
            if names.contains(&frame.tag) {
                return self.truncate(i);
            }
            if barriers.contains(&frame.tag) || (frame.tag.is_empty() && frame.kind.is_block_container()) {
                return;
            }
        }
    }
}

/// Tags only create owned strings; this merely satisfies the borrow checker.
fn own<'a>(kind: Kind<'_>) -> Kind<'a> {
    match kind {
        Kind::Styled(s) => Kind::Styled(s),
        Kind::Link { dest, title } => {
            Kind::Link { dest: Cow::Owned(dest.into_owned()), title: Cow::Owned(title.into_owned()) }
        }
        Kind::Capture(Capture::Code, s) => Kind::Capture(Capture::Code, s),
        Kind::Capture(Capture::Media { dest }, s) => Kind::Capture(Capture::Media { dest }, s),
        _ => unreachable!("only inline kinds are opened inline"),
    }
}

fn image<'a>(tag: &Tag<'_>) -> Option<Image<'a>> {
    let attr = |n: &str| tag.attr(n).map(|v| html::unescape(v).into_owned());
    let style = tag.attr("style").unwrap_or("");
    let size = |n: &str| html::css_property(style, n).or_else(|| tag.attr(n)).and_then(length);
    let dest = attr("src").filter(|s| !s.trim().is_empty())?;
    Some(Image {
        dest: Cow::Owned(dest.trim().to_owned()),
        title: Cow::Owned(attr("title").unwrap_or_default()),
        alt: attr("alt").unwrap_or_default(),
        width: size("width"),
        // A percentage of the container's height has no meaning on paper.
        height: size("height").filter(|h| matches!(h, Length::Pixels(_))),
        zoom: html::css_property(style, "zoom")
            .and_then(|z| match z.strip_suffix('%') {
                Some(p) => p.trim().parse::<f32>().ok().map(|p| p / 100.0),
                None => z.parse().ok(),
            })
            .filter(|z| z.is_finite() && *z > 0.0),
    })
}

fn length(value: &str) -> Option<Length> {
    let v = value.trim().trim_end_matches("!important").trim();
    let split = v.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(v.len());
    let number: f32 = v[..split].parse().ok().filter(|n| *n > 0.0)?;
    let scale = match v[split..].trim() {
        "" | "px" => 1.0,
        "%" => return Some(Length::Relative((number / 100.0).min(1.0))),
        "pt" => 96.0 / 72.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "em" | "rem" => 16.0,
        _ => return None,
    };
    Some(Length::Pixels(number * scale))
}

fn alignment(tag: &Tag<'_>) -> Option<Align> {
    let style = tag.attr("style").unwrap_or("");
    match html::css_property(style, "text-align")
        .or_else(|| tag.attr("align"))?
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "center" | "middle" => Some(Align::Center),
        "right" | "end" => Some(Align::Right),
        "left" | "start" => Some(Align::Left),
        _ => None,
    }
}

/// `page-break-after: always` and its modern spelling.
fn breaks_page(style: &str, side: &str) -> bool {
    let value = html::css_property(style, &format!("page-break-{side}"))
        .or_else(|| html::css_property(style, &format!("break-{side}")));
    value.is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "always" | "page" | "left" | "right"))
}

fn css_style(style: &str) -> Option<InlineStyle> {
    let has = |name: &str, words: &[&str]| {
        html::css_property(style, name).is_some_and(|v| words.iter().any(|w| v.contains(w)))
    };
    if has("font-weight", &["bold", "600", "700", "800", "900"]) {
        Some(InlineStyle::Strong)
    } else if has("font-style", &["italic", "oblique"]) {
        Some(InlineStyle::Emphasis)
    } else if has("text-decoration", &["underline"]) {
        Some(InlineStyle::Underline)
    } else if has("text-decoration", &["line-through"]) {
        Some(InlineStyle::Strikethrough)
    } else {
        None
    }
}

fn code_language(class: &str) -> Option<&str> {
    class.split_whitespace().find_map(|c| c.strip_prefix("language-").or_else(|| c.strip_prefix("lang-")))
}
