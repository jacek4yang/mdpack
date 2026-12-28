//! Byte-exact XML editing on top of `roxmltree` positions.
//!
//! Parts are never re-serialized. An edit is a list of [`Splice`]s on the
//! original text, so everything outside the touched ranges (prefixes,
//! whitespace, `xml:space`, `mc:AlternateContent`, unknown extensions) stays
//! exactly as it was.

use std::ops::Range;

use roxmltree::{Document, Node, ParsingOptions};

pub const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
pub const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
pub const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
pub const M: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
pub const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
pub const XML: &str = "http://www.w3.org/XML/1998/namespace";
pub const PKG_REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
pub const CT: &str = "http://schemas.openxmlformats.org/package/2006/content-types";

/// Prefixes understood in selectors and paths without a declaration. A plan
/// may bind more (or rebind these) in its `namespaces` map; documents may use
/// any prefixes at all, because matching is by namespace URI.
pub const KNOWN: &[(&str, &str)] = &[
    ("w", W),
    ("r", R),
    ("wp", WP),
    ("a", A),
    ("pic", "http://schemas.openxmlformats.org/drawingml/2006/picture"),
    ("m", M),
    ("mc", MC),
    ("v", "urn:schemas-microsoft-com:vml"),
    ("o", "urn:schemas-microsoft-com:office:office"),
    ("w14", "http://schemas.microsoft.com/office/word/2010/wordml"),
    ("w15", "http://schemas.microsoft.com/office/word/2012/wordml"),
    ("wps", "http://schemas.microsoft.com/office/word/2010/wordprocessingShape"),
    ("wp14", "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing"),
    ("rel", PKG_REL),
    ("ct", CT),
    ("cp", "http://schemas.openxmlformats.org/package/2006/metadata/core-properties"),
    ("dc", "http://purl.org/dc/elements/1.1/"),
    ("xml", XML),
];

pub fn known_prefix(uri: &str) -> Option<&'static str> {
    KNOWN.iter().find(|(_, u)| *u == uri).map(|(p, _)| *p)
}

/// Parse a part. Document type declarations are refused by the parser.
pub fn parse(text: &str) -> Result<Document<'_>, String> {
    let opt = ParsingOptions { allow_dtd: false, nodes_limit: 8_000_000, ..ParsingOptions::default() };
    Document::parse_with_options(text, opt).map_err(|e| e.to_string())
}

/// Replace `at` in the original text with `text`. A zero-length range inserts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Splice {
    pub at: Range<usize>,
    pub text: String,
}

impl Splice {
    pub fn new(at: Range<usize>, text: impl Into<String>) -> Self {
        Self { at, text: text.into() }
    }
    pub fn insert(at: usize, text: impl Into<String>) -> Self {
        Self { at: at..at, text: text.into() }
    }
}

/// Apply non-overlapping splices. Inserts at the same offset keep their order.
pub fn apply(src: &str, mut splices: Vec<Splice>) -> Result<String, String> {
    splices.sort_by_key(|s| (s.at.start, s.at.end));
    let mut out = String::with_capacity(src.len() + 64);
    let mut pos = 0;
    for s in &splices {
        if s.at.start < pos || s.at.end > src.len() || s.at.start > s.at.end {
            return Err(format!("overlapping edits at byte {}", s.at.start));
        }
        out.push_str(&src[pos..s.at.start]);
        out.push_str(&s.text);
        pos = s.at.end;
    }
    out.push_str(&src[pos..]);
    Ok(out)
}

pub fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            _ => out.push(c),
        }
    }
    out
}

/// Byte positions of an element's tags.
#[derive(Debug, Clone, Copy)]
pub struct Tags {
    /// Offset just after the qualified name in the start tag.
    pub name_end: usize,
    /// Offset of `>` (or of `/` in `/>`) that closes the start tag.
    pub start_close: usize,
    /// Offset just after the start tag.
    pub start_end: usize,
    /// Offset of `</` of the end tag (equals `start_end` for empty elements).
    pub end_start: usize,
    pub empty: bool,
}

pub fn tags(text: &str, node: Node) -> Tags {
    let r = node.range();
    let b = text.as_bytes();
    let mut i = r.start + 1;
    while i < r.end && !matches!(b[i], b' ' | b'\t' | b'\r' | b'\n' | b'/' | b'>') {
        i += 1;
    }
    let name_end = i;
    let mut quote = 0u8;
    while i < r.end {
        let c = b[i];
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
        } else if c == b'"' || c == b'\'' {
            quote = c;
        } else if c == b'>' {
            break;
        }
        i += 1;
    }
    let empty = i > 0 && b[i - 1] == b'/';
    let start_close = if empty { i - 1 } else { i };
    let start_end = i + 1;
    let end_start = if empty {
        start_end
    } else {
        text[..r.end].rfind("</").filter(|&p| p >= start_end).unwrap_or(r.end)
    };
    Tags { name_end, start_close, start_end, end_start, empty }
}

/// The qualified name of an element exactly as written.
pub fn raw_qname<'a>(text: &'a str, node: Node) -> &'a str {
    let t = tags(text, node);
    &text[node.range().start + 1..t.name_end]
}

/// `prefix:local` for a namespace in scope at `node`, if it is bound.
pub fn qname_in(node: Node, uri: &str, local: &str) -> Option<String> {
    if uri.is_empty() {
        return Some(local.to_owned());
    }
    if uri == XML {
        return Some(format!("xml:{local}"));
    }
    match node.lookup_prefix(uri) {
        Some("") => Some(local.to_owned()),
        Some(p) => Some(format!("{p}:{local}")),
        None => None,
    }
}

/// Splices that set attribute `uri:local` on `node` to `value`.
pub fn set_attr(text: &str, node: Node, uri: &str, local: &str, value: &str) -> Vec<Splice> {
    let ns = (!uri.is_empty()).then_some(uri);
    if let Some(a) = node.attributes().find(|a| a.namespace() == ns && a.name() == local) {
        return vec![Splice::new(a.range_value(), escape_attr(value))];
    }
    let t = tags(text, node);
    let (name, decl) = match qname_in(node, uri, local) {
        Some(q) => (q, String::new()),
        None => {
            let p = fresh_prefix(node, known_prefix(uri).unwrap_or("ns"));
            (format!("{p}:{local}"), format!(" xmlns:{p}=\"{}\"", escape_attr(uri)))
        }
    };
    vec![Splice::insert(t.start_close, format!("{decl} {name}=\"{}\"", escape_attr(value)))]
}

pub fn remove_attr(text: &str, node: Node, uri: &str, local: &str) -> Vec<Splice> {
    let ns = (!uri.is_empty()).then_some(uri);
    let Some(a) = node.attributes().find(|a| a.namespace() == ns && a.name() == local) else {
        return Vec::new();
    };
    // Take the whitespace before the attribute with it.
    let r = a.range();
    let b = text.as_bytes();
    let mut s = r.start;
    while s > 0 && matches!(b[s - 1], b' ' | b'\t' | b'\r' | b'\n') {
        s -= 1;
    }
    vec![Splice::new(s..r.end, "")]
}

/// A prefix not bound anywhere in scope.
pub fn fresh_prefix(node: Node, want: &str) -> String {
    if node.lookup_namespace_uri(Some(want)).is_none() {
        return want.to_owned();
    }
    (0..)
        .map(|i| format!("{want}{i}"))
        .find(|p| node.lookup_namespace_uri(Some(p)).is_none())
        .unwrap_or_default()
}

/// Replace an element's content. Empty elements are opened.
pub fn set_content(text: &str, node: Node, content: &str) -> Vec<Splice> {
    let t = tags(text, node);
    if t.empty {
        let q = raw_qname(text, node);
        vec![Splice::new(t.start_close..t.start_end, format!(">{content}</{q}>"))]
    } else {
        vec![Splice::new(t.start_end..t.end_start, content.to_owned())]
    }
}

/// Insert `xml` as the first child (before any existing children).
pub fn insert_first(text: &str, node: Node, xml: &str) -> Vec<Splice> {
    let t = tags(text, node);
    if t.empty { set_content(text, node, xml) } else { vec![Splice::insert(t.start_end, xml.to_owned())] }
}

pub fn insert_last(text: &str, node: Node, xml: &str) -> Vec<Splice> {
    let t = tags(text, node);
    if t.empty { set_content(text, node, xml) } else { vec![Splice::insert(t.end_start, xml.to_owned())] }
}

pub fn first_child<'a, 'i>(node: Node<'a, 'i>, uri: &str, local: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|c| is(*c, uri, local))
}

pub fn is(node: Node, uri: &str, local: &str) -> bool {
    node.is_element() && node.tag_name().name() == local && node.tag_name().namespace() == Some(uri)
}

pub fn attr<'a>(node: Node<'a, '_>, uri: &str, local: &str) -> Option<&'a str> {
    if uri.is_empty() { node.attribute(local) } else { node.attribute((uri, local)) }
}

/// Short display name: known prefix or `Q{uri}local`.
pub fn display_name(uri: Option<&str>, local: &str) -> String {
    match uri {
        None | Some("") => local.to_owned(),
        Some(u) => match known_prefix(u) {
            Some(p) => format!("{p}:{local}"),
            None => format!("Q{{{u}}}{local}"),
        },
    }
}

/// A canonical, prefix-independent path such as `/w:document/w:body/w:p[3]`,
/// which the structural selector language reads back.
pub fn path(node: Node) -> String {
    let mut steps = Vec::new();
    let mut n = Some(node);
    while let Some(cur) = n {
        if !cur.is_element() {
            break;
        }
        let name = cur.tag_name();
        let index = cur.prev_siblings().filter(|s| s.is_element() && s.tag_name() == name).count(); // prev_siblings() starts with the node itself
        let disp = display_name(name.namespace(), name.name());
        steps.push(if cur.parent().is_some_and(|p| p.is_element()) {
            format!("{disp}[{index}]")
        } else {
            disp
        });
        n = cur.parent();
    }
    steps.reverse();
    format!("/{}", steps.join("/"))
}

/// Visible text of a WordprocessingML subtree: `w:t`, tabs and breaks, but not
/// field instructions, deleted text, text boxes or compatibility fallbacks.
pub fn visible_text(node: Node) -> String {
    let mut out = String::new();
    for seg in segments(node) {
        out.push_str(&seg.text);
    }
    out
}

/// One piece of visible text and whether it can be edited in place.
#[derive(Debug, Clone)]
pub struct Segment<'a, 'i> {
    pub text: String,
    /// The `w:t` (or `m:t`) element for editable text; `None` for tabs and breaks.
    pub element: Option<Node<'a, 'i>>,
}

pub fn segments<'a, 'i>(node: Node<'a, 'i>) -> Vec<Segment<'a, 'i>> {
    let mut out = Vec::new();
    walk(node, node, &mut out);
    out
}

fn walk<'a, 'i>(root: Node<'a, 'i>, node: Node<'a, 'i>, out: &mut Vec<Segment<'a, 'i>>) {
    for c in node.children().filter(|c| c.is_element()) {
        let tn = c.tag_name();
        let (ns, name) = (tn.namespace().unwrap_or(""), tn.name());
        if ns == MC && name == "Fallback" {
            continue;
        }
        if ns == W && matches!(name, "txbxContent" | "delText" | "instrText" | "del" | "moveFrom") {
            continue;
        }
        // Nested paragraphs (text boxes) belong to themselves.
        if ns == W && name == "p" && c != root {
            continue;
        }
        if (ns == W || ns == M) && name == "t" {
            out.push(Segment { text: c.text().unwrap_or("").to_owned(), element: Some(c) });
        } else if ns == W && name == "tab" && node.tag_name().name() == "r" {
            out.push(Segment { text: "\t".into(), element: None });
        } else if ns == W && matches!(name, "br" | "cr") {
            out.push(Segment { text: "\n".into(), element: None });
        } else if ns == W && name == "noBreakHyphen" {
            out.push(Segment { text: "\u{2011}".into(), element: None });
        } else {
            walk(root, c, out);
        }
    }
}

/// Rewrite text of a `w:t`, keeping or adding `xml:space="preserve"`.
pub fn set_t(text: &str, t: Node, value: &str) -> Vec<Splice> {
    let mut out = set_content(text, t, &escape_text(value));
    let needs = value.starts_with(char::is_whitespace)
        || value.ends_with(char::is_whitespace)
        || value.contains("  ");
    if needs && t.attribute((XML, "space")) != Some("preserve") {
        out.extend(set_attr(text, t, XML, "space", "preserve"));
    }
    out
}

/// Serialize an element subtree from another document so it can be inserted
/// at `target` (an element of the destination part). Namespaces are mapped by
/// URI to the prefixes in scope at `target`; missing ones are declared on the
/// fragment root. Prefix lists in `mc:Ignorable` and friends are mapped too.
pub fn fragment(node: Node, target: Node) -> String {
    let mut decls: Vec<(String, String)> = Vec::new();
    let mut out = String::new();
    write_element(node, target, &mut decls, &mut out, true);
    if decls.is_empty() {
        return out;
    }
    // Declarations go right after the root's name.
    let name_end = out.find([' ', '>', '/']).unwrap_or(out.len());
    let extra: String = decls.iter().map(|(p, u)| format!(" xmlns:{p}=\"{}\"", escape_attr(u))).collect();
    out.insert_str(name_end, &extra);
    out
}

fn prefix_for(uri: &str, src: Node, target: Node, decls: &mut Vec<(String, String)>) -> String {
    if uri == XML {
        return "xml".into();
    }
    if let Some(p) = target.lookup_prefix(uri) {
        return p.to_owned();
    }
    if let Some((p, _)) = decls.iter().find(|(_, u)| u == uri) {
        return p.clone();
    }
    let want = src.lookup_prefix(uri).filter(|p| !p.is_empty()).or_else(|| known_prefix(uri)).unwrap_or("ns");
    let mut p = want.to_owned();
    let mut i = 0;
    while target.lookup_namespace_uri(Some(&p)).is_some() || decls.iter().any(|(q, _)| *q == p) {
        p = format!("{want}{i}");
        i += 1;
    }
    decls.push((p.clone(), uri.to_owned()));
    p
}

fn write_element(node: Node, target: Node, decls: &mut Vec<(String, String)>, out: &mut String, root: bool) {
    let tn = node.tag_name();
    let qname = match tn.namespace() {
        Some(u) => {
            let p = prefix_for(u, node, target, decls);
            if p.is_empty() { tn.name().to_owned() } else { format!("{p}:{}", tn.name()) }
        }
        None => tn.name().to_owned(),
    };
    out.push('<');
    out.push_str(&qname);
    let _ = root;
    for a in node.attributes() {
        let name = match a.namespace() {
            Some(u) => format!("{}:{}", prefix_for(u, node, target, decls), a.name()),
            None => a.name().to_owned(),
        };
        let value = if a.namespace() == Some(MC)
            && matches!(a.name(), "Ignorable" | "ProcessContent" | "MustUnderstand")
        {
            a.value()
                .split_whitespace()
                .map(|tok| {
                    let (p, rest) = tok.split_once(':').map_or((tok, ""), |(p, r)| (p, r));
                    match node.lookup_namespace_uri(Some(p)) {
                        Some(u) => {
                            let np = prefix_for(u, node, target, decls);
                            if rest.is_empty() { np } else { format!("{np}:{rest}") }
                        }
                        None => tok.to_owned(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            a.value().to_owned()
        };
        out.push_str(&format!(" {name}=\"{}\"", escape_attr(&value)));
    }
    if !node.has_children() {
        out.push_str("/>");
        return;
    }
    out.push('>');
    for c in node.children() {
        if c.is_element() {
            write_element(c, target, decls, out, false);
        } else if c.is_text() {
            out.push_str(&escape_text(c.text().unwrap_or("")));
        }
    }
    out.push_str(&format!("</{qname}>"));
}

/// Parse an XML fragment written with the plan's prefixes. The fragment is
/// wrapped in a root that declares them, so `w:` etc. need no declaration.
pub fn wrap_fragment(xml: &str, ns: &[(String, String)]) -> String {
    let decls: String = ns
        .iter()
        .filter(|(p, _)| p != "xml")
        .map(|(p, u)| format!(" xmlns:{p}=\"{}\"", escape_attr(u)))
        .collect();
    format!("<mdpack-fragment{decls}>{xml}</mdpack-fragment>")
}

/// Child order of the containers edits most often touch (ECMA-376 sequences).
pub fn child_order(uri: &str, local: &str) -> Option<&'static [&'static str]> {
    if uri != W {
        return None;
    }
    Some(match local {
        "pPr" => &[
            "pStyle",
            "keepNext",
            "keepLines",
            "pageBreakBefore",
            "framePr",
            "widowControl",
            "numPr",
            "suppressLineNumbers",
            "pBdr",
            "shd",
            "tabs",
            "suppressAutoHyphens",
            "kinsoku",
            "wordWrap",
            "overflowPunct",
            "topLinePunct",
            "autoSpaceDE",
            "autoSpaceDN",
            "bidi",
            "adjustRightInd",
            "snapToGrid",
            "spacing",
            "ind",
            "contextualSpacing",
            "mirrorIndents",
            "suppressOverlap",
            "jc",
            "textDirection",
            "textAlignment",
            "textboxTightWrap",
            "outlineLvl",
            "divId",
            "cnfStyle",
            "rPr",
            "sectPr",
            "pPrChange",
        ],
        "rPr" => &[
            "ins",
            "del",
            "moveFrom",
            "moveTo",
            "rStyle",
            "rFonts",
            "b",
            "bCs",
            "i",
            "iCs",
            "caps",
            "smallCaps",
            "strike",
            "dstrike",
            "outline",
            "shadow",
            "emboss",
            "imprint",
            "noProof",
            "snapToGrid",
            "vanish",
            "webHidden",
            "color",
            "spacing",
            "w",
            "kern",
            "position",
            "sz",
            "szCs",
            "highlight",
            "u",
            "effect",
            "bdr",
            "shd",
            "fitText",
            "vertAlign",
            "rtl",
            "cs",
            "em",
            "lang",
            "eastAsianLayout",
            "specVanish",
            "oMath",
            "rPrChange",
        ],
        "sectPr" => &[
            "headerReference|footerReference",
            "footnotePr",
            "endnotePr",
            "type",
            "pgSz",
            "pgMar",
            "paperSrc",
            "pgBorders",
            "lnNumType",
            "pgNumType",
            "cols",
            "formProt",
            "vAlign",
            "noEndnote",
            "titlePg",
            "textDirection",
            "bidi",
            "rtlGutter",
            "docGrid",
            "printerSettings",
            "sectPrChange",
        ],
        "tblPr" => &[
            "tblStyle",
            "tblpPr",
            "tblOverlap",
            "bidiVisual",
            "tblStyleRowBandSize",
            "tblStyleColBandSize",
            "tblW",
            "jc",
            "tblCellSpacing",
            "tblInd",
            "tblBorders",
            "shd",
            "tblLayout",
            "tblCellMar",
            "tblLook",
            "tblCaption",
            "tblDescription",
            "tblPrChange",
        ],
        "tcPr" => &[
            "cnfStyle",
            "tcW",
            "gridSpan",
            "hMerge",
            "vMerge",
            "tcBorders",
            "shd",
            "noWrap",
            "tcMar",
            "textDirection",
            "tcFitText",
            "vAlign",
            "hideMark",
            "headers",
            "cellIns",
            "cellDel",
            "cellMerge",
            "tcPrChange",
        ],
        "style" => &[
            "name",
            "aliases",
            "basedOn",
            "next",
            "link",
            "autoRedefine",
            "hidden",
            "uiPriority",
            "semiHidden",
            "unhideWhenUsed",
            "qFormat",
            "locked",
            "personal",
            "personalCompose",
            "personalReply",
            "rsid",
            "pPr",
            "rPr",
            "tblPr",
            "trPr",
            "tcPr",
            "tblStylePr",
        ],
        _ => return None,
    })
}

/// Index of `local` in an order list (entries may hold `a|b` alternatives).
pub fn order_index(order: &[&str], local: &str) -> Option<usize> {
    order.iter().position(|e| e.split('|').any(|x| x == local))
}

/// Offset at which a new child `local` goes so that `parent` keeps its order.
pub fn ordered_insert_at(text: &str, parent: Node, local: &str) -> Option<usize> {
    let tn = parent.tag_name();
    let order = child_order(tn.namespace().unwrap_or(""), tn.name())?;
    let want = order_index(order, local)?;
    for c in parent.children().filter(|c| c.is_element()) {
        let i =
            if c.tag_name().namespace() == Some(W) { order_index(order, c.tag_name().name()) } else { None };
        if i.is_some_and(|i| i > want) {
            return Some(c.range().start);
        }
    }
    let t = tags(text, parent);
    Some(if t.empty { t.start_close } else { t.end_start })
}

/// Check the child order of every ordered container in a part.
pub fn order_problems(doc: &Document) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for n in doc.descendants().filter(|n| n.is_element()) {
        let tn = n.tag_name();
        let Some(order) = child_order(tn.namespace().unwrap_or(""), tn.name()) else { continue };
        let mut last = 0;
        let mut last_name = "";
        for c in n.children().filter(|c| c.is_element() && c.tag_name().namespace() == Some(W)) {
            let Some(i) = order_index(order, c.tag_name().name()) else { continue };
            if i < last {
                out.push((
                    path(c),
                    format!("w:{} must come before w:{} in w:{}", c.tag_name().name(), last_name, tn.name()),
                ));
            }
            if i >= last {
                last = i;
                last_name = c.tag_name().name();
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splices_keep_everything_else() {
        let src = "<a:x xmlns:a=\"u\"  k='1' >t</a:x>";
        let doc = parse(src).unwrap();
        let x = doc.root_element();
        let s = set_attr(src, x, "", "k", "2");
        assert_eq!(apply(src, s).unwrap(), "<a:x xmlns:a=\"u\"  k='2' >t</a:x>");
        let s = set_attr(src, x, "", "n", "v");
        assert_eq!(apply(src, s).unwrap(), "<a:x xmlns:a=\"u\"  k='1'  n=\"v\">t</a:x>");
        let s = remove_attr(src, x, "", "k");
        assert_eq!(apply(src, s).unwrap(), "<a:x xmlns:a=\"u\" >t</a:x>");
    }

    #[test]
    fn empty_elements_open() {
        let src = "<r><e/></r>";
        let doc = parse(src).unwrap();
        let e = doc.root_element().first_child().unwrap();
        assert_eq!(apply(src, insert_last(src, e, "<c/>")).unwrap(), "<r><e><c/></e></r>");
    }

    #[test]
    fn fragments_take_target_prefixes() {
        let target = format!("<x:document xmlns:x=\"{W}\"><x:body/></x:document>");
        let tdoc = parse(&target).unwrap();
        let body = tdoc.root_element().first_child().unwrap();
        let frag = wrap_fragment("<w:p><w:r><w:t>hi</w:t></w:r></w:p>", &[("w".into(), W.into())]);
        let fdoc = parse(&frag).unwrap();
        let p = fdoc.root_element().first_child().unwrap();
        assert_eq!(fragment(p, body), "<x:p><x:r><x:t>hi</x:t></x:r></x:p>");
    }

    #[test]
    fn paths_ignore_prefixes() {
        let src = format!("<q:document xmlns:q=\"{W}\"><q:body><q:p/><q:p/></q:body></q:document>");
        let doc = parse(&src).unwrap();
        let p2 = doc.descendants().filter(|n| n.has_tag_name((W, "p"))).nth(1).unwrap();
        assert_eq!(path(p2), "/w:document/w:body[1]/w:p[2]");
    }

    #[test]
    fn ordered_insert() {
        let src = format!("<w:pPr xmlns:w=\"{W}\"><w:pStyle w:val=\"a\"/><w:jc w:val=\"left\"/></w:pPr>");
        let doc = parse(&src).unwrap();
        let at = ordered_insert_at(&src, doc.root_element(), "spacing").unwrap();
        assert_eq!(&src[at..at + 5], "<w:jc");
        assert!(order_problems(&doc).is_empty());
        let bad = format!("<w:pPr xmlns:w=\"{W}\"><w:jc w:val=\"left\"/><w:pStyle w:val=\"a\"/></w:pPr>");
        assert_eq!(order_problems(&parse(&bad).unwrap()).len(), 1);
    }
}
