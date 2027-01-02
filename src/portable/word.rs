//! A conservative semantic read-back of WordprocessingML. The original
//! Markdown slice wins whenever the corresponding Word group has not changed.
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Seek},
    path::Path,
};

use roxmltree::{Document, Node};
use zip::ZipArchive;

use super::{LIMIT, Manifest, digest, err, read_entry, read_text, remove_ranges};
use crate::Result;

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const M: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MAIN: &str = "word/document.xml";
const MARK: &str = "mdpack_b";

pub(super) fn resolve_part(base: &str, target: &str) -> Result<String> {
    let target = crate::assets::percent_decode(target).unwrap_or_else(|| target.to_owned());
    if target.contains(['\\', ':', '\0']) {
        return Err(err("invalid package relationship target"));
    }
    let mut out: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        base.rsplit_once('/').map(|(dir, _)| dir.split('/').collect()).unwrap_or_default()
    };
    for p in target.trim_start_matches('/').split('/') {
        match p {
            "" | "." => {}
            ".." => {
                if out.pop().is_none() {
                    return Err(err("relationship escapes package"));
                }
            }
            p => out.push(p),
        }
    }
    if out.is_empty() {
        return Err(err("empty relationship target"));
    }
    Ok(out.join("/"))
}
pub(super) fn xml(s: &str) -> Result<Document<'_>> {
    Document::parse(s).map_err(|e| err(format!("Word XML: {e}")))
}
pub(super) fn w(n: Node<'_, '_>, name: &str) -> bool {
    n.has_tag_name((W, name))
}
pub(super) fn m(n: Node<'_, '_>, name: &str) -> bool {
    n.has_tag_name((M, name))
}
pub(super) fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|x| w(*x, name))
}
pub(super) fn val<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<&'a str> {
    n.attribute((W, name))
}
pub(super) fn property<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<&'a str> {
    child(n, name).and_then(|x| val(x, "val"))
}
pub(super) fn style<'a, 'i>(p: Node<'a, 'i>) -> &'a str {
    child(p, "pPr").and_then(|x| property(x, "pStyle")).unwrap_or("")
}

#[derive(Debug)]
pub(super) struct WordData {
    pub(super) document: String,
    // relationship id -> external URI or resolved package part
    pub(super) rels: HashMap<String, (String, bool)>,
    // Internal media are kept by content, not by Word's mutable rId or filename.
    pub(super) media: HashMap<String, Vec<u8>>,
    pub(super) numbered: HashMap<String, Vec<bool>>,
    pub(super) auxiliary_hash: String,
    /// Word footnote id -> Markdown label. Empty unless reconciliation knows the
    /// labels; then footnote references read as `[^label]` and fingerprint by label,
    /// which survives editors that renumber notes.
    pub(super) note_labels: HashMap<String, String>,
    /// Content digest -> existing project-relative path, so that a rewritten block
    /// keeps referring to the project's own picture rather than a copy.
    pub(super) assets: HashMap<String, String>,
    /// Read `mc:AlternateContent` by its fallback (what LibreOffice keeps) rather
    /// than its first choice (what Word keeps).
    pub(super) fallback: std::cell::Cell<bool>,
}
impl WordData {
    pub(super) fn load<Rd: Read + Seek>(z: &mut ZipArchive<Rd>) -> Result<Self> {
        let document = read_text(z, MAIN, LIMIT)?;
        let rel = read_text(z, "word/_rels/document.xml.rels", 16 * 1024 * 1024)?;
        let d = xml(&rel)?;
        let mut rels = HashMap::new();
        let mut media = HashMap::new();
        let mut aux = Vec::new();
        let mut bytes_loaded = 0u64;
        for n in d.root_element().children().filter(|n| n.is_element()) {
            let (Some(id), Some(target), Some(kind)) =
                (n.attribute("Id"), n.attribute("Target"), n.attribute("Type"))
            else {
                continue;
            };
            let external = n.attribute("TargetMode") == Some("External");
            let path = if external { target.to_owned() } else { resolve_part(MAIN, target)? };
            if kind.ends_with("/image") && !external && !media.contains_key(&path) {
                let content = read_entry(z, &path, LIMIT)?;
                bytes_loaded = bytes_loaded
                    .checked_add(content.len() as u64)
                    .ok_or_else(|| err("image size overflow"))?;
                if bytes_loaded > LIMIT {
                    return Err(err("embedded images exceed size limit"));
                }
                media.insert(path.clone(), content);
            }
            if !external
                && ["/footnotes", "/endnotes", "/header", "/footer", "/comments"]
                    .iter()
                    .any(|k| kind.ends_with(k))
            {
                let raw = read_text(z, &path, LIMIT)?;
                let part = xml(&raw)?;
                let mut sig = auxiliary_semantics(part.root_element());
                // The aux part has independent relationships. Hash their targets
                // (and any referenced image bytes) rather than trust document rIds.
                let rp = Path::new(&path);
                let relname = format!(
                    "{}/_rels/{}.rels",
                    rp.parent().unwrap().to_string_lossy(),
                    rp.file_name().unwrap().to_string_lossy()
                )
                .replace('\\', "/");
                if z.index_for_name(&relname).is_some() {
                    let reltext = read_text(z, &relname, 16 * 1024 * 1024)?;
                    let reld = xml(&reltext)?;
                    let mut entries = Vec::new();
                    for r in reld.root_element().children().filter(|n| n.is_element()) {
                        if let (Some(t), Some(k)) = (r.attribute("Target"), r.attribute("Type")) {
                            if r.attribute("TargetMode") == Some("External") {
                                entries.push(format!("{k}:{t}"));
                            } else {
                                let p = resolve_part(&path, t)?;
                                if k.ends_with("/image") {
                                    entries.push(format!("{k}:{}", digest(&read_entry(z, &p, LIMIT)?)));
                                } else {
                                    entries.push(format!("{k}:{p}"));
                                }
                            }
                        }
                    }
                    entries.sort();
                    sig.push_str(&entries.join("\n"));
                }
                if !sig.is_empty() {
                    aux.push(format!("{kind}:{}", digest(sig.as_bytes())));
                }
            }
            rels.insert(id.to_owned(), (path, external));
        }
        aux.sort();
        aux.dedup(); // writers may clone identical header/footer parts per page type
        let mut numbered = HashMap::new();
        if z.index_for_name("word/numbering.xml").is_some() {
            let raw = read_text(z, "word/numbering.xml", 16 * 1024 * 1024)?;
            let d = xml(&raw)?;
            let mut abstract_levels = HashMap::new();
            for n in d.root_element().children().filter(|n| w(*n, "abstractNum")) {
                let mut levels = vec![false; 9];
                for lvl in n.children().filter(|n| w(*n, "lvl")) {
                    if let Some(i) = val(lvl, "ilvl").and_then(|x| x.parse::<usize>().ok()).filter(|&i| i < 9)
                    {
                        levels[i] = property(lvl, "numFmt").is_some_and(|v| !matches!(v, "bullet" | "none"));
                    }
                }
                if let Some(id) = val(n, "abstractNumId") {
                    abstract_levels.insert(id.to_owned(), levels);
                }
            }
            for n in d.root_element().children().filter(|n| w(*n, "num")) {
                if let (Some(id), Some(a)) = (val(n, "numId"), property(n, "abstractNumId"))
                    && let Some(levels) = abstract_levels.get(a)
                {
                    numbered.insert(id.to_owned(), levels.clone());
                }
            }
        }
        Ok(Self {
            document,
            rels,
            media,
            numbered,
            auxiliary_hash: digest(aux.join("\n").as_bytes()),
            note_labels: HashMap::new(),
            assets: HashMap::new(),
            fallback: Default::default(),
        })
    }
}

// Word may omit empty header/footer parts and rewrite page-number cached
// results. Only compare material auxiliary text, fields and actual media.
pub(super) fn auxiliary_semantics(root: Node<'_, '_>) -> String {
    let mut out = String::new();
    fn walk(n: Node<'_, '_>, out: &mut String, in_result: &mut bool) {
        if !n.is_element() || is_ignored(n) {
            return;
        }
        if w(n, "footnote")
            && (val(n, "type")
                .is_some_and(|v| matches!(v, "separator" | "continuationSeparator" | "continuationNotice"))
                || val(n, "id").is_some_and(|v| matches!(v, "-1" | "0")))
        {
            return;
        }
        if w(n, "fldSimple") {
            let instr = val(n, "instr").unwrap_or("").split_whitespace().next().unwrap_or("");
            out.push_str(&format!("[field:{}]", instr.to_ascii_uppercase()));
            return;
        }
        if w(n, "fldChar") {
            match val(n, "fldCharType") {
                Some("separate") => *in_result = true,
                Some("end") | Some("begin") => *in_result = false,
                _ => {}
            }
            return;
        }
        if w(n, "instrText") {
            let instr = n.text().unwrap_or("").split_whitespace().next().unwrap_or("");
            if !instr.is_empty() {
                out.push_str(&format!("[field:{}]", instr.to_ascii_uppercase()));
            }
            return;
        }
        if w(n, "t") || m(n, "t") {
            if !*in_result {
                out.push_str(n.text().unwrap_or(""));
            }
            return;
        }
        if w(n, "tab") {
            out.push('\t');
            return;
        }
        if w(n, "br") {
            out.push('\n');
            return;
        }
        if w(n, "drawing") || w(n, "pict") {
            out.push_str("[drawing]");
            return;
        }
        let prior = out.len();
        for c in n.children().filter(|x| x.is_element()) {
            walk(c, out, in_result);
        }
        if w(n, "p") && out.len() > prior {
            out.push('\n');
        }
    }
    walk(root, &mut out, &mut false);
    out
}

pub(super) fn is_marker(n: Node<'_, '_>) -> Option<usize> {
    if !w(n, "bookmarkStart") {
        return None;
    }
    val(n, "name")?.strip_prefix(MARK)?.parse().ok()
}
pub(super) fn is_ignored(n: Node<'_, '_>) -> bool {
    matches!(
        n.tag_name().name(),
        "bookmarkStart"
            | "bookmarkEnd"
            | "proofErr"
            | "commentRangeStart"
            | "commentRangeEnd"
            | "lastRenderedPageBreak"
            | "permStart"
            | "permEnd"
    ) && n.tag_name().namespace() == Some(W)
}
pub(super) fn canonical(n: Node<'_, '_>, out: &mut String) {
    if !n.is_element() || is_ignored(n) {
        return;
    }
    let name = n.tag_name().name();
    // Ignore properties that do not carry Markdown semantics, along with
    // Word's transient editing IDs. Retain paragraph style and list nesting.
    if matches!(name, "rPr" | "pPr" | "tblPr" | "tcPr" | "trPr" | "sectPr")
        && n.tag_name().namespace() == Some(W)
    {
        return;
    }
    out.push('<');
    out.push_str(name);
    let mut attrs: Vec<_> = n
        .attributes()
        .filter(|a| !a.name().starts_with("rsid") && !matches!(a.name(), "paraId" | "textId" | "dirty"))
        .map(|a| (a.name(), a.value()))
        .collect();
    attrs.sort();
    for (k, v) in attrs {
        out.push_str(k);
        out.push('=');
        out.push_str(v);
        out.push(';');
    }
    out.push('>');
    if name == "instrText" {
        // Editors trim and respace field instructions when they save.
        out.push_str(&n.text().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" "));
    } else if matches!(name, "t" | "delText") {
        out.push_str(n.text().unwrap_or(""));
    }
    for c in n.children().filter(|c| c.is_element()) {
        canonical(c, out);
    }
    out.push_str("</");
    out.push_str(name);
    out.push('>');
}

/// How a table cell spans columns and rows, spelled the same whether the
/// editor writes the default `continue` of a vertical merge or leaves it out.
pub(super) fn cell_merge(cell: Node<'_, '_>) -> String {
    let mut sig = String::new();
    if let Some(p) = child(cell, "tcPr") {
        if let Some(span) = child(p, "gridSpan").and_then(|g| val(g, "val")).filter(|v| *v != "1") {
            sig.push_str(&format!("<span {span}>"));
        }
        if let Some(merge) = child(p, "vMerge") {
            sig.push_str(if val(merge, "val") == Some("restart") { "<vMerge restart>" } else { "<vMerge>" });
        }
    }
    sig
}

#[derive(Debug, Clone)]
pub(super) struct Segment<'a, 'i> {
    pub(super) id: Option<usize>,
    pub(super) nodes: Vec<Node<'a, 'i>>,
}

/// Recognize markers both at body level and after Word has moved them into a
/// paragraph. Refuse overlapping or partial ranges rather than silently merge.
pub(super) fn segments<'a, 'i>(doc: &'a Document<'i>) -> Result<Vec<Segment<'a, 'i>>> {
    let body = doc.descendants().find(|n| w(*n, "body")).ok_or_else(|| err("Word document has no body"))?;
    let mut result = Vec::<Segment>::new();
    let mut active = None::<(usize, String)>;
    let mut seen = HashSet::new();
    let markers: HashSet<String> = body
        .descendants()
        .filter_map(|n| is_marker(n).and_then(|_| val(n, "id")))
        .map(str::to_owned)
        .collect();
    let push = |nodes: &mut Vec<Segment<'a, 'i>>, id: Option<usize>, n: Node<'a, 'i>| {
        if let Some(last) = nodes.last_mut().filter(|s| s.id == id) {
            last.nodes.push(n);
        } else {
            nodes.push(Segment { id, nodes: vec![n] });
        }
    };
    for n in body.children().filter(|n| n.is_element()) {
        let starts: Vec<_> = n
            .descendants()
            .filter_map(|x| is_marker(x).map(|id| (id, val(x, "id").unwrap_or("").to_owned())))
            .collect();
        let ends: Vec<_> = n
            .descendants()
            .filter(|x| w(*x, "bookmarkEnd"))
            .filter_map(|x| val(x, "id"))
            .filter(|id| markers.contains(*id))
            .collect();
        if starts.len() > 1 || ends.len() > 1 {
            return Err(err(
                "multiple source ranges inside a merged Word block; use --original to recover source",
            ));
        }
        if let Some((id, bookmark)) = starts.first() {
            if active.is_some() || bookmark.is_empty() || !seen.insert(*id) {
                return Err(err("overlapping or duplicate mdpack bookmarks"));
            }
            active = Some((*id, bookmark.clone()));
        }
        if !is_ignored(n) && !w(n, "sectPr") {
            push(&mut result, active.as_ref().map(|p| p.0), n);
        }
        if let Some(end) = ends.first() {
            if active.as_ref().map(|a| a.1.as_str()) != Some(*end) {
                return Err(err("unmatched mdpack bookmark"));
            }
            // Preserve empty groups as a deliberate deletion.
            let id = active.as_ref().unwrap().0;
            if result.last().is_none_or(|s| s.id != Some(id)) {
                result.push(Segment { id: Some(id), nodes: Vec::new() });
            }
            active = None;
        }
    }
    if active.is_some() {
        return Err(err("unclosed mdpack source bookmark"));
    }
    Ok(result)
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub(super) struct Format {
    pub(super) bold: bool,
    pub(super) italic: bool,
    pub(super) strike: bool,
    pub(super) underline: bool,
    pub(super) mono: bool,
    pub(super) mark: bool,
    pub(super) vertical: String,
}
pub(super) fn on(n: Node<'_, '_>, name: &str) -> bool {
    child(n, name).is_some_and(|c| !matches!(val(c, "val"), Some("0" | "false" | "off" | "none")))
}
pub(super) fn format(r: Node<'_, '_>) -> Format {
    let Some(p) = child(r, "rPr") else {
        return Format::default();
    };
    let s = property(p, "rStyle").unwrap_or("");
    Format {
        bold: s == "Strong" || on(p, "b"),
        italic: s == "Emphasis" || on(p, "i"),
        strike: on(p, "strike"),
        underline: on(p, "u") && s != "Hyperlink",
        mono: s == "InlineCode",
        mark: child(p, "highlight").is_some()
            || child(p, "shd").is_some_and(|x| val(x, "fill").is_some_and(|v| v != "auto" && v != "FFFFFF")),
        vertical: property(p, "vertAlign").unwrap_or("").to_owned(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Piece {
    Text(Format, String),
    Other { signature: String, markdown: Option<String> },
}
/// A web address as editors leave it: LibreOffice adds the `/` of an empty path.
pub(super) fn same_url(url: &str) -> &str {
    match url.split_once("://") {
        Some((_, rest)) if rest.find('/') == Some(rest.len() - 1) => &url[..url.len() - 1],
        _ => url,
    }
}

/// What pieces mean, leaving out the Markdown they would be written as: that is
/// derived, and how well it can be derived differs between editors' spellings.
pub(super) fn signature_of(pieces: &[Piece]) -> String {
    let mut out = String::new();
    for p in pieces {
        match p {
            Piece::Text(f, t) => out.push_str(&format!("T({f:?},{t:?})")),
            Piece::Other { signature, .. } => out.push_str(&format!("O({signature})")),
        }
    }
    out
}
pub(super) fn text(out: &mut Vec<Piece>, f: Format, s: &str) {
    if s.is_empty() {
        return;
    }
    if let Some(Piece::Text(old, v)) = out.last_mut().filter(|p| matches!(p,Piece::Text(g,_) if *g==f)) {
        let _ = old;
        v.push_str(s);
    } else {
        out.push(Piece::Text(f, s.to_owned()));
    }
}
pub(super) fn esc(s: &str) -> String {
    let mut out = String::new();
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let prefix = line.bytes().take_while(|b| b.is_ascii_digit()).count();
        for (at, c) in line.char_indices() {
            let syntax = "\\`*_{}[]<>#|~^=$".contains(c)
                || (at == 0 && matches!(c, '-' | '+' | '!'))
                || (at == prefix
                    && prefix > 0
                    && matches!(c, '.' | ')')
                    && line[at + 1..].starts_with(char::is_whitespace));
            if syntax {
                out.push('\\');
            }
            out.push(c);
        }
    }
    out
}
pub(super) fn formatted(f: &Format, s: &str) -> String {
    if f.mono {
        let max = s.split(|c| c != '`').map(str::len).max().unwrap_or(0) + 1;
        let tick = "`".repeat(max.max(1));
        return format!("{tick} {s} {tick}");
    }
    let mut out = esc(s).replace('\n', "  \n");
    if f.bold && f.italic {
        out = format!("***{out}***");
    } else if f.bold {
        out = format!("**{out}**");
    } else if f.italic {
        out = format!("*{out}*");
    }
    if f.strike {
        out = format!("~~{out}~~");
    }
    if f.underline {
        out = format!("<u>{out}</u>");
    }
    if f.mark {
        out = format!("=={out}==");
    }
    match f.vertical.as_str() {
        "superscript" => out = format!("<sup>{out}</sup>"),
        "subscript" => out = format!("<sub>{out}</sub>"),
        _ => {}
    }
    out
}
pub(super) fn pieces_markdown(p: &[Piece]) -> Result<String> {
    let mut out = String::new();
    for p in p {
        match p {
            Piece::Text(f, s) => out.push_str(&formatted(f, s)),
            Piece::Other { markdown: Some(s), .. } => out.push_str(s),
            Piece::Other { signature, .. } => {
                return Err(err(format!(
                    "edited unsupported Word content ({signature}); use --original to restore unchanged source"
                )));
            }
        }
    }
    Ok(out)
}

pub(super) fn drawing(n: Node<'_, '_>, d: &WordData, project: Option<&Path>) -> Result<Piece> {
    let Some(blip) = n.descendants().find(|x| x.has_tag_name((A, "blip"))) else {
        return Ok(unsupported(n));
    };
    let Some(id) = blip.attribute((R, "embed")).or_else(|| blip.attribute((R, "link"))) else {
        return Ok(unsupported(n));
    };
    let Some((target, external)) = d.rels.get(id) else {
        return Ok(unsupported(n));
    };
    let alt = n
        .descendants()
        .find(|x| x.tag_name().name() == "docPr")
        .and_then(|x| x.attribute("descr"))
        .unwrap_or("");
    if *external {
        return Ok(Piece::Other {
            signature: format!("image:{target}:{alt}"),
            markdown: Some(format!("![{}](<{}>)", esc(alt), target.replace('>', "%3E"))),
        });
    }
    let Some(bytes) = d.media.get(target) else {
        return Ok(unsupported(n));
    };
    // A picture with an SVG original is the SVG: editors regenerate the PNG
    // preview beside it, but keep the vector picture unchanged.
    let svg = n
        .descendants()
        .find(|x| x.tag_name().name() == "svgBlip")
        .and_then(|x| x.attribute((R, "embed")))
        .and_then(|id| d.rels.get(id))
        .and_then(|(t, ext)| (!ext).then(|| d.media.get(t)).flatten());
    let (hash, bytes, target) = match svg {
        Some(svg_bytes) => (digest(svg_bytes), svg_bytes, "picture.svg".to_owned()),
        None => (digest(bytes), bytes, target.clone()),
    };
    let target = &target;
    let extension = target
        .rsplit_once('.')
        .map(|(_, e)| e)
        .filter(|e| e.len() <= 5 && e.bytes().all(|b| b.is_ascii_alphanumeric()))
        .unwrap_or("bin");
    if let Some(existing) = d.assets.get(&hash) {
        return Ok(Piece::Other {
            signature: format!("image:{hash}:{alt}"),
            markdown: Some(format!("![{}](<{}>)", esc(alt), existing.replace('>', "%3E"))),
        });
    }
    let name = format!("assets/word-{}.{}", &hash[..24], extension);
    if let Some(project) = project {
        let p = project.join(&name);
        fs::create_dir_all(p.parent().unwrap())?;
        if p.exists() {
            if fs::read(&p)? != *bytes {
                return Err(err("image name collision"));
            }
        } else {
            fs::write(&p, bytes)?;
        }
    }
    Ok(Piece::Other {
        signature: format!("image:{hash}:{alt}"),
        markdown: Some(format!("![{}]({name})", esc(alt))),
    })
}
pub(super) fn unsupported(n: Node<'_, '_>) -> Piece {
    let mut raw = String::new();
    canonical(n, &mut raw);
    Piece::Other { signature: format!("{}:{}", n.tag_name().name(), digest(raw.as_bytes())), markdown: None }
}

pub(super) fn tex(n: Node<'_, '_>) -> Option<String> {
    if !n.is_element() {
        return Some(String::new());
    }
    if n.tag_name().namespace() != Some(M) {
        return Some(String::new());
    }
    let name = n.tag_name().name();
    if name.ends_with("Pr") {
        return Some(String::new());
    }
    if name == "t" {
        return Some(n.text().unwrap_or("").to_owned());
    }
    let arg = |tag| n.children().find(|x| m(*x, tag)).and_then(tex);
    match name {
        "oMath" | "oMathPara" | "r" | "e" | "num" | "den" | "sub" | "sup" | "deg" => {
            let mut s = String::new();
            for c in n.children().filter(|x| x.is_element()) {
                s.push_str(&tex(c)?);
            }
            Some(s)
        }
        "f" => Some(format!("\\frac{{{}}}{{{}}}", arg("num")?, arg("den")?)),
        "sSup" => Some(format!("{{{}}}^{{{}}}", arg("e")?, arg("sup")?)),
        "sSub" => Some(format!("{{{}}}_{{{}}}", arg("e")?, arg("sub")?)),
        "sSubSup" => Some(format!("{{{}}}_{{{}}}^{{{}}}", arg("e")?, arg("sub")?, arg("sup")?)),
        "rad" => {
            let degree = arg("deg").unwrap_or_default();
            let body = arg("e")?;
            if degree.is_empty() {
                Some(format!("\\sqrt{{{body}}}"))
            } else {
                Some(format!("\\sqrt[{degree}]{{{body}}}"))
            }
        }
        _ => None,
    }
}
/// OMML as it means, not as it was written: editors split and merge runs, drop
/// run fonts and spacing characters, and spell out default delimiters.
/// What a formula shows, in the order it shows it, with the structure that
/// changes its meaning (scripts, fractions, radicals, delimiters, rows). Editors
/// rewrite OMML when they save it (LibreOffice turns an equation array into a
/// matrix, an overbar accent into a bar, a delimiter into bracket characters,
/// `a/b` into a linear fraction, and drops run styles), so the signature keeps
/// only what such a rewrite leaves alone.
fn math_skeleton(n: Node<'_, '_>, out: &mut String) {
    for c in n.children().filter(|c| c.is_element() && c.tag_name().namespace() == Some(M)) {
        math_node(c, out);
    }
}
fn math_child(n: Node<'_, '_>, name: &str) -> String {
    let mut s = String::new();
    if let Some(c) = n.children().find(|x| m(*x, name)) {
        math_skeleton(c, &mut s);
    }
    s
}
fn math_prop(n: Node<'_, '_>, name: &str) -> Option<String> {
    let pr = n.children().find(|x| m(*x, &format!("{}Pr", n.tag_name().name())))?;
    let v = pr.children().find(|x| m(*x, name))?;
    Some(
        v.attribute((M, "val")).or_else(|| v.attributes().next().map(|a| a.value())).unwrap_or("").to_owned(),
    )
}
fn math_node(c: Node<'_, '_>, out: &mut String) {
    let name = c.tag_name().name();
    match name {
        n if n.ends_with("Pr") => {}
        "r" => {
            for t in c.children().filter(|x| m(*x, "t")) {
                for ch in t.text().unwrap_or("").chars() {
                    match ch {
                        // Spacing, alignment marks and LibreOffice's escapes.
                        c if c.is_whitespace() => {}
                        '\u{200b}' | '&' | '\\' => {}
                        // LibreOffice writes U+2223 DIVIDES as an ASCII bar.
                        '\u{2223}' => out.push('|'),
                        c => out.push(c),
                    }
                }
            }
        }
        "sSub" => out.push_str(&format!("{}_({})", math_child(c, "e"), math_child(c, "sub"))),
        "sSup" => out.push_str(&format!("{}^({})", math_child(c, "e"), math_child(c, "sup"))),
        "sSubSup" => out.push_str(&format!(
            "{}_({})^({})",
            math_child(c, "e"),
            math_child(c, "sub"),
            math_child(c, "sup")
        )),
        "sPre" => out.push_str(&format!(
            "_({})^({}){}",
            math_child(c, "sub"),
            math_child(c, "sup"),
            math_child(c, "e")
        )),
        "f" => out.push_str(&format!("{}/{}", math_child(c, "num"), math_child(c, "den"))),
        "rad" => out.push_str(&format!("√({})({})", math_child(c, "deg"), math_child(c, "e"))),
        "nary" => out.push_str(&format!(
            "{}_({})^({}){}",
            math_prop(c, "chr").unwrap_or_else(|| "∫".into()),
            math_child(c, "sub"),
            math_child(c, "sup"),
            math_child(c, "e")
        )),
        // Limits above and below, nested either way round, read as one operator
        // with both limits, as LibreOffice writes an n-ary operator it lacks.
        "limLow" | "limUpp" => {
            let other = if name == "limLow" { "limUpp" } else { "limLow" };
            let base = c.children().find(|x| m(*x, "e"));
            let inner = base.and_then(|e| {
                let kids: Vec<_> = e.children().filter(|x| x.is_element()).collect();
                (kids.len() == 1 && m(kids[0], other)).then(|| kids[0])
            });
            let (body, low, high) = match inner {
                Some(i) if name == "limLow" => {
                    (math_child(i, "e"), math_child(c, "lim"), math_child(i, "lim"))
                }
                Some(i) => (math_child(i, "e"), math_child(i, "lim"), math_child(c, "lim")),
                None if name == "limLow" => (math_child(c, "e"), math_child(c, "lim"), String::new()),
                None => (math_child(c, "e"), String::new(), math_child(c, "lim")),
            };
            out.push_str(&format!("{body}_({low})^({high})"));
        }
        "acc" => {
            let chr = math_prop(c, "chr").unwrap_or_else(|| "\u{302}".into());
            let chr =
                if matches!(chr.as_str(), "\u{305}" | "\u{af}" | "\u{203e}") { "‾".into() } else { chr };
            out.push_str(&format!("{chr}({})", math_child(c, "e")));
        }
        "bar" => {
            let top = math_prop(c, "pos").as_deref() == Some("top");
            out.push_str(&format!("{}({})", if top { "‾" } else { "_" }, math_child(c, "e")));
        }
        "d" => {
            let beg = math_prop(c, "begChr").unwrap_or_else(|| "(".into());
            let end = math_prop(c, "endChr").unwrap_or_else(|| ")".into());
            let sep = math_prop(c, "sepChr").unwrap_or_else(|| "|".into());
            let parts: Vec<String> = c
                .children()
                .filter(|x| m(*x, "e"))
                .map(|e| {
                    let mut s = String::new();
                    math_skeleton(e, &mut s);
                    s
                })
                .collect();
            out.push_str(&beg);
            out.push_str(&parts.join(&sep));
            out.push_str(&end);
        }
        "eqArr" | "m" => {
            let rows: Vec<String> = if name == "m" {
                c.children()
                    .filter(|x| m(*x, "mr"))
                    .map(|r| {
                        let mut s = String::new();
                        math_skeleton(r, &mut s);
                        s
                    })
                    .collect()
            } else {
                c.children()
                    .filter(|x| m(*x, "e"))
                    .map(|e| {
                        let mut s = String::new();
                        math_skeleton(e, &mut s);
                        s
                    })
                    .collect()
            };
            out.push('[');
            out.push_str(&rows.join("\\"));
            out.push(']');
        }
        // Functions, boxes, groups, phantoms, math paragraphs: their content.
        _ => math_skeleton(c, out),
    }
}

/// Version of the block fingerprints stored in a manifest's `group_hashes`.
pub(super) const FINGERPRINT: u32 = 2;

pub(super) const EMPTY_MATH: &str = "math:empty";

pub(super) fn math_piece(n: Node<'_, '_>, display: bool) -> Piece {
    let mut raw = String::new();
    math_skeleton(n, &mut raw);
    if std::env::var_os("MDPACK_DEBUG_MATH").is_some() {
        eprintln!("MATH {} {raw}", &digest(raw.as_bytes())[..12]);
    }
    // An inline formula with no characters left: LibreOffice empties some
    // formulas it cannot read (such as an unbalanced `[a,b)`) when it saves.
    if !display && !n.descendants().any(|x| m(x, "t") && x.text().is_some_and(|t| !t.trim().is_empty())) {
        return Piece::Other { signature: EMPTY_MATH.into(), markdown: None };
    }
    let markdown = tex(n).map(|t| if display { format!("$$\n{t}\n$$") } else { format!("${t}$") });
    Piece::Other { signature: format!("math:{}", digest(raw.as_bytes())), markdown }
}

pub(super) fn inlines(
    n: Node<'_, '_>,
    d: &WordData,
    project: Option<&Path>,
    out: &mut Vec<Piece>,
) -> Result<()> {
    for c in n.children().filter(|x| x.is_element()) {
        if is_ignored(c) || w(c, "pPr") || w(c, "rPr") {
            continue;
        }
        if w(c, "r") {
            let f = format(c);
            for value in c.children().filter(|x| x.is_element()) {
                if w(value, "rPr") || is_ignored(value) {
                    continue;
                }
                if w(value, "t") {
                    text(out, f.clone(), value.text().unwrap_or(""));
                } else if w(value, "tab") {
                    text(out, f.clone(), "\t");
                } else if w(value, "br") || w(value, "cr") {
                    text(out, f.clone(), "\n");
                } else if w(value, "drawing") || w(value, "pict") {
                    out.push(drawing(value, d, project)?);
                } else if w(value, "footnoteReference") {
                    let id = val(value, "id").unwrap_or("");
                    let label = d.note_labels.get(id);
                    out.push(Piece::Other {
                        signature: format!("footnote:{}", label.map_or(id, String::as_str)),
                        markdown: label.map(|l| format!("[^{l}]")),
                    });
                } else if w(value, "instrText") || w(value, "fldChar") {
                    out.push(unsupported(value));
                } else if w(value, "footnoteRef") || w(value, "endnoteRef") {
                    // The note's own number mark: generated, not text.
                } else if w(value, "noBreakHyphen") {
                    text(out, f.clone(), "‑");
                } else {
                    out.push(unsupported(value));
                }
            }
        } else if w(c, "hyperlink") {
            let mut inner = Vec::new();
            inlines(c, d, project, &mut inner)?;
            let target = c
                .attribute((R, "id"))
                .and_then(|id| d.rels.get(id))
                .map(|p| p.0.clone())
                .or_else(|| val(c, "anchor").map(|a| format!("#{a}")));
            // LibreOffice may write literal Unicode instead of percent-encoded
            // UTF-8. Compare URI spellings without decoding reserved delimiters.
            let normalized = target.as_deref().map(same_url).map(crate::docx::package::uri);
            let sig = format!("link:{normalized:?}:{}", signature_of(&inner));
            let md = pieces_markdown(&inner)
                .ok()
                .zip(target)
                .map(|(s, t)| format!("[{s}](<{}>)", t.replace('>', "%3E")));
            out.push(Piece::Other { signature: sig, markdown: md });
        } else if m(c, "oMath") || m(c, "oMathPara") {
            out.push(math_piece(c, m(c, "oMathPara")));
        } else if c.tag_name().name() == "AlternateContent" {
            let pick = if d.fallback.get() { "Fallback" } else { "Choice" };
            let branch = c
                .children()
                .find(|x| x.tag_name().name() == pick)
                .or_else(|| c.children().find(|x| x.tag_name().name() == "Fallback"));
            match branch {
                Some(b) => inlines(b, d, project, out)?,
                None => out.push(unsupported(c)),
            }
        } else if w(c, "smartTag") || w(c, "ins") || w(c, "moveTo") || w(c, "customXml") {
            // Tracked insertions are refused before reconciliation unless the
            // caller explicitly accepts them; then they read as ordinary text.
            inlines(c, d, project, out)?;
        } else if w(c, "del") || w(c, "moveFrom") {
            // Accepted deletions: nothing to read.
        } else if w(c, "sdt") {
            if let Some(check) = c.descendants().find(|x| x.tag_name().name() == "checked") {
                let on = check
                    .attributes()
                    .find(|a| a.name() == "val")
                    .is_some_and(|a| matches!(a.value(), "1" | "true"));
                out.push(Piece::Other {
                    signature: format!("checkbox:{on}"),
                    markdown: Some(if on { "[x] " } else { "[ ] " }.to_owned()),
                });
            } else if let Some(content) = child(c, "sdtContent") {
                inlines(content, d, project, out)?;
            } else {
                out.push(unsupported(c));
            }
        } else {
            out.push(unsupported(c));
        }
    }
    Ok(())
}
pub(super) fn paragraph_signature(p: Node<'_, '_>, d: &WordData) -> Result<String> {
    let mut pieces = Vec::new();
    inlines(p, d, None, &mut pieces)?;
    let numbering = numbering(p, d);
    Ok(format!("p:{}:{numbering:?}:[{}]", style(p), signature_of(&pieces)))
}
pub(super) fn numbering(p: Node<'_, '_>, d: &WordData) -> Option<(usize, bool)> {
    let n = child(child(p, "pPr")?, "numPr")?;
    let level = property(n, "ilvl").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0).min(8);
    let num = property(n, "numId")?;
    if num == "0" {
        return None;
    }
    Some((level, d.numbered.get(num).and_then(|v| v.get(level)).copied().unwrap_or(false)))
}
pub(super) fn fingerprint(nodes: &[Node<'_, '_>], d: &WordData) -> Result<String> {
    let out = fingerprint_text(nodes, d)?;
    if std::env::var_os("MDPACK_DEBUG_FP").is_some() {
        eprintln!("FP {} {}", &digest(out.as_bytes())[..12], out.chars().take(3000).collect::<String>());
    }
    Ok(digest(out.as_bytes()))
}
fn fingerprint_text(nodes: &[Node<'_, '_>], d: &WordData) -> Result<String> {
    let mut out = String::new();
    for n in nodes {
        if w(*n, "p") {
            out.push_str(&paragraph_signature(*n, d)?);
        } else if w(*n, "tbl") {
            out.push_str("table{");
            for row in n.children().filter(|x| w(*x, "tr")) {
                out.push_str("row{");
                for cell in row.children().filter(|x| w(*x, "tc")) {
                    out.push_str("cell{");
                    out.push_str(&cell_merge(cell));
                    out.push_str(&fingerprint_text(
                        &cell.children().filter(|x| x.is_element() && !w(*x, "tcPr")).collect::<Vec<_>>(),
                        d,
                    )?);
                    out.push('}');
                }
                out.push('}');
            }
            out.push('}');
        } else {
            let mut raw = String::new();
            canonical(*n, &mut raw);
            out.push_str(&raw);
        }
        out.push('\0');
    }
    Ok(out)
}

pub(super) struct Inspection {
    pub group_hashes: HashMap<usize, String>,
    pub unmarked: Vec<String>,
    pub body_hash: String,
    pub auxiliary_hash: String,
}
pub(super) fn inspect<Rd: Read + Seek>(zip: &mut ZipArchive<Rd>) -> Result<Inspection> {
    let data = WordData::load(zip)?;
    let doc = xml(&data.document)?;
    let body = doc.descendants().find(|n| w(*n, "body")).ok_or_else(|| err("Word body missing"))?;
    let all: Vec<_> =
        body.children().filter(|n| n.is_element() && !is_ignored(*n) && !w(*n, "sectPr")).collect();
    let body_hash = fingerprint(&all, &data)?;
    let mut group_hashes = HashMap::new();
    let mut unmarked = Vec::new();
    for s in segments(&doc)? {
        let hash = fingerprint(&s.nodes, &data)?;
        if let Some(id) = s.id {
            group_hashes.insert(id, hash);
        } else {
            unmarked.push(hash);
        }
    }
    Ok(Inspection { group_hashes, unmarked, body_hash, auxiliary_hash: data.auxiliary_hash })
}

pub(super) fn para(p: Node<'_, '_>, d: &WordData, project: &Path, heading: Option<u8>) -> Result<String> {
    let mut pieces = Vec::new();
    inlines(p, d, Some(project), &mut pieces)?;
    let style = style(p);
    // A heading's default Latin bold is not Markdown emphasis.
    let h = heading
        .or_else(|| style.strip_prefix("Heading").and_then(|v| v.parse::<u8>().ok()))
        .or_else(|| (style == "Title").then_some(1));
    if h.is_some() || matches!(style, "TableHead" | "TableHeadSmall") {
        for piece in &mut pieces {
            if let Piece::Text(f, _) = piece {
                f.bold = false;
            }
        }
    }
    let content = pieces_markdown(&pieces)?;
    if let Some(level) = h {
        return Ok(format!("{} {}", "#".repeat(level.clamp(1, 6) as usize), content.trim()));
    }
    if let Some((depth, ordered)) = numbering(p, d) {
        return Ok(format!("{}{} {}", "  ".repeat(depth), if ordered { "1." } else { "-" }, content));
    }
    if matches!(style, "Quote") {
        return Ok(format!("> {}", content.replace('\n', "\n> ")));
    }
    if matches!(style, "Spacer") {
        return Ok(String::new());
    }
    if style == "SourceCode" {
        return Err(err("edited code block requires its source-group mapping"));
    }
    if matches!(style, "Author" | "Abstract" | "TOCHeading") || style.starts_with("TOC") {
        return Err(err("generated title/contents editing is unsupported; use --original to recover source"));
    }
    if style == "HorizontalRule" {
        return Ok("---".into());
    }
    Ok(content)
}
pub(super) fn table(n: Node<'_, '_>, d: &WordData, project: &Path) -> Result<String> {
    let mut rows = Vec::new();
    for r in n.children().filter(|x| w(*x, "tr")) {
        let mut cells = Vec::new();
        for c in r.children().filter(|x| w(*x, "tc")) {
            if child(c, "tcPr")
                .is_some_and(|p| child(p, "gridSpan").is_some() || child(p, "vMerge").is_some())
            {
                return Err(err("edited merged table cells are not covered by Markdown pipe tables"));
            }
            if c.children().any(|x| w(x, "tbl")) {
                return Err(err("edited nested table is not covered"));
            }
            let mut ps = Vec::new();
            for p in c.children().filter(|x| w(*x, "p")) {
                ps.push(para(p, d, project, None)?.replace('\n', "<br>"));
            }
            cells.push(ps.join("<br>"));
        }
        rows.push(cells);
    }
    if rows.is_empty() {
        return Ok(String::new());
    }
    let len = rows[0].len();
    if len == 0 || rows.iter().any(|r| r.len() != len) {
        return Err(err("edited Word table has irregular rows"));
    }
    let mut lines = Vec::new();
    for (i, r) in rows.into_iter().enumerate() {
        lines.push(format!("| {} |", r.join(" | ")));
        if i == 0 {
            lines.push(format!("| {} |", vec!["---"; len].join(" | ")));
        }
    }
    Ok(lines.join("\n"))
}
pub(super) fn render_nodes(
    nodes: &[Node<'_, '_>],
    d: &WordData,
    project: &Path,
    group: Option<&crate::docx::SourceGroup>,
) -> Result<String> {
    if let Some(g) = group {
        if g.kind == "code" {
            if crate::diagram::is_diagram(&g.language) {
                return Err(err(
                    "a modified rendered diagram cannot be converted back into its original Mermaid/flow source",
                ));
            }
            let mut lines = Vec::new();
            for n in nodes {
                if !w(*n, "p")
                    || !matches!(style(*n), "SourceCode" | "Spacer")
                    || n.descendants()
                        .any(|x| w(x, "drawing") || w(x, "pict") || m(x, "oMath") || w(x, "hyperlink"))
                {
                    return Err(err("new or unsupported content inside edited code range"));
                }

                for p in n.descendants().filter(|x| w(*x, "p") && style(*x) == "SourceCode") {
                    let text: String = p
                        .descendants()
                        .filter_map(|x| {
                            if w(x, "t") {
                                x.text()
                            } else if w(x, "tab") {
                                Some("\t")
                            } else if w(x, "br") {
                                Some("\n")
                            } else {
                                None
                            }
                        })
                        .collect();
                    lines.push(text);
                }
            }
            if !lines.is_empty() {
                let code = lines.join("\n");
                let fence = "`".repeat(code.split(|x| x != '`').map(str::len).max().unwrap_or(0).max(2) + 1);
                return Ok(format!("{fence}{}\n{code}\n{fence}", g.language));
            }
            return Err(err("edited code block structure is not recognizable"));
        }
        if g.kind == "math" {
            if nodes.iter().any(|n| {
                w(*n, "tbl")
                    || n.descendants().any(|x| {
                        w(x, "t") && x.text().is_some_and(|t| !t.trim().is_empty()) || w(x, "drawing")
                    })
            }) {
                return Err(err(
                    "numbered equation or mixed content cannot be reconstructed without losing text",
                ));
            }
            let eq: Vec<_> = nodes
                .iter()
                .flat_map(|n| n.descendants())
                .filter(|n| m(*n, "oMath") && !n.ancestors().skip(1).any(|a| m(a, "oMath")))
                .collect();
            if eq.len() == 1 {
                return tex(eq[0])
                    .map(|t| format!("$$\n{t}\n$$"))
                    .ok_or_else(|| err("edited OMML equation uses unsupported constructs"));
            }
            return Err(err("modified equation group is ambiguous"));
        }
    }
    let mut blocks = Vec::new();
    for (i, n) in nodes.iter().enumerate() {
        let s = if w(*n, "p") {
            para(*n, d, project, group.and_then(|g| if i == 0 { g.heading } else { None }))?
        } else if w(*n, "tbl") {
            table(*n, d, project)?
        } else if m(*n, "oMath") || m(*n, "oMathPara") {
            tex(*n).map(|t| format!("$$\n{t}\n$$")).ok_or_else(|| err("edited equation unsupported"))?
        } else {
            return Err(err(format!("edited unsupported Word block: {}", n.tag_name().name())));
        };
        if !s.is_empty() {
            blocks.push(s);
        }
    }
    let separator = if group.is_some_and(|g| g.kind == "list") { "\n" } else { "\n\n" };
    Ok(blocks.join(separator))
}

pub(super) struct Reconciled {
    pub markdown: String,
    pub reused: usize,
    pub rewritten: usize,
}
pub(super) fn reconcile<Rd: Read + Seek>(
    zip: &mut ZipArchive<Rd>,
    manifest: &Manifest,
    source: &str,
    project: &Path,
) -> Result<Reconciled> {
    let data = WordData::load(zip)?;
    if data.auxiliary_hash != manifest.auxiliary_hash {
        return Err(err(
            "footnotes, headers, footers or comments changed; automatic reconciliation would lose edits. Use --original for the original project.",
        ));
    }
    let doc = xml(&data.document)?;
    if doc.descendants().any(|n| w(n, "ins") || w(n, "del") || w(n, "moveFrom") || w(n, "moveTo")) {
        return Err(err("unresolved Word tracked changes: accept or reject them in a copy before unpacking"));
    }
    let seg = segments(&doc)?;
    let groups = &manifest.groups;
    if groups.iter().enumerate().any(|(i, g)| {
        g.start > source.len() || !source.is_char_boundary(g.start) || i > 0 && g.start < groups[i - 1].start
    }) {
        return Err(err("source group offsets cannot be reconciled safely"));
    }
    let slice =
        |i: usize| -> &str { &source[groups[i].start..groups.get(i + 1).map_or(source.len(), |g| g.start)] };
    let seen: HashSet<usize> = seg.iter().filter_map(|s| s.id).collect();
    if seen.is_empty() && !manifest.group_hashes.is_empty() {
        return Err(err("editor removed all source bookmarks; cannot infer edits safely. Use --original."));
    }
    for (i, g) in groups.iter().enumerate() {
        if g.visible
            && !seen.contains(&i)
            && slice(i).lines().any(|l| l.trim_start().starts_with('[') && l.contains("]:"))
        {
            return Err(err("deleted Word block shares its source span with reference definitions"));
        }
    }
    // Retain unrendered source blocks (reference definitions, footnotes, etc.)
    // attached to the next surviving visible group or to the final source tail.
    let mut hidden: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
    for (i, g) in groups.iter().enumerate().filter(|(_, g)| !g.visible) {
        let next = (i + 1..groups.len()).find(|j| groups[*j].visible && seen.contains(j));
        let _ = g;
        hidden.entry(next).or_default().push(i);
    }
    let mut out = source[..groups.first().map_or(source.len(), |g| g.start)].to_owned();
    let mut reused = 0;
    let mut rewritten = 0;
    let mut previous_source = None::<usize>;
    let append = |out: &mut String, previous: &mut Option<usize>, i: usize| {
        if previous.is_some_and(|p| p + 1 != i) && !out.ends_with("\n\n") {
            if out.ends_with('\n') {
                out.push('\n');
            } else {
                out.push_str("\n\n");
            }
        }
        out.push_str(slice(i));
        *previous = Some(i);
    };
    let mut expected_unmarked = manifest.unmarked.clone();
    for s in &seg {
        let hash = fingerprint(&s.nodes, &data)?;
        if let Some(i) = s.id {
            let group = groups.get(i).filter(|g| g.visible).ok_or_else(|| err("unknown source group"))?;
            if let Some(indices) = hidden.remove(&Some(i)) {
                for j in indices {
                    append(&mut out, &mut previous_source, j);
                }
            }
            if manifest.group_hashes.get(&i) == Some(&hash) {
                append(&mut out, &mut previous_source, i);
                reused += 1;
            } else {
                if groups.get(i + 1).is_some_and(|g| g.start == group.start)
                    || i > 0 && groups[i - 1].start == group.start
                {
                    return Err(err("multiple source blocks share one byte range; cannot replace safely"));
                }
                let old = slice(i);
                if group.kind == "math"
                    && ["\\label", "\\tag", "\\begin", "\\ref", "\\eqref"].iter().any(|m| old.contains(m))
                {
                    return Err(err(
                        "edited equation has labels, tags, references or environments not safely reversible yet",
                    ));
                }
                // A block span can include reference definitions ignored by the
                // Markdown parser. Do not drop them on editing.
                let suffix =
                    old.lines().find(|line| line.trim_start().starts_with('[') && line.contains("]:"));
                if suffix.is_some() {
                    return Err(err("edited block shares a source span with a reference definition"));
                }
                let new = render_nodes(&s.nodes, &data, project, Some(group))?;
                if !out.is_empty() && !out.ends_with("\n\n") {
                    out.push_str("\n\n");
                }
                if !new.is_empty() {
                    out.push_str(&new);
                    out.push_str("\n\n");
                }
                previous_source = Some(i);
                rewritten += 1;
            }
        } else if let Some(i) = expected_unmarked.iter().position(|v| v == &hash) {
            expected_unmarked.remove(i); // generated metadata/spacers, not source
        } else {
            // New native paragraphs/tables between mapped blocks.
            let new = render_nodes(&s.nodes, &data, project, None)?;
            if !new.is_empty() {
                if !out.is_empty() && !out.ends_with("\n\n") {
                    out.push_str("\n\n");
                }
                out.push_str(&new);
                out.push_str("\n\n");
                rewritten += 1;
            }
        }
    }
    if !expected_unmarked.is_empty() {
        return Err(err(
            "generated title/contents or unmapped Word content changed; refusing ambiguous reconciliation",
        ));
    }
    if let Some(indices) = hidden.remove(&None) {
        for i in indices {
            append(&mut out, &mut previous_source, i);
        }
    }
    if !hidden.is_empty() {
        return Err(err("unplaced source fragments"));
    }
    rewritten += groups.iter().enumerate().filter(|(i, g)| g.visible && !seen.contains(i)).count();
    Ok(Reconciled { markdown: out, reused, rewritten })
}

pub(super) fn remove_bookmarks(raw: &str) -> Result<String> {
    let d = xml(raw)?;
    let ids: HashSet<_> =
        d.descendants().filter(|n| is_marker(*n).is_some()).filter_map(|n| val(n, "id")).collect();
    let ranges = d
        .descendants()
        .filter(|n| {
            is_marker(*n).is_some()
                || (w(*n, "bookmarkEnd") && val(*n, "id").is_some_and(|id| ids.contains(id)))
        })
        .map(|n| n.range())
        .collect();
    Ok(remove_ranges(raw, ranges))
}
