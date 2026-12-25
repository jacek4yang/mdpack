//! Body elements → Markdown blocks.

use std::collections::HashMap;

use roxmltree::Node;

use super::inline::{self, Fmt, Mode, Piece, Seg};
use super::media::{AssetSink, sniff, web_format};
use super::omml::omml_to_tex;
use super::styles::{CharRole, Level, Role, RunProps, Vert, is_w, twips, wattr, wchild, wval};
use super::{Counts, Document, Issue, Severity};
use crate::Result;

pub(super) const DEPTH_LIMIT: usize = 64;
const WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum NoteKind {
    Foot,
    End,
}

#[derive(Debug, Clone, PartialEq)]
enum FieldKind {
    Plain,
    Hyperlink(String),
    Toc,
    Hidden,
    Checkbox,
    Seq,
    /// A cross-reference to a note: shown as the note's own mark.
    NoteRef(usize),
}

#[derive(Debug, Clone)]
struct Field {
    instr: String,
    separated: bool,
    kind: FieldKind,
    checkbox: Option<bool>,
}

/// The inline content of one paragraph while it is collected.
#[derive(Debug, Default)]
pub(super) struct Line {
    pub segs: Vec<Seg>,
    /// Exact visible text, for code blocks.
    pub code: String,
    pub text_chars: usize,
    pub mono_chars: usize,
    link: Option<String>,
    pub checkbox: Option<bool>,
    pub break_before: bool,
    pub break_after: bool,
    /// Formulas: TeX and whether display.
    pub maths: Vec<(String, bool)>,
    pub images: usize,
    /// Raw content that is not a picture or formula (footnote marks, placeholders).
    pub other: usize,
    pub toc: bool,
    pub seq: bool,
    /// Text boxes, rendered as blocks after the paragraph.
    pub floating: Vec<String>,
    /// Pictures written with a zoom, and their plain form for use inside text.
    pub zoomed: Vec<(String, String)>,
}

impl Line {
    /// Pictures inside running text keep their natural size: drop zooms.
    pub fn unzoom(&mut self) {
        if self.zoomed.is_empty() {
            return;
        }
        for s in &mut self.segs {
            if let Piece::Raw { md, .. } = &mut s.piece
                && let Some((_, plain)) = self.zoomed.iter().find(|(z, _)| z == md)
            {
                *md = plain.clone();
            }
        }
    }
}

impl Line {
    fn visible_text(&self) -> String {
        inline::plain(&self.segs)
    }

    pub fn is_blank(&self) -> bool {
        self.images == 0 && self.maths.is_empty() && self.other == 0 && self.visible_text().trim().is_empty()
    }
}

/// A paragraph with everything the block layer needs to classify it.
#[derive(Debug)]
pub(super) struct Para {
    pub role: Role,
    #[allow(dead_code)]
    pub style: Option<String>,
    pub num: Option<(String, u8, Level)>,
    pub indent: i32,
    /// The indent the paragraph style gives (code blocks carry their own padding).
    pub base_indent: i32,
    pub line: Line,
    pub border_bottom: bool,
    pub border_left: bool,
    pub jc: Option<String>,
    pub page_break_before: bool,
}

impl Para {
    pub(super) fn is_code(&self) -> bool {
        self.role == Role::Code
            || (self.line.text_chars > 0
                && self.line.mono_chars == self.line.text_chars
                && self.line.images == 0
                && self.line.maths.is_empty())
    }

    fn display_math_only(&self) -> bool {
        self.line.images == 0
            && self.line.other == 0
            && !self.line.maths.is_empty()
            && self.line.maths.iter().all(|m| m.1)
            && strip_number(&self.line.visible_text()).is_some_and(|rest| rest.trim().is_empty())
    }

    fn images_only(&self) -> bool {
        self.line.images > 0 && self.line.maths.is_empty() && self.line.visible_text().trim().is_empty()
    }
}

/// The text beside a display equation once an equation number such as
/// `(1)` or `（2.3）` is taken out.
fn strip_number(text: &str) -> Option<String> {
    if equation_number(text).is_some() { Some(String::new()) } else { Some(text.to_owned()) }
}

/// An equation number such as `(1)` or `（2-3）`.
pub(super) fn equation_number(text: &str) -> Option<String> {
    let t = text.trim();
    let inner = t.strip_prefix(['(', '（']).and_then(|r| r.strip_suffix([')', '）']))?.trim();
    let ok = !inner.is_empty()
        && inner.len() <= 12
        && inner.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '–'))
        && inner.chars().any(|c| c.is_ascii_digit());
    ok.then(|| inner.to_owned())
}

#[derive(Debug, Clone)]
struct ListLevel {
    depth: u8,
    num: Option<String>,
    ordered: bool,
    indent: i32,
    /// Spaces before this level's content.
    prefix: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Item,
    Figure,
    Code,
    Other,
}

#[derive(Debug, Clone)]
struct Chunk {
    /// Text before the quote markers: a list's indent around a nested quote.
    nest: String,
    quote: u8,
    group: usize,
    first: String,
    rest: String,
    text: String,
    tight: bool,
    kind: Kind,
}

#[derive(Debug, Default)]
struct Code {
    nest: String,
    lines: Vec<String>,
    quote: u8,
    group: usize,
    prefix: String,
}

/// Output of one `blocks` call.
#[derive(Debug, Default)]
struct Out {
    chunks: Vec<Chunk>,
    list: Vec<ListLevel>,
    group: usize,
    quote_open: bool,
    code: Option<Code>,
    caption: Option<String>,
    alert_next: bool,
}

impl Out {
    fn push(&mut self, mut c: Chunk) {
        if c.quote > 0 {
            if !self.quote_open {
                self.group += 1;
            }
            self.quote_open = true;
            c.group = self.group;
        } else {
            self.quote_open = false;
        }
        if std::mem::take(&mut self.alert_next) && c.quote > 0 {
            c.tight = true;
        }
        self.chunks.push(c);
    }

    fn plain(&mut self, text: String, kind: Kind) {
        self.push(Chunk {
            nest: String::new(),
            quote: 0,
            group: 0,
            first: String::new(),
            rest: String::new(),
            text,
            tight: false,
            kind,
        });
    }

    fn separate(&mut self) {
        self.quote_open = false;
    }

    fn render(&self) -> String {
        let mut s = String::new();
        let mut prev: Option<&Chunk> = None;
        for c in &self.chunks {
            if c.text.is_empty() {
                continue;
            }
            if let Some(p) = prev {
                if c.tight {
                    s.push('\n');
                } else if c.quote > 0 && p.quote > 0 && c.group == p.group && c.nest == p.nest {
                    s.push('\n');
                    s.push_str(&c.nest);
                    s.push_str(&">".repeat(c.quote.min(p.quote) as usize));
                    s.push('\n');
                } else {
                    s.push_str("\n\n");
                }
            }
            let q = format!("{}{}", c.nest, "> ".repeat(c.quote as usize));
            for (i, line) in c.text.split('\n').enumerate() {
                if i > 0 {
                    s.push('\n');
                }
                if line.is_empty() {
                    if c.quote > 0 {
                        s.push_str(q.trim_end());
                    }
                    continue;
                }
                s.push_str(&q);
                s.push_str(if i == 0 { &c.first } else { &c.rest });
                s.push_str(line);
            }
            prev = Some(c);
        }
        s
    }
}

/// Converts WordprocessingML body content to Markdown.
#[derive(Debug)]
pub struct Converter<'d> {
    pub(super) doc: &'d Document,
    assets: AssetSink,
    issues: Vec<Issue>,
    notes: Vec<(NoteKind, String)>,
    note_labels: HashMap<(NoteKind, String), usize>,
    comments: HashMap<String, String>,
    anchors: HashMap<String, String>,
    note_bookmarks: HashMap<String, (NoteKind, String)>,
    pub(super) part: String,
    pub(super) depth: usize,
    fields: Vec<Field>,
    toc_done: bool,
    counters: HashMap<(String, u8), u32>,
    /// List instances whose start override has already restarted a level.
    restarted: std::collections::HashSet<(String, u8)>,
    heading_offset: u8,
    accept: bool,
    tracked_reported: bool,
    skip_front: bool,
    seen_heading: bool,
    pub(super) counts: Counts,
}

fn dedupe_key(issue: &Issue) -> String {
    format!("{:?}{}", issue.severity, issue.message)
}

impl<'d> Converter<'d> {
    pub fn new(doc: &'d Document, assets: AssetSink) -> Self {
        let mut c = Converter {
            doc,
            assets,
            issues: Vec::new(),
            notes: Vec::new(),
            note_labels: HashMap::new(),
            comments: HashMap::new(),
            anchors: HashMap::new(),
            note_bookmarks: HashMap::new(),
            part: doc.main.clone(),
            depth: 0,
            fields: Vec::new(),
            toc_done: false,
            counters: HashMap::new(),
            restarted: std::collections::HashSet::new(),
            heading_offset: 0,
            accept: true,
            tracked_reported: false,
            skip_front: false,
            seen_heading: false,
            counts: Counts::default(),
        };
        c.scan_document();
        c
    }

    /// Insertions kept and deletions dropped (default), or the reverse.
    pub fn accept_tracked_changes(&mut self, accept: bool) {
        self.accept = accept;
    }

    /// Levels added to every heading: 1 when a Title paragraph becomes `#`.
    pub fn set_heading_offset(&mut self, offset: u8) {
        self.heading_offset = offset;
    }

    /// The package part that relationship ids in the next nodes belong to.
    pub fn set_part(&mut self, part: &str) {
        self.part = part.to_owned();
    }

    pub fn take_issues(&mut self) -> Vec<Issue> {
        std::mem::take(&mut self.issues)
    }

    pub fn counts(&self) -> Counts {
        self.counts.clone()
    }

    pub fn asset_count(&self) -> usize {
        self.assets.count()
    }

    pub(super) fn issue(&mut self, severity: Severity, message: impl Into<String>, location: Option<String>) {
        let issue = Issue { severity, message: message.into(), location: location.filter(|l| !l.is_empty()) };
        // Repeated identical problems are reported a few times only.
        let key = dedupe_key(&issue);
        if self.issues.iter().filter(|i| dedupe_key(i) == key).count() < 3 {
            self.issues.push(issue);
        }
    }

    /// Heading anchors, comments and whether a Title paragraph exists.
    fn scan_document(&mut self) {
        let doc = self.doc;
        if let Some((_, xml)) = &doc.comments
            && let Ok(tree) = roxmltree::Document::parse(xml)
        {
            for c in tree.root_element().children().filter(|n| is_w(*n, "comment")) {
                let id = wattr(c, "id").unwrap_or("").to_owned();
                let author = wattr(c, "author").unwrap_or("").to_owned();
                let text: Vec<String> = c
                    .descendants()
                    .filter(|n| is_w(*n, "p"))
                    .map(|p| {
                        p.descendants().filter(|t| is_w(*t, "t")).filter_map(|t| t.text()).collect::<String>()
                    })
                    .collect();
                let text = text.join(" ");
                self.comments.insert(id, if author.is_empty() { text } else { format!("{author}: {text}") });
            }
        }
        let Ok(tree) = roxmltree::Document::parse(&doc.xml) else { return };
        let mut slugger = crate::markdown::slug::Slugger::default();
        let mut title = false;
        // Bookmarks around note marks, the targets of NOTEREF fields.
        for b in tree.descendants().filter(|n| is_w(*n, "bookmarkStart")) {
            let (Some(name), Some(id)) = (wattr(b, "name"), wattr(b, "id")) else { continue };
            for sib in b.next_siblings().filter(|x| x.is_element()).take(8) {
                if is_w(sib, "bookmarkEnd") && wattr(sib, "id") == Some(id) {
                    break;
                }
                if let Some(r) =
                    sib.descendants().find(|d| is_w(*d, "footnoteReference") || is_w(*d, "endnoteReference"))
                {
                    let kind = if is_w(r, "footnoteReference") { NoteKind::Foot } else { NoteKind::End };
                    if let Some(nid) = wattr(r, "id") {
                        self.note_bookmarks.insert(name.to_owned(), (kind, nid.to_owned()));
                    }
                    break;
                }
            }
        }
        for p in tree.descendants().filter(|n| is_w(*n, "p")) {
            let style = wchild(p, "pPr").and_then(|ppr| wval(ppr, "pStyle"));
            let role = doc.styles.role(style);
            if role == Role::Title {
                title = true;
            }
            let outline =
                wchild(p, "pPr").and_then(|ppr| wval(ppr, "outlineLvl")).and_then(|v| v.parse::<u8>().ok());
            if !matches!(role, Role::Heading(_) | Role::Title) && !outline.is_some_and(|l| l < 9) {
                continue;
            }
            let text: String = p
                .descendants()
                .filter(|t| is_w(*t, "t") && !t.ancestors().any(|a| is_w(a, "del")))
                .filter_map(|t| t.text())
                .collect();
            let slug = slugger.slug(text.trim());
            for b in p.descendants().filter(|n| is_w(*n, "bookmarkStart")) {
                if let Some(name) = wattr(b, "name") {
                    self.anchors.insert(name.to_owned(), slug.clone());
                }
            }
        }
        if title {
            self.heading_offset = 1;
        }
    }

    /// YAML front matter from an mdpack-style title block (Title, Subtitle,
    /// Author, Abstract paragraphs before the first heading). Its paragraphs are
    /// then left out of the body.
    pub fn front_matter(&mut self, nodes: &[Node]) -> Option<String> {
        let styles = &self.doc.styles;
        let mut title = None;
        let mut subtitle = None;
        let mut authors: Vec<String> = Vec::new();
        let mut date = None;
        let mut abstract_ = Vec::new();
        let mut keywords: Vec<String> = Vec::new();
        let mut details = false;
        let text = |p: Node| -> String {
            p.descendants()
                .filter(|t| is_w(*t, "t") && !t.ancestors().any(|a| is_w(a, "del")))
                .filter_map(|t| t.text())
                .collect::<String>()
                .trim()
                .to_owned()
        };
        for n in nodes.iter().filter(|n| is_w(**n, "p")) {
            let style = wchild(*n, "pPr").and_then(|ppr| wval(ppr, "pStyle"));
            match styles.role(style) {
                Role::Heading(_) => break,
                Role::Title => title = Some(text(*n)),
                Role::Subtitle => {
                    subtitle = Some(text(*n));
                    details = true;
                }
                Role::Author => {
                    let t = text(*n);
                    if authors.is_empty() {
                        authors = t
                            .split(['　', ',', '，', ';', '；'])
                            .map(|a| a.trim().to_owned())
                            .filter(|a| !a.is_empty())
                            .collect();
                    } else if date.is_none() {
                        date = Some(t);
                    }
                    details = true;
                }
                Role::Abstract => {
                    let t = text(*n);
                    let (label, rest) = t.split_once(['：', ':']).unwrap_or(("", t.as_str()));
                    let label: String =
                        label.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
                    if matches!(label.as_str(), "关键词" | "关键字" | "keywords" | "keyword" | "key words")
                    {
                        keywords = rest
                            .split(['；', ';', ',', '，', '、'])
                            .map(|k| k.trim().to_owned())
                            .filter(|k| !k.is_empty())
                            .collect();
                    } else if matches!(label.as_str(), "摘要" | "abstract" | "summary") {
                        abstract_.push(rest.trim().to_owned());
                    } else {
                        abstract_.push(t.clone());
                    }
                    details = true;
                }
                _ => {}
            }
        }
        if !details {
            return None;
        }
        self.skip_front = true;
        self.heading_offset = 0;
        let mut y = String::from("---\n");
        if let Some(t) = title.filter(|t| !t.is_empty()).or_else(|| self.doc.core.title.clone()) {
            y.push_str(&format!("title: {}\n", yaml(&t)));
        }
        if let Some(t) = subtitle.filter(|t| !t.is_empty()) {
            y.push_str(&format!("subtitle: {}\n", yaml(&t)));
        }
        if !authors.is_empty() {
            let list: Vec<String> = authors.iter().map(|a| yaml_item(a)).collect();
            y.push_str(&format!("author: [{}]\n", list.join(", ")));
        }
        if let Some(d) = date.filter(|d| !d.is_empty()) {
            y.push_str(&format!("date: {}\n", yaml(&d)));
        }
        if !abstract_.is_empty() {
            y.push_str("abstract: |\n");
            for a in &abstract_ {
                y.push_str("  ");
                y.push_str(a);
                y.push('\n');
            }
        }
        if !keywords.is_empty() {
            let list: Vec<String> = keywords.iter().map(|a| yaml_item(a)).collect();
            y.push_str(&format!("keywords: [{}]\n", list.join(", ")));
        }
        y.push_str("---\n\n");
        Some(y)
    }

    pub(super) fn enter(&mut self) -> bool {
        if self.depth >= DEPTH_LIMIT {
            self.issue(Severity::Lossy, "content nested too deeply was left out", None);
            return false;
        }
        self.depth += 1;
        true
    }

    pub(super) fn leave(&mut self) {
        self.depth -= 1;
    }

    /// Paragraphs, tables and wrappers → Markdown blocks separated by blank lines.
    pub fn blocks(&mut self, nodes: &[Node]) -> Result<String> {
        if !self.enter() {
            return Ok(String::new());
        }
        let mut items = Vec::new();
        for n in nodes {
            self.flatten(*n, &mut items);
        }
        let mut out = Out::default();
        let mut i = 0;
        while i < items.len() {
            let n = items[i];
            if is_w(n, "tbl") {
                self.flush_code(&mut out);
                out.list.clear();
                let md = self.table(n)?;
                if !md.is_empty() {
                    out.plain(md, Kind::Other);
                }
            } else if is_w(n, "sdt") {
                // A table of contents.
                self.flush_code(&mut out);
                out.list.clear();
                if !self.toc_done {
                    self.toc_done = true;
                    out.plain("[TOC]".into(), Kind::Other);
                }
            } else {
                let next = items.get(i + 1).copied();
                self.paragraph_block(n, next, &mut out)?;
            }
            i += 1;
        }
        self.flush_code(&mut out);
        self.leave();
        Ok(out.render())
    }

    /// Block-level items in reading order: `w:p`, `w:tbl`, and `w:sdt` standing for a TOC.
    fn flatten<'a, 'i>(&mut self, n: Node<'a, 'i>, items: &mut Vec<Node<'a, 'i>>) {
        if !n.is_element() || self.depth > DEPTH_LIMIT {
            return;
        }
        match n.tag_name().name() {
            "p" | "tbl" => items.push(n),
            "sdt" => {
                let gallery = n
                    .children()
                    .find(|c| is_w(*c, "sdtPr"))
                    .and_then(|pr| pr.descendants().find(|d| is_w(*d, "docPartGallery")))
                    .and_then(|g| wattr(g, "val"));
                if gallery.is_some_and(|g| g.to_lowercase().contains("table of contents")) {
                    items.push(n);
                    return;
                }
                if let Some(content) = wchild(n, "sdtContent") {
                    self.depth += 1;
                    for c in content.children() {
                        self.flatten(c, items);
                    }
                    self.depth -= 1;
                }
            }
            "customXml" | "smartTag" | "ins" | "moveTo" | "AlternateContent" | "Choice" => {
                if matches!(n.tag_name().name(), "ins" | "moveTo") && !self.accept {
                    return;
                }
                let mut kids: Vec<Node> = n.children().collect();
                if n.tag_name().name() == "AlternateContent" {
                    kids = n.children().filter(|c| c.tag_name().name() == "Choice").take(1).collect();
                }
                self.depth += 1;
                for c in kids {
                    self.flatten(c, items);
                }
                self.depth -= 1;
            }
            "del" | "moveFrom" => {
                if !self.accept {
                    for c in n.children() {
                        self.flatten(c, items);
                    }
                }
            }
            "sectPr" | "bookmarkStart" | "bookmarkEnd" | "proofErr" | "permStart" | "permEnd"
            | "commentRangeStart" | "commentRangeEnd" | "tblPr" | "tblGrid" | "trPr" | "tcPr" | "pPr" => {}
            "altChunk" => {
                self.issue(Severity::Lossy, "an imported document chunk (altChunk) was left out", None)
            }
            other => {
                let text: String =
                    n.descendants().filter(|t| is_w(*t, "t")).filter_map(|t| t.text()).collect();
                if !text.trim().is_empty() {
                    self.issue(
                        Severity::Lossy,
                        format!("unknown element w:{other} was left out"),
                        Some(text.chars().take(24).collect()),
                    );
                }
            }
        }
    }

    // ----- paragraphs -------------------------------------------------------

    pub(super) fn analyze(&mut self, p: Node) -> Result<Para> {
        let ppr = wchild(p, "pPr");
        let style = ppr.and_then(|x| wval(x, "pStyle")).map(str::to_owned);
        let styles = &self.doc.styles;
        let mut role = styles.role(style.as_deref());
        // Direct outline levels (WPS, LibreOffice) make headings of body styles.
        if let Some(level) = ppr.and_then(|x| wval(x, "outlineLvl")).and_then(|v| v.parse::<u8>().ok()) {
            if level < 9 && matches!(role, Role::Normal | Role::ListParagraph | Role::Heading(_)) {
                role = Role::Heading((level + 1).min(6));
            } else if level >= 9 && matches!(role, Role::Heading(_)) {
                role = Role::Normal;
            }
        }
        let direct_num = ppr.and_then(|x| wchild(x, "numPr")).map(|np| {
            (wval(np, "numId").unwrap_or("").to_owned(), wval(np, "ilvl").and_then(|v| v.parse().ok()))
        });
        let num = match direct_num {
            Some((id, lvl)) => {
                let style_lvl = styles.para_num(style.as_deref()).map(|s| s.1);
                Some((id, lvl.or(style_lvl).unwrap_or(0)))
            }
            None => styles.para_num(style.as_deref()),
        };
        let num = num.filter(|(id, _)| !id.is_empty() && id != "0").and_then(|(id, lvl)| {
            let level = self.doc.numbering.level(&id, lvl)?;
            (level.format != "none" || !level.text.is_empty()).then_some((id, lvl, level))
        });
        let ind = ppr.and_then(|x| wchild(x, "ind"));
        let indent = ind
            .and_then(|i| twips(i, "left").or_else(|| twips(i, "start")))
            .or_else(|| num.as_ref().and_then(|n| n.2.indent_left))
            .or_else(|| styles.para_indent(style.as_deref()))
            .unwrap_or(0);
        let base_indent = styles.para_indent(style.as_deref()).unwrap_or(0);
        let border = ppr.and_then(|x| wchild(x, "pBdr"));
        let has = |side: &str| {
            border
                .and_then(|b| wchild(b, side))
                .is_some_and(|e| wattr(e, "val").is_some_and(|v| v != "none" && v != "nil"))
        };
        let border_bottom = has("bottom") || styles.para_flag(style.as_deref(), |s| s.border_bottom);
        let border_left = has("left") || styles.para_flag(style.as_deref(), |s| s.border_left);
        let jc = ppr.and_then(|x| wval(x, "jc")).map(str::to_owned);
        let page_break_before =
            ppr.and_then(|x| super::styles::toggle(x, "pageBreakBefore")).unwrap_or(false);
        let para_run = styles.para_run(style.as_deref());
        let mut line = Line::default();
        self.inline_children(p, &mut line, para_run)?;
        if line.checkbox.is_none() {
            line.checkbox = strip_checkbox_glyph(&mut line.segs);
            if line.checkbox.is_some() {
                line.code = line.code.trim_start_matches(['☐', '☑', '☒', '□', '■']).to_owned();
            }
        }
        trim_segs(&mut line.segs);
        Ok(Para {
            role,
            style,
            num,
            indent,
            base_indent,
            line,
            border_bottom,
            border_left,
            jc,
            page_break_before,
        })
    }

    fn paragraph_block(&mut self, p: Node, next: Option<Node>, out: &mut Out) -> Result<()> {
        let para = self.analyze(p)?;
        if para.line.toc {
            if !self.toc_done {
                self.flush_code(out);
                out.list.clear();
                self.toc_done = true;
                out.plain("[TOC]".into(), Kind::Other);
            }
            if para.line.is_blank() {
                return Ok(());
            }
        }
        match para.role {
            Role::Toc => {
                if !self.toc_done {
                    self.toc_done = true;
                    self.flush_code(out);
                    out.plain("[TOC]".into(), Kind::Other);
                }
                return Ok(());
            }
            Role::TocHeading => return Ok(()),
            _ => {}
        }
        if para.page_break_before || para.line.break_before {
            self.flush_code(out);
            out.plain(PAGE_BREAK.into(), Kind::Other);
        }
        let blank = para.line.is_blank();
        if blank {
            if para.role == Role::Code
                && let Some(code) = &mut out.code
            {
                code.lines.push(String::new());
                return Ok(());
            }
            self.flush_code(out);
            if para.role == Role::Rule
                || (para.border_bottom
                    && para.line.floating.is_empty()
                    && !matches!(para.role, Role::Heading(_) | Role::Title))
            {
                out.list.clear();
                out.plain("---".into(), Kind::Other);
            } else {
                out.separate();
            }
            for f in para.line.floating {
                out.plain(f, Kind::Other);
            }
            if para.line.break_after {
                out.plain(PAGE_BREAK.into(), Kind::Other);
            }
            return Ok(());
        }
        if self.skip_front
            && !self.seen_heading
            && matches!(para.role, Role::Title | Role::Subtitle | Role::Author | Role::Abstract)
        {
            return Ok(());
        }
        match para.role {
            Role::Heading(level) => {
                self.seen_heading = true;
                self.flush_code(out);
                out.list.clear();
                let level = (level + self.heading_offset).clamp(1, 6) as usize;
                let text = inline::escape_line_starts(&inline::render(&para.line.segs, Mode::Heading))
                    .replace('\n', " ");
                out.plain(format!("{} {}", "#".repeat(level), text.trim()), Kind::Other);
                self.counts.headings += 1;
                self.after(para.line, out);
                return Ok(());
            }
            Role::Title => {
                self.flush_code(out);
                out.list.clear();
                let text = inline::render(&para.line.segs, Mode::Heading).replace('\n', " ");
                out.plain(format!("# {}", inline::escape_line_starts(text.trim())), Kind::Other);
                self.counts.headings += 1;
                self.after(para.line, out);
                return Ok(());
            }
            _ => {}
        }
        // Where the paragraph sits: list item, list continuation, quote.
        let place = self.list_place(&para, out);
        let (quote, nest) = match &place {
            Place::None => (self.quote_depth(&para), String::new()),
            Place::Continuation { prefix, quote } if *quote > 0 => (*quote, prefix.clone()),
            // Items of a list inside a quote carry the quote style.
            Place::Item { .. } | Place::Continuation { .. } => {
                (u8::from(para.role == Role::Quote), String::new())
            }
        };
        if para.is_code() {
            let prefix = if nest.is_empty() { place.content_prefix() } else { String::new() };
            if let Place::Item { .. } = place {
                // A list item whose text is code: an item holding a code block.
                self.push_item(&para, &place, String::new(), quote, out);
            }
            let same = out.code.as_ref().is_some_and(|c| {
                c.prefix == prefix
                    && c.nest == nest
                    && c.quote == quote
                    && (quote == 0 || c.group == out.group)
            });
            if !same {
                self.flush_code(out);
                let group = if quote > 0 && out.quote_open {
                    out.group
                } else if quote > 0 {
                    out.group + 1
                } else {
                    0
                };
                out.code = Some(Code { nest: nest.clone(), lines: Vec::new(), quote, group, prefix });
            }
            let text = para.line.code.replace('\r', "");
            for l in text.split('\n') {
                out.code.as_mut().unwrap().lines.push(l.trim_end().to_owned());
            }
            return Ok(());
        }
        self.flush_code(out);
        // Captions join the figure next to them.
        let plain = para.line.visible_text();
        let caption_like = para.role == Role::Caption || (para.line.seq && is_caption_text(&plain));
        if caption_like && !is_table_caption(&plain) {
            let caption = caption_body(&plain);
            if let Some(last) = out.chunks.last_mut().filter(|c| c.kind == Kind::Figure) {
                last.text = set_alt(&last.text, &caption);
                return Ok(());
            }
            if next.is_some_and(|n| self.is_figure_paragraph(n)) {
                out.caption = Some(caption);
                return Ok(());
            }
        }
        if para.display_math_only() {
            let number = equation_number(&plain);
            for (tex, _) in &para.line.maths {
                let tex = match &number {
                    Some(n) if !tex.contains("\\tag") => format!("{tex} \\tag{{{n}}}"),
                    _ => tex.clone(),
                };
                let text = format!("$$\n{tex}\n$$");
                self.place_block(&para, &place, text, quote, Kind::Other, out);
            }
            self.after(para.line, out);
            return Ok(());
        }
        let kind = if para.images_only() && para.line.images == 1 { Kind::Figure } else { Kind::Text };
        let mut para = para;
        if kind != Kind::Figure {
            para.line.unzoom();
        }
        let mut text = inline::escape_line_starts(&inline::render(&para.line.segs, Mode::Paragraph));
        if kind == Kind::Figure
            && let Some(caption) = out.caption.take()
        {
            text = set_alt(&text, &caption);
        }
        if quote > 0
            && matches!(place, Place::None)
            && let Some(alert) = alert_label(&para)
        {
            out.push(Chunk {
                nest: String::new(),
                quote,
                group: 0,
                first: String::new(),
                rest: String::new(),
                text: format!("[!{alert}]"),
                tight: false,
                kind: Kind::Other,
            });
            out.alert_next = true;
            return Ok(());
        }
        self.counts.paragraphs += 1;
        self.place_block(&para, &place, text, quote, kind, out);
        self.after(para.line, out);
        Ok(())
    }

    /// Text boxes and page breaks that follow a paragraph.
    fn after(&mut self, line: Line, out: &mut Out) {
        for f in line.floating {
            out.plain(f, Kind::Other);
        }
        if line.break_after {
            out.plain(PAGE_BREAK.into(), Kind::Other);
        }
    }

    fn place_block(
        &mut self,
        para: &Para,
        place: &Place,
        text: String,
        quote: u8,
        kind: Kind,
        out: &mut Out,
    ) {
        match place {
            Place::Item { .. } => self.push_item(para, place, text, quote, out),
            Place::Continuation { prefix, quote: nested } if *nested > 0 => {
                out.push(Chunk {
                    nest: prefix.clone(),
                    quote,
                    group: 0,
                    first: String::new(),
                    rest: String::new(),
                    text,
                    tight: false,
                    kind,
                });
            }
            Place::Continuation { .. } => {
                let p = place.content_prefix();
                out.push(Chunk {
                    nest: String::new(),
                    quote,
                    group: 0,
                    first: p.clone(),
                    rest: p,
                    text,
                    tight: false,
                    kind,
                });
            }
            Place::None => {
                out.push(Chunk {
                    nest: String::new(),
                    quote,
                    group: 0,
                    first: String::new(),
                    rest: String::new(),
                    text,
                    tight: false,
                    kind,
                });
            }
        }
    }

    fn push_item(&mut self, para: &Para, place: &Place, text: String, quote: u8, out: &mut Out) {
        let Place::Item { parent, marker, separate, fresh } = place else { return };
        if *separate {
            out.push(Chunk {
                nest: String::new(),
                quote,
                group: 0,
                first: parent.clone(),
                rest: parent.clone(),
                text: "<!-- -->".into(),
                tight: false,
                kind: Kind::Other,
            });
        }
        let tight = !*separate
            && !*fresh
            && out.chunks.last().is_some_and(|c| c.kind == Kind::Item && c.quote == quote);
        let width = marker.split(' ').next().unwrap_or("-").len() + 1;
        let rest = format!("{parent}{}", " ".repeat(width));
        let body = if text.is_empty() { marker.trim_end().to_owned() } else { format!("{marker}{text}") };
        let _ = para;
        out.push(Chunk {
            nest: String::new(),
            quote,
            group: 0,
            first: parent.clone(),
            rest,
            text: body,
            tight,
            kind: Kind::Item,
        });
    }

    fn flush_code(&mut self, out: &mut Out) {
        let Some(mut code) = out.code.take() else { return };
        while code.lines.last().is_some_and(String::is_empty) {
            code.lines.pop();
        }
        while code.lines.first().is_some_and(String::is_empty) {
            code.lines.remove(0);
        }
        if code.lines.is_empty() {
            return;
        }
        let body = code.lines.join("\n");
        let longest = body
            .split('\n')
            .map(|l| l.trim_start().chars().take_while(|c| *c == '`').count())
            .max()
            .unwrap_or(0);
        let fence = "`".repeat(longest.max(2) + 1);
        let text = format!("{fence}\n{body}\n{fence}");
        let group = code.group;
        self.counts.code_blocks += 1;
        let quote = code.quote;
        if quote > 0 && !(out.quote_open && out.group == group) {
            out.quote_open = false;
        }
        out.push(Chunk {
            nest: code.nest,
            quote,
            group: 0,
            first: code.prefix.clone(),
            rest: code.prefix,
            text,
            tight: false,
            kind: Kind::Code,
        });
    }

    /// The indent of one quote level: the Quote style's, else 480 twips.
    fn quote_step(&self) -> i32 {
        let styles = &self.doc.styles;
        styles
            .map
            .values()
            .filter(|s| styles.role(Some(&s.id)) == Role::Quote)
            .filter_map(|s| styles.para_indent(Some(&s.id)))
            .find(|i| *i > 0)
            .unwrap_or(480)
    }

    fn quote_depth(&self, para: &Para) -> u8 {
        let step = self.quote_step().max(1);
        if para.role == Role::Quote {
            let base = para.base_indent;
            if base > 0 && para.indent > base + base / 2 && para.num.is_none() {
                return ((para.indent as f32 / base as f32).round() as u8).clamp(1, 6);
            }
            return 1;
        }
        if para.is_code() {
            let extra = para.indent - para.base_indent;
            if extra >= step * 3 / 4 && para.num.is_none() {
                return ((extra as f32 / step as f32).round() as u8).clamp(1, 6);
            }
            return 0;
        }
        if para.border_left && para.indent > 0 && para.num.is_none() && para.role == Role::Normal {
            return 1;
        }
        0
    }

    /// Where a paragraph goes relative to the open lists; updates the list stack.
    fn list_place(&mut self, para: &Para, out: &mut Out) -> Place {
        let task = para.line.checkbox;
        if para.num.is_none() && task.is_none() {
            if out.list.is_empty() {
                return Place::None;
            }
            let eff = if para.is_code() { para.indent - para.base_indent } else { para.indent };
            let step = self.quote_step().max(1);
            let quoted = para.role == Role::Quote || para.is_code();
            let continuation = (para.role == Role::ListParagraph || eff > 0)
                && !matches!(para.role, Role::Caption | Role::Figure);
            if !continuation {
                out.list.clear();
                return Place::None;
            }
            // The deepest open level whose text this paragraph lines up with; a
            // quote or code block inside an item sits further in.
            let level = out
                .list
                .iter()
                .rev()
                .find(|l| {
                    if quoted && para.role == Role::Quote {
                        l.indent + step * 3 / 4 <= eff
                    } else {
                        l.indent <= eff + 120
                    }
                })
                .cloned();
            match level {
                Some(l) => {
                    while out.list.last().is_some_and(|x| x.depth > l.depth) {
                        out.list.pop();
                    }
                    let extra = eff - l.indent;
                    let quote = if quoted && extra >= step * 3 / 4 {
                        ((extra as f32 / step as f32).round() as u8).clamp(1, 6)
                    } else if para.role == Role::Quote {
                        1
                    } else {
                        0
                    };
                    Place::Continuation { prefix: l.prefix, quote }
                }
                None if para.role == Role::ListParagraph => {
                    let l = out.list[0].clone();
                    out.list.truncate(1);
                    Place::Continuation { prefix: l.prefix, quote: 0 }
                }
                None => {
                    out.list.clear();
                    Place::None
                }
            }
        } else {
            self.list_item(para, out)
        }
    }

    fn list_item(&mut self, para: &Para, out: &mut Out) -> Place {
        let task = para.line.checkbox;
        self.counts.lists += usize::from(out.list.is_empty());
        let (depth, num, ordered, number) = match &para.num {
            Some((id, ilvl, level)) => {
                // List instances of one abstract list share its counters, as in
                // Word; an instance with a start override restarts the level
                // the first time it is used.
                let key_base = self.doc.numbering.abstract_of(id).unwrap_or(id).to_owned();
                if self.doc.numbering.has_start_override(id, *ilvl)
                    && self.restarted.insert((id.clone(), *ilvl))
                {
                    self.counters.remove(&(key_base.clone(), *ilvl));
                }
                for deeper in ilvl + 1..10 {
                    self.counters.remove(&(key_base.clone(), deeper));
                }
                let n = self.counters.entry((key_base, *ilvl)).or_insert(level.start.saturating_sub(1));
                *n += 1;
                let bullet_task =
                    !level.ordered() && task.is_none() && level.text.starts_with(['☐', '☑', '□', '■']);
                let _ = bullet_task;
                (*ilvl, Some(id.clone()), level.ordered(), *n)
            }
            None => {
                // A task item without numbering: its depth follows its indent.
                let depth = match out.list.iter().rev().find(|l| l.indent <= para.indent + 60) {
                    Some(l) if l.indent + 200 < para.indent => l.depth + 1,
                    Some(l) => l.depth,
                    None => 0,
                };
                (depth, None, false, 1)
            }
        };
        let mut separate = false;
        let mut fresh = false;
        while let Some(top) = out.list.last() {
            if top.depth > depth {
                out.list.pop();
            } else if top.depth == depth {
                // A bullet list right after a numbered one (or the reverse)
                // is a new list: keep a blank line between them.
                fresh = top.ordered != ordered;
                // Two ordered lists in a row would merge in Markdown.
                if top.ordered
                    && ordered
                    && top.num != num
                    && number == para.num.as_ref().map_or(1, |n| n.2.start)
                {
                    separate = true;
                }
                out.list.pop();
                break;
            } else {
                break;
            }
        }
        let parent = out.list.last().map(|l| l.prefix.clone()).unwrap_or_default();
        let mut marker = if ordered { format!("{number}. ") } else { "- ".to_owned() };
        if let Some(checked) = task {
            marker.push_str(if checked { "[x] " } else { "[ ] " });
        }
        let width = if ordered { format!("{number}.").len() + 1 } else { 2 };
        let prefix = format!("{parent}{}", " ".repeat(width));
        out.list.push(ListLevel { depth, num, ordered, indent: para.indent, prefix });
        Place::Item { parent, marker, separate, fresh }
    }

    fn is_figure_paragraph(&self, n: Node) -> bool {
        is_w(n, "p")
            && n.descendants().any(|d| matches!(d.tag_name().name(), "drawing" | "imagedata" | "pict"))
            && n.descendants().filter(|t| is_w(*t, "t")).all(|t| t.text().is_none_or(|x| x.trim().is_empty()))
    }

    // ----- inline content ---------------------------------------------------

    fn visible(&self) -> bool {
        self.fields.iter().all(|f| {
            f.separated && !matches!(f.kind, FieldKind::Toc | FieldKind::Hidden | FieldKind::NoteRef(_))
        })
    }

    /// Whether the fields enclosing the innermost one show their results.
    fn visible_below_top(&self) -> bool {
        let n = self.fields.len().saturating_sub(1);
        self.fields[..n].iter().all(|f| {
            f.separated && !matches!(f.kind, FieldKind::Toc | FieldKind::Hidden | FieldKind::NoteRef(_))
        })
    }

    fn current_link(&self, line: &Line) -> Option<String> {
        self.fields
            .iter()
            .rev()
            .find_map(|f| if let FieldKind::Hyperlink(u) = &f.kind { Some(u.clone()) } else { None })
            .or_else(|| line.link.clone())
    }

    pub(super) fn inline_children(&mut self, n: Node, line: &mut Line, para_run: RunProps) -> Result<()> {
        if !self.enter() {
            return Ok(());
        }
        for c in n.children().filter(|c| c.is_element()) {
            self.inline(c, line, para_run)?;
        }
        self.leave();
        Ok(())
    }

    fn inline(&mut self, c: Node, line: &mut Line, para_run: RunProps) -> Result<()> {
        match c.tag_name().name() {
            "r" if c.tag_name().namespace() != Some(MATH) => self.run(c, line, para_run)?,
            "hyperlink" => {
                let target = if let Some(id) = c.attribute((R, "id")).or_else(|| c.attribute("id")) {
                    self.doc.relationship(&self.part, id).map(|r| {
                        let anchor = wattr(c, "anchor").map(|a| format!("#{a}")).unwrap_or_default();
                        format!("{}{anchor}", r.target)
                    })
                } else {
                    wattr(c, "anchor")
                        .map(|a| format!("#{}", self.anchors.get(a).cloned().unwrap_or_else(|| a.to_owned())))
                };
                let inherited = line.link.clone();
                let saved = std::mem::replace(&mut line.link, target.or(inherited));
                self.inline_children(c, line, para_run)?;
                line.link = saved;
            }
            "fldSimple" => {
                let instr = wattr(c, "instr").unwrap_or("");
                let kind = self.field_kind(instr);
                match &kind {
                    FieldKind::Toc => line.toc = true,
                    FieldKind::Seq => line.seq = true,
                    _ => {}
                }
                if let FieldKind::NoteRef(label) = kind {
                    self.push_raw(line, format!("[^{label}]"), format!("<sup>{label}</sup>"), Fmt::default());
                    line.other += 1;
                    return Ok(());
                }
                if matches!(kind, FieldKind::Toc | FieldKind::Hidden) {
                    return Ok(());
                }
                self.fields.push(Field { instr: instr.to_owned(), separated: true, kind, checkbox: None });
                let r = self.inline_children(c, line, para_run);
                self.fields.pop();
                r?;
            }
            "ins" | "moveTo" => {
                self.tracked();
                if self.accept {
                    self.inline_children(c, line, para_run)?;
                }
            }
            "del" | "moveFrom" => {
                self.tracked();
                if !self.accept {
                    self.inline_children(c, line, para_run)?;
                }
            }
            "smartTag" | "customXml" | "dir" | "bdo" | "Choice" => self.inline_children(c, line, para_run)?,
            "sdt" => {
                let pr = wchild(c, "sdtPr");
                if let Some(cb) = pr.and_then(|p| p.children().find(|x| x.tag_name().name() == "checkbox")) {
                    let checked = cb
                        .children()
                        .find(|x| x.tag_name().name() == "checked")
                        .and_then(|x| {
                            x.attributes()
                                .find(|a| a.name() == "val")
                                .map(|a| a.value() == "1" || a.value() == "true")
                        })
                        .unwrap_or(false);
                    if line.segs.iter().all(|s| matches!(&s.piece, Piece::Text(t) if t.trim().is_empty())) {
                        line.checkbox = Some(checked);
                    } else {
                        self.push_text(line, if checked { "☑" } else { "☐" }, Fmt::default());
                    }
                    return Ok(());
                }
                if let Some(content) = wchild(c, "sdtContent") {
                    self.inline_children(content, line, para_run)?;
                }
            }
            "oMath" | "oMathPara" => {
                if !self.visible() {
                    return Ok(());
                }
                let display = c.tag_name().name() == "oMathPara";
                if let Some(tex) = omml_to_tex(c) {
                    self.push_math(line, tex, display)
                }
            }
            "AlternateContent" => {
                let choice = c.children().find(|x| x.tag_name().name() == "Choice");
                let fallback = c.children().find(|x| x.tag_name().name() == "Fallback");
                let use_fallback =
                    choice.is_some_and(|ch| unrepresentable(ch)) && fallback.is_some_and(|f| has_picture(f));
                if let Some(x) = if use_fallback { fallback } else { choice.or(fallback) } {
                    self.inline_children(x, line, para_run)?;
                }
            }
            "commentReference" => self.comment(c, line),
            "pPr"
            | "bookmarkStart"
            | "bookmarkEnd"
            | "proofErr"
            | "commentRangeStart"
            | "commentRangeEnd"
            | "permStart"
            | "permEnd"
            | "rPr"
            | "lastRenderedPageBreak" => {}
            "subDoc" => self.issue(Severity::Lossy, "a linked subdocument was left out", None),
            _ => {
                // Unknown inline wrapper: look inside for runs.
                if c.children().any(|x| is_w(x, "r")) {
                    self.inline_children(c, line, para_run)?;
                }
            }
        }
        Ok(())
    }

    fn tracked(&mut self) {
        if !self.tracked_reported {
            self.tracked_reported = true;
            let what = if self.accept { "accepted" } else { "rejected" };
            self.issue(Severity::Approximate, format!("tracked changes were {what}"), None);
        }
    }

    fn comment(&mut self, c: Node, line: &Line) {
        let id = wattr(c, "id").unwrap_or("");
        let text = self.comments.get(id).cloned().unwrap_or_default();
        let at = line
            .visible_text()
            .trim()
            .chars()
            .rev()
            .take(20)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<String>();
        self.issue(
            Severity::Info,
            format!("comment not converted: {}", text.chars().take(120).collect::<String>()),
            Some(at),
        );
    }

    fn push_text(&mut self, line: &mut Line, text: &str, fmt: Fmt) {
        if text.is_empty() {
            return;
        }
        let link = self.current_link(line);
        line.segs.push(Seg { fmt, link, piece: Piece::Text(text.to_owned()) });
    }

    fn push_raw(&mut self, line: &mut Line, md: String, html: String, fmt: Fmt) {
        let link = self.current_link(line);
        line.segs.push(Seg { fmt, link, piece: Piece::Raw { md, html } });
    }

    fn push_math(&mut self, line: &mut Line, tex: String, display: bool) {
        self.counts.equations += 1;
        line.maths.push((tex.clone(), display));
        let md = if display { format!("$${tex}$$") } else { format!("${tex}$") };
        self.push_raw(line, md.clone(), md, Fmt::default());
    }

    fn run_format(&self, rpr: Option<Node>, para_run: RunProps) -> (Fmt, bool, bool, CharRole) {
        let styles = &self.doc.styles;
        let rstyle = rpr.and_then(|r| wval(r, "rStyle"));
        let role = rstyle.map(|s| styles.char_role(s)).unwrap_or(CharRole::Plain);
        let char_props = rstyle.map(|s| styles.char_props(s)).unwrap_or_default();
        let direct = rpr.map(RunProps::parse).unwrap_or_default();
        let eff = direct.over(char_props);
        let fmt = Fmt {
            bold: role == CharRole::Strong
                || (role != CharRole::Strong && eff.bold == Some(true) && para_run.bold != Some(true)),
            italic: role == CharRole::Emphasis || (eff.italic == Some(true) && para_run.italic != Some(true)),
            strike: eff.strike == Some(true),
            underline: eff.underline == Some(true)
                && role != CharRole::Hyperlink
                && para_run.underline != Some(true),
            highlight: eff.highlight == Some(true) && role != CharRole::Code && eff.mono != Some(true),
            sup: eff.vert == Some(Vert::Super) && role != CharRole::NoteReference,
            sub: eff.vert == Some(Vert::Sub),
            code: role == CharRole::Code || eff.mono == Some(true),
        };
        let mono = fmt.code || para_run.mono == Some(true);
        let hidden = eff.hidden == Some(true);
        (fmt, mono, hidden, role)
    }

    fn run(&mut self, r: Node, line: &mut Line, para_run: RunProps) -> Result<()> {
        let (fmt, mono, hidden, _role) = self.run_format(wchild(r, "rPr"), para_run);
        for c in r.children().filter(|c| c.is_element()) {
            let name = c.tag_name().name();
            match name {
                "fldChar" => self.field_char(c, line),
                "instrText" => {
                    if let Some(f) = self.fields.last_mut()
                        && !f.separated
                    {
                        f.instr.push_str(c.text().unwrap_or(""));
                    }
                }
                _ if !self.visible() => {}
                _ if hidden => {}
                "t" | "delText" => {
                    if name == "delText" && self.accept {
                        continue;
                    }
                    let text = c.text().unwrap_or("");
                    self.text(line, text, fmt, mono);
                }
                "tab" | "ptab" => self.text(line, "\t", fmt, mono),
                "br" | "cr" => match wattr(c, "type") {
                    Some("page") => {
                        if line.visible_text().trim().is_empty() && line.images == 0 {
                            line.break_before = true;
                        } else {
                            line.break_after = true;
                        }
                    }
                    Some("column") => {}
                    _ => {
                        line.code.push('\n');
                        line.segs.push(Seg { fmt: Fmt::default(), link: None, piece: Piece::Break });
                    }
                },
                "noBreakHyphen" => self.text(line, "\u{2011}", fmt, mono),
                "softHyphen" => {}
                "sym" => {
                    let font = wattr(c, "font").unwrap_or("");
                    let ch = wattr(c, "char")
                        .and_then(|h| u32::from_str_radix(h, 16).ok())
                        .and_then(|code| symbol_char(font, code));
                    match ch {
                        Some(ch) => self.text(line, &ch.to_string(), fmt, mono),
                        None => self.issue(
                            Severity::Approximate,
                            format!("a {font} symbol could not be converted"),
                            Some(line.visible_text().chars().take(20).collect()),
                        ),
                    }
                }
                "drawing" => self.drawing(c, line)?,
                "pict" => self.vml(c, line)?,
                "object" => self.object(c, line)?,
                "AlternateContent" => {
                    let choice = c.children().find(|x| x.tag_name().name() == "Choice");
                    let fallback = c.children().find(|x| x.tag_name().name() == "Fallback");
                    let use_fallback = choice.is_some_and(|ch| unrepresentable(ch))
                        && fallback.is_some_and(|f| has_picture(f));
                    let pick = if use_fallback { fallback } else { choice.or(fallback) };
                    if let Some(x) = pick {
                        for k in x.children().filter(|k| k.is_element()) {
                            match k.tag_name().name() {
                                "drawing" => self.drawing(k, line)?,
                                "pict" => self.vml(k, line)?,
                                "object" => self.object(k, line)?,
                                _ => {}
                            }
                        }
                    }
                }
                "footnoteReference" | "endnoteReference" => {
                    let kind = if name == "footnoteReference" { NoteKind::Foot } else { NoteKind::End };
                    if let Some(id) = wattr(c, "id") {
                        let label = self.note_label(kind, id);
                        self.push_raw(
                            line,
                            format!("[^{label}]"),
                            format!("<sup>{label}</sup>"),
                            Fmt::default(),
                        );
                        line.other += 1;
                    }
                }
                "commentReference" => self.comment(c, line),
                "ruby" => {
                    let base: String = wchild(c, "rubyBase")
                        .map(|b| b.descendants().filter(|t| is_w(*t, "t")).filter_map(|t| t.text()).collect())
                        .unwrap_or_default();
                    let top: String = wchild(c, "rt")
                        .map(|b| b.descendants().filter(|t| is_w(*t, "t")).filter_map(|t| t.text()).collect())
                        .unwrap_or_default();
                    let html = format!(
                        "<ruby>{}<rt>{}</rt></ruby>",
                        inline::html_escape(&base),
                        inline::html_escape(&top)
                    );
                    self.push_raw(line, html.clone(), html, fmt);
                    line.text_chars += base.chars().count();
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn text(&mut self, line: &mut Line, text: &str, fmt: Fmt, mono: bool) {
        let n = text.chars().filter(|c| !c.is_whitespace()).count();
        line.text_chars += n;
        if mono {
            line.mono_chars += n;
        }
        line.code.push_str(text);
        self.push_text(line, text, fmt);
    }

    fn field_char(&mut self, c: Node, line: &mut Line) {
        match wattr(c, "fldCharType") {
            Some("begin") => {
                let checkbox = c.descendants().find(|d| is_w(*d, "checkBox")).map(|cb| {
                    wchild(cb, "checked")
                        .or_else(|| wchild(cb, "default"))
                        .is_some_and(|v| wattr(v, "val").is_none_or(|x| x != "0" && x != "false"))
                });
                self.fields.push(Field {
                    instr: String::new(),
                    separated: false,
                    kind: FieldKind::Plain,
                    checkbox,
                });
            }
            Some("separate") => {
                if let Some(f) = self.fields.last().cloned() {
                    let kind = self.field_kind(&f.instr);
                    match kind {
                        FieldKind::Toc => line.toc = true,
                        FieldKind::Seq => line.seq = true,
                        FieldKind::NoteRef(label) if self.fields.len() == 1 || self.visible_below_top() => {
                            self.push_raw(
                                line,
                                format!("[^{label}]"),
                                format!("<sup>{label}</sup>"),
                                Fmt::default(),
                            );
                            line.other += 1;
                        }
                        _ => {}
                    }
                    if let Some(top) = self.fields.last_mut() {
                        top.kind = kind;
                        top.separated = true;
                    }
                }
            }
            Some("end") => {
                if let Some(f) = self.fields.pop()
                    && !f.separated
                {
                    // A field without a result, e.g. FORMCHECKBOX or a TOC whose result is missing.
                    let kind = self.field_kind(&f.instr);
                    if kind == FieldKind::Toc {
                        line.toc = true;
                    }
                    if kind == FieldKind::Checkbox || f.checkbox.is_some() {
                        let checked = f.checkbox.unwrap_or(false);
                        if line.visible_text().trim().is_empty() {
                            line.checkbox = Some(checked);
                        } else {
                            self.push_text(line, if checked { "☑" } else { "☐" }, Fmt::default());
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn field_kind(&mut self, instr: &str) -> FieldKind {
        let words = field_words(instr);
        let Some(first) = words.first() else { return FieldKind::Plain };
        match first.to_ascii_uppercase().as_str() {
            "HYPERLINK" => {
                let mut url = None;
                let mut anchor = None;
                let mut k = 1;
                while k < words.len() {
                    match words[k].as_str() {
                        "\\l" => {
                            anchor = words.get(k + 1).cloned();
                            k += 2;
                        }
                        "\\o" | "\\t" => k += 2,
                        w if w.starts_with('\\') => k += 1,
                        w => {
                            url.get_or_insert_with(|| w.to_owned());
                            k += 1;
                        }
                    }
                }
                let anchor = anchor.map(|a| self.anchors.get(&a).cloned().unwrap_or(a));
                match (url, anchor) {
                    (Some(u), Some(a)) => FieldKind::Hyperlink(format!("{u}#{a}")),
                    (Some(u), None) => FieldKind::Hyperlink(u),
                    (None, Some(a)) => FieldKind::Hyperlink(format!("#{a}")),
                    (None, None) => FieldKind::Plain,
                }
            }
            "TOC" => FieldKind::Toc,
            "XE" | "TC" | "RD" | "PRIVATE" | "ADVANCE" | "SET" => FieldKind::Hidden,
            "FORMCHECKBOX" => FieldKind::Checkbox,
            "NOTEREF" => match words.get(1).and_then(|b| self.note_bookmarks.get(b)).cloned() {
                Some((kind, id)) => FieldKind::NoteRef(self.note_label(kind, &id)),
                None => FieldKind::Plain,
            },
            "SEQ" => FieldKind::Seq,
            "ADDIN" => {
                self.issue(Severity::Approximate, "a citation or add-in field was kept as its text", None);
                FieldKind::Plain
            }
            _ => FieldKind::Plain,
        }
    }

    fn note_label(&mut self, kind: NoteKind, id: &str) -> usize {
        if let Some(l) = self.note_labels.get(&(kind, id.to_owned())) {
            return *l;
        }
        self.notes.push((kind, id.to_owned()));
        let label = self.notes.len();
        self.note_labels.insert((kind, id.to_owned()), label);
        label
    }

    /// `[^n]: …` for every note referenced so far, in reference order.
    pub fn note_definitions(&mut self) -> Result<String> {
        let doc = self.doc;
        let foot =
            doc.footnotes.as_ref().and_then(|(p, x)| Some((p.clone(), roxmltree::Document::parse(x).ok()?)));
        let end =
            doc.endnotes.as_ref().and_then(|(p, x)| Some((p.clone(), roxmltree::Document::parse(x).ok()?)));
        let mut out = Vec::new();
        let mut i = 0;
        let saved_part = self.part.clone();
        let saved_fields = std::mem::take(&mut self.fields);
        while i < self.notes.len() {
            let (kind, id) = self.notes[i].clone();
            i += 1;
            let (src, tag) = match kind {
                NoteKind::Foot => (&foot, "footnote"),
                NoteKind::End => (&end, "endnote"),
            };
            let label = self.note_labels[&(kind, id.clone())];
            let Some((part, tree)) = src else {
                self.issue(Severity::Lossy, format!("note {label} has no text in the package"), None);
                out.push(format!("[^{label}]: "));
                continue;
            };
            let Some(note) = tree
                .root_element()
                .children()
                .find(|n| is_w(*n, tag) && wattr(*n, "id") == Some(id.as_str()))
            else {
                self.issue(Severity::Lossy, format!("note {label} has no text in the package"), None);
                out.push(format!("[^{label}]: "));
                continue;
            };
            self.part = part.clone();
            let kids: Vec<Node> = note.children().filter(|c| c.is_element()).collect();
            let body = self.blocks(&kids)?;
            self.counts.footnotes += 1;
            let mut def = format!("[^{label}]: ");
            for (k, l) in body.trim().split('\n').enumerate() {
                if k > 0 {
                    def.push('\n');
                    if !l.is_empty() {
                        def.push_str("    ");
                    }
                }
                def.push_str(l);
            }
            out.push(def);
        }
        self.part = saved_part;
        self.fields = saved_fields;
        Ok(out.join("\n\n"))
    }

    // ----- pictures ---------------------------------------------------------

    fn picture_markdown(&mut self, rel_id: &str, alt: &str, display_w: Option<f32>, line: &mut Line) -> bool {
        let Some(rel) = self.doc.relationship(&self.part, rel_id).cloned() else {
            self.issue(Severity::Lossy, "a picture refers to a missing part", Some(alt.to_owned()));
            return false;
        };
        if rel.external {
            let url = rel.target.clone();
            let label = if alt.is_empty() { "linked picture".to_owned() } else { alt.to_owned() };
            self.issue(
                Severity::Info,
                format!("a linked picture was kept as a link and not downloaded: {url}"),
                None,
            );
            let md = format!("[{}]({})", escape_alt(&label), inline::link_target(&url));
            let html =
                format!("<a href=\"{}\">{}</a>", inline::html_escape(&url), inline::html_escape(&label));
            self.push_raw(line, md, html, Fmt::default());
            line.other += 1;
            return true;
        }
        let Some(bytes) = self.doc.media.get(&rel.target) else {
            self.issue(
                Severity::Lossy,
                format!("picture {} is missing or too large", rel.target),
                Some(alt.to_owned()),
            );
            return false;
        };
        let ext = sniff(bytes).unwrap_or("bin");
        if !web_format(ext) {
            self.issue(
                Severity::Approximate,
                format!("picture {} is {ext}, which Typora cannot show", rel.target),
                Some(alt.to_owned()),
            );
        }
        let path = match self.assets.store(&rel.target, bytes) {
            Ok(p) => p,
            Err(e) => {
                self.issue(Severity::Lossy, format!("picture {} was not saved: {e}", rel.target), None);
                return false;
            }
        };
        let natural = imagesize::blob_size(bytes).ok().map(|s| s.width as f32 * 0.75);
        // A picture narrower than its natural size, and not just fitted to the
        // text width, was scaled on purpose.
        let zoom = match (display_w, natural) {
            (Some(d), Some(n))
                if n > 0.0 && d < n * 0.9 && self.doc.text_width.is_none_or(|t| d < t * 0.85) =>
            {
                Some((d / n * 100.0).round().clamp(1.0, 100.0))
            }
            _ => None,
        };
        let src = inline::link_target(&path);
        let md = match zoom {
            Some(z) => format!(
                "<img src=\"{}\" alt=\"{}\" style=\"zoom:{z}%;\" />",
                inline::html_escape(&path),
                inline::html_escape(alt)
            ),
            None => format!("![{}]({src})", escape_alt(alt)),
        };
        let html =
            format!("<img src=\"{}\" alt=\"{}\">", inline::html_escape(&path), inline::html_escape(alt));
        if zoom.is_some() {
            line.zoomed.push((md.clone(), format!("![{}]({src})", escape_alt(alt))));
        }
        self.push_raw(line, md, html, Fmt::default());
        line.images += 1;
        self.counts.images += 1;
        true
    }

    fn drawing(&mut self, d: Node, line: &mut Line) -> Result<()> {
        let holder =
            d.children().find(|c| c.is_element() && matches!(c.tag_name().name(), "inline" | "anchor"));
        let Some(holder) = holder else { return Ok(()) };
        let doc_pr = holder.children().find(|c| c.tag_name().name() == "docPr");
        let alt = doc_pr
            .and_then(|p| {
                p.attribute("descr")
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| p.attribute("title").filter(|s| !s.trim().is_empty()))
            })
            .unwrap_or("")
            .trim()
            .to_owned();
        let alt = if generic_alt(&alt) { String::new() } else { alt };
        let width = holder
            .children()
            .find(|c| c.tag_name().name() == "extent")
            .and_then(|e| e.attribute("cx"))
            .and_then(|v| v.parse::<f32>().ok())
            .map(|emu| emu / 12700.0);
        let data = holder.descendants().find(|c| c.tag_name().name() == "graphicData");
        let uri = data.and_then(|g| g.attribute("uri")).unwrap_or("");
        if uri.ends_with("/picture")
            || data.is_some_and(|g| g.descendants().any(|x| x.tag_name().name() == "pic"))
                && !uri.contains("chart")
        {
            let mut done = false;
            for pic in data.into_iter().flat_map(|g| g.descendants()).filter(|x| {
                x.tag_name().name() == "pic" && x.children().any(|k| k.tag_name().name() == "blipFill")
            }) {
                if let Some(blip) = pic.descendants().find(|b| b.tag_name().name() == "blip") {
                    done |= self.blip(blip, &alt, width, line);
                }
            }
            if !done && !uri.ends_with("/picture") {
                self.shapes(data.unwrap(), &alt, line)?;
            }
            return Ok(());
        }
        if uri.contains("chart") {
            self.placeholder(line, "chart", &alt);
            return Ok(());
        }
        if uri.contains("diagram") {
            self.placeholder(line, "SmartArt diagram", &alt);
            return Ok(());
        }
        if let Some(data) = data {
            self.shapes(data, &alt, line)?;
        }
        Ok(())
    }

    fn blip(&mut self, blip: Node, alt: &str, width: Option<f32>, line: &mut Line) -> bool {
        let svg = blip
            .descendants()
            .find(|x| x.tag_name().name() == "svgBlip")
            .and_then(|s| s.attribute((R, "embed")));
        if let Some(id) = svg
            && self.picture_markdown(id, alt, width, line)
        {
            return true;
        }
        if let Some(id) = blip.attribute((R, "embed")).filter(|s| !s.is_empty()) {
            return self.picture_markdown(id, alt, width, line);
        }
        if let Some(id) = blip.attribute((R, "link")).filter(|s| !s.is_empty()) {
            return self.picture_markdown(id, alt, width, line);
        }
        false
    }

    /// Shapes, groups and canvases: their pictures and the text of their text boxes.
    fn shapes(&mut self, data: Node, alt: &str, line: &mut Line) -> Result<()> {
        let mut found = false;
        for pic in data.descendants().filter(|x| {
            x.tag_name().name() == "pic" && x.children().any(|k| k.tag_name().name() == "blipFill")
        }) {
            if let Some(blip) = pic.descendants().find(|b| b.tag_name().name() == "blip") {
                found |= self.blip(blip, alt, None, line);
            }
        }
        let boxes: Vec<Node> = data
            .descendants()
            .filter(|x| is_w(*x, "txbxContent") && !x.ancestors().skip(1).any(|a| is_w(a, "txbxContent")))
            .collect();
        for b in boxes {
            self.text_box(b, line)?;
            found = true;
        }
        if !found {
            let shape = data
                .descendants()
                .any(|x| x.tag_name().namespace() == Some(WPS) || x.tag_name().name() == "wsp");
            if shape {
                self.issue(Severity::Info, "a drawing shape without text was left out", None);
            } else {
                self.placeholder(line, "drawing", alt);
            }
        }
        Ok(())
    }

    fn text_box(&mut self, content: Node, line: &mut Line) -> Result<()> {
        let kids: Vec<Node> = content.children().filter(|c| c.is_element()).collect();
        let saved = std::mem::take(&mut self.fields);
        let md = self.blocks(&kids)?;
        self.fields = saved;
        if !md.trim().is_empty() {
            self.issue(
                Severity::Approximate,
                "a text box became ordinary paragraphs",
                Some(md.trim().chars().take(24).collect()),
            );
            line.floating.push(md);
        }
        Ok(())
    }

    fn placeholder(&mut self, line: &mut Line, what: &str, alt: &str) {
        let label = if alt.is_empty() { what.to_owned() } else { format!("{what}: {alt}") };
        self.issue(
            Severity::Lossy,
            format!("a {what} cannot be represented in Markdown; a placeholder stands in its place"),
            Some(alt.to_owned()),
        );
        let md = format!("**[{}]**", escape_alt(&label));
        let html = format!("<strong>[{}]</strong>", inline::html_escape(&label));
        self.push_raw(line, md, html, Fmt::default());
        line.other += 1;
    }

    /// VML pictures (`w:pict`), used by older documents and as fallbacks.
    fn vml(&mut self, pict: Node, line: &mut Line) -> Result<()> {
        let mut found = false;
        for img in pict.descendants().filter(|x| x.tag_name().name() == "imagedata") {
            let id = img
                .attribute((R, "id"))
                .or_else(|| img.attribute((R, "pict")))
                .or_else(|| img.attribute((R, "href")));
            let alt = img
                .attribute("title")
                .or_else(|| img.parent().and_then(|s| s.attribute("alt")))
                .unwrap_or("")
                .to_owned();
            if let Some(id) = id {
                found |= self.picture_markdown(id, &alt, None, line);
            }
        }
        let boxes: Vec<Node> = pict.descendants().filter(|x| is_w(*x, "txbxContent")).collect();
        for b in boxes {
            self.text_box(b, line)?;
            found = true;
        }
        if !found
            && pict.descendants().any(|x| x.tag_name().name() == "rect" || x.tag_name().name() == "line")
        {
            // `<v:rect o:hr="t">` is a horizontal rule in old documents.
            if pict.descendants().any(|x| x.attributes().any(|a| a.name() == "hr" && a.value() == "t")) {
                self.push_raw(line, "<hr>".into(), "<hr>".into(), Fmt::default());
                line.other += 1;
            }
        }
        Ok(())
    }

    /// Embedded OLE objects: their preview picture, if any.
    fn object(&mut self, obj: Node, line: &mut Line) -> Result<()> {
        let before = line.images;
        self.vml(obj, line)?;
        for d in obj.children().filter(|c| is_w(*c, "drawing")) {
            self.drawing(d, line)?;
        }
        if line.images > before {
            self.issue(Severity::Approximate, "an embedded object was kept as its preview picture", None);
        } else {
            self.placeholder(line, "embedded object", "");
        }
        Ok(())
    }
}

pub(super) const PAGE_BREAK: &str = "<div style=\"page-break-after: always\"></div>";
pub(super) const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MATH: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";

#[derive(Debug)]
enum Place {
    None,
    Item { parent: String, marker: String, separate: bool, fresh: bool },
    Continuation { prefix: String, quote: u8 },
}

impl Place {
    fn content_prefix(&self) -> String {
        match self {
            Place::None => String::new(),
            Place::Item { parent, marker, .. } => {
                let width = marker.split(' ').next().unwrap_or("-").len() + 1;
                format!("{parent}{}", " ".repeat(width))
            }
            Place::Continuation { prefix, .. } => prefix.clone(),
        }
    }
}

fn has_picture(n: Node) -> bool {
    n.descendants().any(|d| matches!(d.tag_name().name(), "imagedata" | "blip"))
}

/// Charts, SmartArt and canvases without pictures: prefer the fallback.
fn unrepresentable(n: Node) -> bool {
    let uri_bad = n.descendants().filter(|d| d.tag_name().name() == "graphicData").any(|g| {
        let u = g.attribute("uri").unwrap_or("");
        u.contains("chart") || u.contains("diagram")
    });
    uri_bad
        || (!has_picture(n)
            && !n.descendants().any(|d| is_w(d, "txbxContent"))
            && !n.descendants().any(|d| d.tag_name().name() == "oMath"))
}

fn field_words(instr: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in instr.chars() {
        match c {
            '"' => {
                if quoted {
                    out.push(std::mem::take(&mut cur));
                }
                quoted = !quoted;
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// A character of a symbol font (`w:sym`).
fn symbol_char(font: &str, code: u32) -> Option<char> {
    let code = if code >= 0xF000 { code - 0xF000 } else { code };
    let f = font.to_lowercase();
    if f.contains("wingdings") {
        return Some(match code {
            0xA8 | 0x6F => '☐',
            0xFE | 0xFD => '☑',
            0xFB => '☒',
            0xFC => '✓',
            0xD8 => '➢',
            0x9F | 0x6C => '●',
            0xA7 => '▪',
            0x76 => '❖',
            0xE0 => '→',
            0xE8 => '➔',
            _ => return None,
        });
    }
    if f.contains("symbol") {
        const GREEK: &str = "ΑΒΧΔΕΦΓΗΙϑΚΛΜΝΟΠΘΡΣΤΥςΩΞΨΖ";
        const GREEK_LOWER: &str = "αβχδεφγηιϕκλμνοπθρστυϖωξψζ";
        return Some(match code {
            0x41..=0x5A => GREEK.chars().nth((code - 0x41) as usize)?,
            0x61..=0x7A => GREEK_LOWER.chars().nth((code - 0x61) as usize)?,
            0xB7 => '•',
            0xB1 => '±',
            0xB4 => '×',
            0xB8 => '÷',
            0xA3 => '≤',
            0xB3 => '≥',
            0xB9 => '≠',
            0xBB => '≈',
            0xA5 => '∞',
            0xAE => '→',
            0xAC => '←',
            0xDE => '⇒',
            0xDB => '⇔',
            0xD6 => '√',
            0xE5 => '∑',
            0xF2 => '∫',
            0xB6 => '∂',
            0xD1 => '∇',
            0xCE => '∈',
            0xC7 => '∩',
            0xC8 => '∪',
            0x22 => '∀',
            0x24 => '∃',
            0xB0 => '°',
            c if c < 0x80 => char::from_u32(c)?,
            _ => return None,
        });
    }
    char::from_u32(code).filter(|c| !c.is_control())
}

fn strip_checkbox_glyph(segs: &mut [Seg]) -> Option<bool> {
    let first = segs.iter_mut().find(|s| !matches!(&s.piece, Piece::Text(t) if t.trim().is_empty()))?;
    let Piece::Text(t) = &mut first.piece else { return None };
    let trimmed = t.trim_start();
    let c = trimmed.chars().next()?;
    let checked = match c {
        '☐' | '□' => false,
        '☑' | '☒' | '■' => true,
        _ => return None,
    };
    *t = trimmed[c.len_utf8()..].trim_start_matches([' ', '\t', '\u{A0}', '\u{3000}']).to_owned();
    Some(checked)
}

/// Leading and trailing whitespace and breaks of a paragraph go.
fn trim_segs(segs: &mut Vec<Seg>) {
    while let Some(s) = segs.first_mut() {
        match &mut s.piece {
            Piece::Text(t) => {
                let n = t.trim_start().to_owned();
                if n.is_empty() {
                    segs.remove(0);
                } else {
                    *t = n;
                    break;
                }
            }
            Piece::Break => {
                segs.remove(0);
            }
            Piece::Raw { .. } => break,
        }
    }
    while let Some(s) = segs.last_mut() {
        match &mut s.piece {
            Piece::Text(t) => {
                let n = t.trim_end().to_owned();
                if n.is_empty() {
                    segs.pop();
                } else {
                    *t = n;
                    break;
                }
            }
            Piece::Break => {
                segs.pop();
            }
            Piece::Raw { .. } => break,
        }
    }
    // Tabs inside text become spaces; tab stops have no Markdown meaning.
    for s in segs.iter_mut() {
        if let Piece::Text(t) = &mut s.piece
            && t.contains('\t')
            && !s.fmt.code
        {
            *t = t.replace('\t', " ");
        }
    }
}

fn is_caption_text(text: &str) -> bool {
    let t = text.trim_start();
    ["图", "Figure", "Fig.", "Fig", "表", "Table", "Tab.", "圖", "Abbildung", "Tabelle"]
        .iter()
        .any(|p| t.starts_with(p))
}

fn is_table_caption(text: &str) -> bool {
    let t = text.trim_start();
    ["表", "Table", "Tab.", "Tabelle"].iter().any(|p| t.starts_with(p))
}

/// `图 1  标题` / `Figure 2: Title` → `标题` / `Title`.
fn caption_body(text: &str) -> String {
    let t = text.trim();
    for label in ["Figure", "Fig.", "Fig", "图", "圖", "Abbildung"] {
        if let Some(rest) = t.strip_prefix(label) {
            let rest = rest.trim_start_matches([' ', '\u{A0}', '\u{3000}', '\u{2003}']);
            let number: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '–'))
                .collect();
            if number.chars().any(|c| c.is_ascii_digit()) {
                let after = rest[number.len()..].trim_start_matches([
                    ' ', ':', '：', '.', '、', '\u{A0}', '\u{3000}', '\u{2003}', '-', '—',
                ]);
                return after.trim().to_owned();
            }
        }
    }
    t.to_owned()
}

/// Names that programs put in a picture's description: file names and paths,
/// "Picture 3", "图片 1".
fn generic_alt(alt: &str) -> bool {
    let lower = alt.to_lowercase();
    let file = [".png", ".jpg", ".jpeg", ".gif", ".bmp", ".svg", ".webp", ".tif", ".tiff", ".emf", ".wmf"]
        .iter()
        .any(|e| lower.ends_with(e))
        && (lower.contains('/') || lower.contains('\\') || !lower.contains(' '));
    let numbered = ["picture", "image", "图片", "图像", "grafik", "bild", "graphic", "drawing"]
        .iter()
        .any(|p| lower.strip_prefix(p).is_some_and(|rest| rest.trim().chars().all(|c| c.is_ascii_digit())));
    file || numbered
        || lower.starts_with("a picture containing")
        || lower.starts_with("description automatically generated")
}

fn escape_alt(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if matches!(c, '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(if c == '\n' { ' ' } else { c });
    }
    out
}

/// Put `alt` into the first picture of a figure line.
fn set_alt(text: &str, alt: &str) -> String {
    if let Some(start) = text.find("![")
        && let Some(end) = text[start..].find("](")
    {
        return format!("{}![{}{}", &text[..start], escape_alt(alt), &text[start + end..]);
    }
    if let Some(start) = text.find("alt=\"") {
        let rest = &text[start + 5..];
        if let Some(end) = rest.find('"') {
            return format!("{}alt=\"{}{}", &text[..start], inline::html_escape(alt), &rest[end..]);
        }
    }
    text.to_owned()
}

/// mdpack writes an alert as a quote paragraph holding only its bold label.
fn alert_label(para: &Para) -> Option<&'static str> {
    let text = para.line.visible_text();
    let all_bold = para
        .line
        .segs
        .iter()
        .all(|s| s.fmt.bold || matches!(&s.piece, Piece::Text(t) if t.trim().is_empty()));
    if !all_bold {
        return None;
    }
    let t = text.trim().trim_end_matches([':', '：']).to_lowercase();
    Some(match t.as_str() {
        "注" | "注意事项" | "note" => "NOTE",
        "提示" | "tip" => "TIP",
        "重要" | "important" => "IMPORTANT",
        "警告" | "warning" => "WARNING",
        "注意" | "小心" | "caution" => "CAUTION",
        _ => return None,
    })
}

fn yaml(s: &str) -> String {
    let special = s.is_empty()
        || s.starts_with([
            ' ', '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@',
            '`',
        ])
        || s.ends_with(' ')
        || s.contains(": ")
        || s.contains(" #")
        || matches!(s.to_lowercase().as_str(), "true" | "false" | "yes" | "no" | "null" | "~");
    if special { format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")) } else { s.to_owned() }
}

fn yaml_item(s: &str) -> String {
    if s.contains([',', '[', ']', '{', '}']) {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        yaml(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions_and_numbers() {
        assert_eq!(caption_body("图 1　系统结构"), "系统结构");
        assert_eq!(caption_body("Figure 2.1: Overview"), "Overview");
        assert_eq!(caption_body("Something"), "Something");
        assert_eq!(equation_number("（2.3）").as_deref(), Some("2.3"));
        assert_eq!(equation_number("(a)"), None);
        assert_eq!(set_alt("![](assets/a.png)", "x"), "![x](assets/a.png)");
    }

    #[test]
    fn fields() {
        assert_eq!(
            field_words(" HYPERLINK \"http://a b\" \\o \"tip\""),
            ["HYPERLINK", "http://a b", "\\o", "tip"]
        );
        assert_eq!(symbol_char("Wingdings", 0xF0FE), Some('☑'));
        assert_eq!(symbol_char("Symbol", 0xF061), Some('α'));
    }
}
