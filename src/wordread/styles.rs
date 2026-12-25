//! `styles.xml` and `numbering.xml`: what a paragraph or run *means*.
//!
//! Word, WPS and LibreOffice name built-in styles differently (`heading 1`,
//! `标题 1`, `Heading1`, a bare id `2` …) and often only the `basedOn` chain or an
//! outline level reveals that a paragraph is a heading. Everything here is
//! tolerant: missing or malformed parts give empty tables, never errors.

use std::collections::HashMap;

use roxmltree::Node;

pub(crate) const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";

/// `w:name` attribute of a WordprocessingML element.
pub(crate) fn wattr<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attribute((W, name)).or_else(|| n.attribute(name))
}

pub(crate) fn is_w(n: Node, name: &str) -> bool {
    n.is_element() && n.tag_name().name() == name && n.tag_name().namespace().is_none_or(|ns| ns == W)
}

pub(crate) fn wchild<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is_w(*c, name))
}

/// `w:val` of a child element.
pub(crate) fn wval<'a>(n: Node<'a, '_>, child: &str) -> Option<&'a str> {
    wchild(n, child).and_then(|c| wattr(c, "val"))
}

/// A toggle property such as `<w:b/>`, `<w:b w:val="0"/>`.
pub(crate) fn toggle(n: Node, child: &str) -> Option<bool> {
    let c = wchild(n, child)?;
    Some(match wattr(c, "val") {
        None => true,
        Some(v) => !matches!(v.to_ascii_lowercase().as_str(), "0" | "false" | "off" | "none"),
    })
}

pub(crate) fn twips(n: Node, attr: &str) -> Option<i32> {
    let v = wattr(n, attr)?;
    v.parse::<i32>().ok().or_else(|| v.parse::<f64>().ok().map(|f| f as i32))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vert {
    Baseline,
    Super,
    Sub,
}

/// Run formatting that maps onto Markdown. `None` means "not set here".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunProps {
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub strike: Option<bool>,
    pub underline: Option<bool>,
    pub vert: Option<Vert>,
    pub highlight: Option<bool>,
    pub mono: Option<bool>,
    pub hidden: Option<bool>,
}

impl RunProps {
    pub fn parse(rpr: Node) -> Self {
        let underline = wchild(rpr, "u").map(|u| wattr(u, "val").is_none_or(|v| v != "none"));
        let vert = wval(rpr, "vertAlign")
            .map(|v| match v {
                "superscript" => Vert::Super,
                "subscript" => Vert::Sub,
                _ => Vert::Baseline,
            })
            // LibreOffice writes raised or lowered text as a position shift.
            .or_else(|| {
                let pos: i32 = wval(rpr, "position")?.parse().ok()?;
                Some(match pos {
                    p if p > 0 => Vert::Super,
                    p if p < 0 => Vert::Sub,
                    _ => Vert::Baseline,
                })
            });
        let highlight = wval(rpr, "highlight").map(|v| v != "none").or_else(|| {
            let shd = wchild(rpr, "shd")?;
            let fill = wattr(shd, "fill").unwrap_or("auto");
            let val = wattr(shd, "val").unwrap_or("clear");
            Some(
                !(fill.eq_ignore_ascii_case("auto") || fill.eq_ignore_ascii_case("FFFFFF")) && val != "nil"
                    || matches!(val, "solid" | "pct50" | "pct25"),
            )
        });
        let mono = wchild(rpr, "rFonts").and_then(|f| {
            let font = wattr(f, "ascii").or_else(|| wattr(f, "hAnsi"))?;
            Some(is_monospace(font))
        });
        let strike = match (toggle(rpr, "strike"), toggle(rpr, "dstrike")) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(false) || b.unwrap_or(false)),
        };
        Self {
            bold: toggle(rpr, "b"),
            italic: toggle(rpr, "i"),
            strike,
            underline,
            vert,
            highlight,
            mono,
            hidden: toggle(rpr, "vanish"),
        }
    }

    /// `self` overrides `base` where set.
    pub fn over(self, base: Self) -> Self {
        Self {
            bold: self.bold.or(base.bold),
            italic: self.italic.or(base.italic),
            strike: self.strike.or(base.strike),
            underline: self.underline.or(base.underline),
            vert: self.vert.or(base.vert),
            highlight: self.highlight.or(base.highlight),
            mono: self.mono.or(base.mono),
            hidden: self.hidden.or(base.hidden),
        }
    }
}

pub fn is_monospace(font: &str) -> bool {
    let f = font.to_lowercase();
    ["mono", "courier", "consol", "code", "menlo", "monaco", "inconsolata", "typewriter", "fixedsys", "等宽"]
        .iter()
        .any(|k| f.contains(k))
        || matches!(f.as_str(), "hack" | "terminal" | "ocr a extended" | "lucida console")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StyleKind {
    #[default]
    Paragraph,
    Character,
    Table,
    Numbering,
}

/// What a paragraph style stands for, independent of its name's language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Title,
    Subtitle,
    Heading(u8),
    Code,
    Quote,
    Caption,
    Toc,
    TocHeading,
    ListParagraph,
    Rule,
    Spacer,
    Author,
    Abstract,
    Figure,
    Equation,
    NoteText,
    Normal,
}

/// Semantic role of a character style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CharRole {
    Strong,
    Emphasis,
    Code,
    Hyperlink,
    NoteReference,
    Plain,
}

#[derive(Debug, Clone, Default)]
pub struct Style {
    pub id: String,
    pub name: String,
    pub kind: StyleKind,
    pub based_on: Option<String>,
    pub outline: Option<u8>,
    pub num: Option<(String, u8)>,
    pub run: RunProps,
    pub indent_left: Option<i32>,
    pub border_bottom: bool,
    pub border_left: bool,
    pub shaded: bool,
    pub jc: Option<String>,
}

#[derive(Debug, Default)]
pub struct Styles {
    pub map: HashMap<String, Style>,
    pub default_paragraph: Option<String>,
    pub default_run: RunProps,
}

/// `Heading 1`, `heading1`, `标题 1`, `Überschrift 1` … → 1.
fn heading_level(name: &str) -> Option<u8> {
    let n: String = name
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .collect::<String>()
        .to_lowercase();
    for prefix in [
        "heading",
        "标题",
        "標題",
        "titre",
        "überschrift",
        "uberschrift",
        "titolo",
        "título",
        "titulo",
        "заголовок",
        "見出し",
        "제목",
        "kop",
        "rubrik",
        "nagłówek",
        "otsikko",
        "overskrift",
        "nadpis",
    ] {
        if let Some(rest) = n.strip_prefix(prefix)
            && let Ok(level) = rest.parse::<u8>()
            && (1..=9).contains(&level)
        {
            return Some(level);
        }
    }
    None
}

fn name_role(id: &str, name: &str) -> Option<Role> {
    let norm: String = name.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
    let idn = id.to_lowercase();
    if let Some(l) = heading_level(name).or_else(|| heading_level(id)) {
        return Some(Role::Heading(l));
    }
    let any = |list: &[&str]| list.iter().any(|k| norm == *k || idn == *k);
    Some(if any(&["title", "标题", "標題", "titel", "titre", "titolo", "заголовок"]) {
        Role::Title
    } else if any(&["subtitle", "副标题", "副標題", "untertitel", "sous-titre"]) {
        Role::Subtitle
    } else if any(&[
        "sourcecode",
        "code",
        "codeblock",
        "htmlpreformatted",
        "preformattedtext",
        "代码",
        "程序代码",
        "verbatim",
        "plaintext",
        "macrotext",
        "纯文本",
    ]) {
        Role::Code
    } else if any(&[
        "quote",
        "intensequote",
        "blocktext",
        "引用",
        "明显引用",
        "zitat",
        "quotations",
        "blockquote",
        "blockquotation",
        "citation",
    ]) {
        Role::Quote
    } else if any(&[
        "caption",
        "题注",
        "題注",
        "imagecaption",
        "tablecaption",
        "figurecaption",
        "beschriftung",
        "légende",
        "图片标题",
        "表格标题",
    ]) {
        Role::Caption
    } else if norm.starts_with("toc") && norm[3..].parse::<u8>().is_ok()
        || norm.starts_with("目录") && norm["目录".len()..].parse::<u8>().is_ok()
        || norm.starts_with("contents") && norm[8..].parse::<u8>().is_ok()
        || idn.starts_with("toc") && idn[3..].parse::<u8>().is_ok()
    {
        Role::Toc
    } else if any(&["tocheading", "toc标题", "目录标题", "contentsheading", "目录"]) {
        Role::TocHeading
    } else if any(&["listparagraph", "列表段落", "列出段落", "列表", "listenabsatz"]) {
        Role::ListParagraph
    } else if any(&["horizontalrule", "horizontalline", "水平线", "分隔线"]) {
        Role::Rule
    } else if any(&["spacer"]) {
        Role::Spacer
    } else if any(&["author", "作者"]) {
        Role::Author
    } else if any(&["abstract", "摘要"]) {
        Role::Abstract
    } else if any(&["figure", "图", "captionedfigure"]) {
        Role::Figure
    } else if any(&["equation", "公式", "displaymath"]) {
        Role::Equation
    } else if any(&["footnotetext", "endnotetext", "脚注文本", "尾注文本"]) {
        Role::NoteText
    } else {
        return None;
    })
}

fn char_role(id: &str, name: &str) -> Option<CharRole> {
    let norm: String = name.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
    let idn = id.to_lowercase();
    let any = |list: &[&str]| list.iter().any(|k| norm == *k || idn == *k);
    Some(if any(&["strong", "要点", "strongemphasis", "boldchar", "intenseemphasis", "明显强调"]) {
        CharRole::Strong
    } else if any(&["emphasis", "强调", "subtleemphasis", "不明显强调", "italicchar"]) {
        CharRole::Emphasis
    } else if any(&[
        "inlinecode",
        "htmlcode",
        "codechar",
        "verbatimchar",
        "sourcecodechar",
        "htmlkeyboard",
        "htmltypewriter",
        "htmlsample",
        "htmlvariable",
        "代码字符",
        "sourcetext",
    ]) {
        CharRole::Code
    } else if any(&["hyperlink", "超链接", "internetlink", "internet link", "followedhyperlink"]) {
        CharRole::Hyperlink
    } else if any(&[
        "footnotereference",
        "endnotereference",
        "脚注引用",
        "尾注引用",
        "footnoteanchor",
        "endnoteanchor",
    ]) {
        CharRole::NoteReference
    } else {
        return None;
    })
}

impl Styles {
    pub fn parse(xml: Option<&str>) -> Self {
        let mut out = Styles::default();
        let Some(doc) = xml.and_then(|x| roxmltree::Document::parse(x).ok()) else { return out };
        let root = doc.root_element();
        if let Some(rpr) =
            wchild(root, "docDefaults").and_then(|d| wchild(d, "rPrDefault")).and_then(|d| wchild(d, "rPr"))
        {
            out.default_run = RunProps::parse(rpr);
        }
        for s in root.children().filter(|n| is_w(*n, "style")) {
            let Some(id) = wattr(s, "styleId") else { continue };
            let kind = match wattr(s, "type").unwrap_or("paragraph") {
                "character" => StyleKind::Character,
                "table" => StyleKind::Table,
                "numbering" => StyleKind::Numbering,
                _ => StyleKind::Paragraph,
            };
            let mut style = Style {
                id: id.to_owned(),
                name: wval(s, "name").unwrap_or(id).to_owned(),
                kind,
                based_on: wval(s, "basedOn").map(str::to_owned),
                ..Style::default()
            };
            if let Some(ppr) = wchild(s, "pPr") {
                style.outline = wval(ppr, "outlineLvl").and_then(|v| v.parse().ok());
                if let Some(np) = wchild(ppr, "numPr") {
                    let id = wval(np, "numId").unwrap_or("").to_owned();
                    let lvl = wval(np, "ilvl").and_then(|v| v.parse().ok()).unwrap_or(0);
                    style.num = Some((id, lvl));
                }
                if let Some(ind) = wchild(ppr, "ind") {
                    style.indent_left = twips(ind, "left").or_else(|| twips(ind, "start"));
                }
                if let Some(b) = wchild(ppr, "pBdr") {
                    style.border_bottom =
                        wchild(b, "bottom").is_some_and(|e| wattr(e, "val") != Some("none"));
                    style.border_left = wchild(b, "left").is_some_and(|e| wattr(e, "val") != Some("none"));
                }
                style.shaded = wchild(ppr, "shd").is_some_and(|s| {
                    wattr(s, "fill")
                        .is_some_and(|f| !f.eq_ignore_ascii_case("auto") && !f.eq_ignore_ascii_case("FFFFFF"))
                });
                style.jc = wval(ppr, "jc").map(str::to_owned);
            }
            if let Some(rpr) = wchild(s, "rPr") {
                style.run = RunProps::parse(rpr);
            }
            if kind == StyleKind::Paragraph && wattr(s, "default").is_some_and(|v| v == "1" || v == "true") {
                out.default_paragraph = Some(id.to_owned());
            }
            out.map.insert(id.to_owned(), style);
        }
        out
    }

    /// The style and its ancestors, nearest first; cycles are cut.
    pub fn chain<'s>(&'s self, id: Option<&str>) -> Vec<&'s Style> {
        let mut out: Vec<&Style> = Vec::new();
        let mut next = id.map(str::to_owned).or_else(|| self.default_paragraph.clone());
        while let Some(id) = next {
            let Some(s) = self.map.get(&id) else { break };
            if out.iter().any(|o| o.id == s.id) || out.len() > 32 {
                break;
            }
            out.push(s);
            next = s.based_on.clone();
        }
        out
    }

    /// Paragraph role from the style chain (nearest recognisable wins).
    pub fn role(&self, id: Option<&str>) -> Role {
        let chain = self.chain(id);
        if chain.is_empty()
            && let Some(id) = id
        {
            return name_role(id, id).unwrap_or(Role::Normal);
        }
        for s in &chain {
            if let Some(r) = name_role(&s.id, &s.name) {
                return r;
            }
            if let Some(level) = s.outline.filter(|l| *l < 9) {
                return Role::Heading(level + 1);
            }
        }
        Role::Normal
    }

    pub fn char_role(&self, id: &str) -> CharRole {
        let mut next = Some(id.to_owned());
        let mut seen = 0;
        while let Some(id) = next {
            seen += 1;
            let Some(s) = self.map.get(&id).filter(|_| seen < 16) else {
                return char_role(&id, &id).unwrap_or(CharRole::Plain);
            };
            if let Some(r) = char_role(&s.id, &s.name) {
                return r;
            }
            next = s.based_on.clone();
        }
        CharRole::Plain
    }

    /// Run properties inherited from a character style chain.
    pub fn char_props(&self, id: &str) -> RunProps {
        let mut props = RunProps::default();
        let mut next = Some(id.to_owned());
        let mut seen = 0;
        while let (Some(id), true) = (next, seen < 16) {
            seen += 1;
            let Some(s) = self.map.get(&id) else { break };
            props = props.over(s.run);
            next = s.based_on.clone();
        }
        props
    }

    /// Paragraph-style run properties (only monospace matters to blocks).
    pub fn para_run(&self, id: Option<&str>) -> RunProps {
        let mut props = RunProps::default();
        for s in self.chain(id) {
            props = props.over(s.run);
        }
        props.over(self.default_run)
    }

    pub fn para_num(&self, id: Option<&str>) -> Option<(String, u8)> {
        self.chain(id).into_iter().find_map(|s| s.num.clone())
    }

    pub fn para_indent(&self, id: Option<&str>) -> Option<i32> {
        self.chain(id).into_iter().find_map(|s| s.indent_left)
    }

    pub fn para_flag(&self, id: Option<&str>, f: impl Fn(&Style) -> bool) -> bool {
        self.chain(id).into_iter().any(f)
    }
}

/// A list level from `numbering.xml`.
#[derive(Debug, Clone, Default)]
pub struct Level {
    pub format: String,
    pub text: String,
    pub start: u32,
    pub indent_left: Option<i32>,
    pub style: Option<String>,
}

impl Level {
    pub fn ordered(&self) -> bool {
        !matches!(self.format.as_str(), "bullet" | "none" | "")
    }
}

#[derive(Debug, Default)]
pub struct Numbering {
    abstracts: HashMap<String, HashMap<u8, Level>>,
    nums: HashMap<String, (String, HashMap<u8, Level>)>,
}

fn parse_level(l: Node) -> Level {
    Level {
        format: wval(l, "numFmt").unwrap_or("decimal").to_owned(),
        text: wval(l, "lvlText").unwrap_or("").to_owned(),
        start: wval(l, "start").and_then(|v| v.parse().ok()).unwrap_or(1),
        indent_left: wchild(l, "pPr")
            .and_then(|p| wchild(p, "ind"))
            .and_then(|i| twips(i, "left").or_else(|| twips(i, "start"))),
        style: wval(l, "pStyle").map(str::to_owned),
    }
}

impl Numbering {
    pub fn parse(xml: Option<&str>) -> Self {
        let mut out = Numbering::default();
        let Some(doc) = xml.and_then(|x| roxmltree::Document::parse(x).ok()) else { return out };
        for n in doc.root_element().children() {
            if is_w(n, "abstractNum") {
                let Some(id) = wattr(n, "abstractNumId") else { continue };
                let levels = n
                    .children()
                    .filter(|l| is_w(*l, "lvl"))
                    .filter_map(|l| Some((wattr(l, "ilvl")?.parse().ok()?, parse_level(l))))
                    .collect();
                out.abstracts.insert(id.to_owned(), levels);
            } else if is_w(n, "num") {
                let (Some(id), Some(abs)) = (wattr(n, "numId"), wval(n, "abstractNumId")) else { continue };
                let mut over = HashMap::new();
                for o in n.children().filter(|o| is_w(*o, "lvlOverride")) {
                    let Some(ilvl) = wattr(o, "ilvl").and_then(|v| v.parse::<u8>().ok()) else { continue };
                    let mut level = wchild(o, "lvl").map(parse_level).unwrap_or_default();
                    let start = wval(o, "startOverride").and_then(|v| v.parse().ok());
                    if wchild(o, "lvl").is_none() {
                        level.format.clear();
                    }
                    if let Some(s) = start {
                        level.start = s;
                    } else if wchild(o, "lvl").is_none() {
                        continue;
                    }
                    over.insert(ilvl, level);
                }
                out.nums.insert(id.to_owned(), (abs.to_owned(), over));
            }
        }
        out
    }

    /// The level definition, overrides applied; `None` for numId 0 or unknown ids.
    pub fn level(&self, num: &str, ilvl: u8) -> Option<Level> {
        let (abs, over) = self.nums.get(num)?;
        let base = self.abstracts.get(abs).and_then(|l| l.get(&ilvl)).cloned();
        match (over.get(&ilvl), base) {
            (Some(o), Some(mut b)) => {
                if !o.format.is_empty() {
                    return Some(o.clone());
                }
                b.start = o.start;
                Some(b)
            }
            (Some(o), None) if !o.format.is_empty() => Some(o.clone()),
            (_, b) => b.or_else(|| Some(Level { format: "decimal".into(), start: 1, ..Level::default() })),
        }
    }

    pub fn abstract_of(&self, num: &str) -> Option<&str> {
        self.nums.get(num).map(|(a, _)| a.as_str())
    }

    pub fn has_start_override(&self, num: &str, ilvl: u8) -> bool {
        self.nums.get(num).is_some_and(|(_, o)| o.contains_key(&ilvl))
    }

    pub fn is_empty(&self) -> bool {
        self.nums.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_names_in_many_languages() {
        assert_eq!(heading_level("heading 1"), Some(1));
        assert_eq!(heading_level("标题 3"), Some(3));
        assert_eq!(heading_level("Heading2"), Some(2));
        assert_eq!(heading_level("Überschrift 4"), Some(4));
        assert_eq!(heading_level("Heading"), None);
        assert_eq!(name_role("a", "标题"), Some(Role::Title));
        assert_eq!(name_role("TOC2", "toc 2"), Some(Role::Toc));
        assert_eq!(name_role("x", "HTML Preformatted"), Some(Role::Code));
    }

    #[test]
    fn based_on_and_outline_levels() {
        let xml = format!(
            r#"<w:styles xmlns:w="{W}">
            <w:style w:type="paragraph" w:styleId="a"><w:name w:val="Normal"/></w:style>
            <w:style w:type="paragraph" w:styleId="x1"><w:name w:val="我的标题"/><w:basedOn w:val="2"/></w:style>
            <w:style w:type="paragraph" w:styleId="2"><w:name w:val="heading 1"/></w:style>
            <w:style w:type="paragraph" w:styleId="o"><w:name w:val="Custom"/><w:pPr><w:outlineLvl w:val="2"/></w:pPr></w:style>
            <w:style w:type="paragraph" w:styleId="loop"><w:name w:val="L"/><w:basedOn w:val="loop"/></w:style>
            </w:styles>"#
        );
        let s = Styles::parse(Some(&xml));
        assert_eq!(s.role(Some("x1")), Role::Heading(1));
        assert_eq!(s.role(Some("o")), Role::Heading(3));
        assert_eq!(s.role(Some("loop")), Role::Normal);
        assert_eq!(s.role(Some("missing")), Role::Normal);
        assert_eq!(s.role(Some("Heading2")), Role::Heading(2));
    }
}
