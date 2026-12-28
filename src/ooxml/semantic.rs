//! Semantic selection in WordprocessingML: roles, ids, labels, bookmarks,
//! heading paths, styles, tables, sections, headers and footers.
//!
//! A selection resolves to [`Target`]s: a part plus a canonical element path
//! (see [`super::xml::path`]) that stays valid until that part changes.

use std::collections::BTreeMap;

use roxmltree::{Document, Node};
use serde_json::{Value, json};

use super::pkg::{Fault, Pkg, Res};
use super::props::StyleSheet;
use super::select::{Hit, Selector};
use super::xml::{self, W};

/// What to select. Every field narrows the result.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    pub part: Option<String>,
    pub xpath: Option<String>,
    pub role: Option<String>,
    pub id: Option<String>,
    pub label: Option<String>,
    pub bookmark: Option<String>,
    pub style: Option<String>,
    pub style_def: Option<String>,
    pub text: Option<String>,
    pub text_contains: Option<String>,
    pub text_starts: Option<String>,
    pub text_ends: Option<String>,
    pub heading: Option<String>,
    pub under: Option<String>,
    pub table: Option<usize>,
    pub cell: Option<(usize, usize)>,
    pub section: Option<usize>,
    pub header: Option<String>,
    pub footer: Option<String>,
    pub index: Option<usize>,
    pub namespaces: Vec<(String, String)>,
}

const KEYS: &[&str] = &[
    "part",
    "xpath",
    "role",
    "id",
    "label",
    "bookmark",
    "style",
    "style_def",
    "text",
    "text~",
    "text^",
    "text$",
    "heading",
    "under",
    "table",
    "cell",
    "section",
    "header",
    "footer",
    "index",
];

impl Query {
    /// `role=figure.caption;text~=overview` or a bare structural path.
    pub fn parse_str(s: &str) -> Res<Self> {
        let s = s.trim();
        if s.starts_with('/') {
            return Ok(Self { xpath: Some(s.to_owned()), ..Self::default() });
        }
        let mut q = Self::default();
        // `;` separates pairs, but not inside an xpath's brackets or quotes.
        let mut pairs = Vec::new();
        let (mut depth, mut quote, mut start) = (0i32, None, 0);
        for (i, c) in s.char_indices() {
            match (quote, c) {
                (Some(qc), c) if c == qc => quote = None,
                (Some(_), _) => {}
                (None, '\'' | '"') => quote = Some(c),
                (None, '[' | '(') => depth += 1,
                (None, ']' | ')') => depth -= 1,
                (None, ';') if depth == 0 => {
                    pairs.push(&s[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        pairs.push(&s[start..]);
        for pair in pairs.into_iter().map(str::trim).filter(|p| !p.is_empty()) {
            let (k, v) = pair.split_once('=').ok_or_else(|| {
                Fault::new(
                    "selector.syntax",
                    format!("expected key=value in {pair:?}; keys: {}", KEYS.join(", ")),
                )
            })?;
            q.set(k.trim(), Value::String(v.trim().to_owned()))?;
        }
        Ok(q)
    }

    pub fn from_json(v: &Value) -> Res<Self> {
        match v {
            Value::String(s) => Self::parse_str(s),
            Value::Object(m) => {
                let mut q = Self::default();
                for (k, v) in m {
                    q.set(k, v.clone())?;
                }
                Ok(q)
            }
            _ => Err(Fault::new("selector.syntax", "a selector is a string or an object")),
        }
    }

    fn set(&mut self, k: &str, v: Value) -> Res<()> {
        let s = || -> Res<String> {
            match &v {
                Value::String(s) => Ok(s.clone()),
                Value::Number(n) => Ok(n.to_string()),
                _ => Err(Fault::new("selector.syntax", format!("{k} takes a string"))),
            }
        };
        let n = || -> Res<usize> {
            s()?.parse::<usize>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or_else(|| Fault::new("selector.syntax", format!("{k} takes a number from 1")))
        };
        match k {
            "part" => self.part = Some(s()?),
            "xpath" | "path" => self.xpath = Some(s()?),
            "role" => self.role = Some(s()?),
            "id" => self.id = Some(s()?),
            "label" => self.label = Some(s()?),
            "bookmark" => self.bookmark = Some(s()?),
            "style" => self.style = Some(s()?),
            "style_def" => self.style_def = Some(s()?),
            "text" => self.text = Some(s()?),
            "text~" | "text_contains" => self.text_contains = Some(s()?),
            "text^" | "text_starts" => self.text_starts = Some(s()?),
            "text$" | "text_ends" => self.text_ends = Some(s()?),
            "heading" => self.heading = Some(s()?),
            "under" => self.under = Some(s()?),
            "table" => self.table = Some(n()?),
            "cell" => {
                let cell = match &v {
                    Value::Array(a) if a.len() == 2 => {
                        a[0].as_u64().zip(a[1].as_u64()).map(|(r, c)| (r as usize, c as usize))
                    }
                    _ => s()?
                        .split_once(',')
                        .and_then(|(r, c)| Some((r.trim().parse().ok()?, c.trim().parse().ok()?))),
                };
                self.cell = Some(
                    cell.filter(|(r, c)| *r > 0 && *c > 0)
                        .ok_or_else(|| Fault::new("selector.syntax", "cell takes row,column from 1"))?,
                );
            }
            "section" => self.section = Some(n()?),
            "header" => self.header = Some(s()?),
            "footer" => self.footer = Some(s()?),
            "index" => self.index = Some(n()?),
            "namespaces" => {
                let Value::Object(m) = &v else {
                    return Err(Fault::new("selector.syntax", "namespaces is an object"));
                };
                self.namespaces =
                    m.iter().filter_map(|(p, u)| Some((p.clone(), u.as_str()?.to_owned()))).collect();
            }
            _ => {
                return Err(Fault::new(
                    "selector.syntax",
                    format!("unknown selector key {k:?}; keys: {}", KEYS.join(", ")),
                ));
            }
        }
        Ok(())
    }

    pub fn is_semantic(&self) -> bool {
        self.role.is_some()
            || self.id.is_some()
            || self.label.is_some()
            || self.bookmark.is_some()
            || self.style.is_some()
            || self.text.is_some()
            || self.text_contains.is_some()
            || self.text_starts.is_some()
            || self.text_ends.is_some()
            || self.heading.is_some()
            || self.under.is_some()
    }
}

/// A selected element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub part: String,
    pub path: String,
    /// Set when the selector ended on an attribute or text node.
    pub leaf: Option<String>,
}

/// Facts about one paragraph, for roles and listings.
#[derive(Debug, Clone)]
pub struct Para {
    pub path: String,
    pub style_id: Option<String>,
    pub style_name: Option<String>,
    pub roles: Vec<String>,
    pub text: String,
    pub bookmarks: Vec<String>,
    pub semantic_id: Option<String>,
    pub heading_level: Option<u8>,
    pub heading_path: Vec<String>,
    pub section: usize,
    pub table: Option<(usize, usize, usize)>,
}

/// Semantic ids from a build sidecar: bookmark name → id.
pub type IdMap = BTreeMap<String, String>;

pub fn bookmark_of_id(id: &str) -> String {
    crate::xref::bookmark("n", id)
}

pub fn bookmark_of_label(label: &str) -> String {
    match label.split_once(':') {
        Some(("eq", _)) => crate::xref::equation_bookmark(label),
        Some(("cite", key)) => crate::xref::bookmark("ref", key),
        Some((kind, rest)) => crate::xref::bookmark(kind, rest),
        None => crate::xref::bookmark("ref", label),
    }
}

fn heading_level(sheet: &StyleSheet, p: Node, style: Option<&str>) -> Option<u8> {
    let direct = xml::first_child(p, W, "pPr")
        .and_then(|x| xml::first_child(x, W, "outlineLvl"))
        .and_then(|x| xml::attr(x, W, "val"));
    if let Some(v) = direct.and_then(|v| v.parse::<u8>().ok()) {
        return (v < 9).then_some(v + 1);
    }
    let id = style?;
    for (sid, s) in sheet.chain(id).into_iter().rev() {
        let lvl = xml::first_child(s, W, "pPr")
            .and_then(|x| xml::first_child(x, W, "outlineLvl"))
            .and_then(|x| xml::attr(x, W, "val"));
        if let Some(v) = lvl.and_then(|v| v.parse::<u8>().ok()) {
            return (v < 9).then_some(v + 1);
        }
        let name = sheet.name_of(&sid).unwrap_or_default().to_ascii_lowercase();
        if let Some(n) = name.strip_prefix("heading ").and_then(|n| n.trim().parse::<u8>().ok()) {
            return Some(n);
        }
    }
    None
}

fn has(p: Node, uri: &str, local: &str) -> bool {
    p.descendants().any(|n| xml::is(n, uri, local) && !n.ancestors().any(|a| xml::is(a, xml::MC, "Fallback")))
}

/// Index every paragraph of a WordprocessingML part in document order.
pub fn paragraphs(doc: &Document, sheet: &StyleSheet, ids: &IdMap) -> Vec<Para> {
    let mut out: Vec<Para> = Vec::new();
    let mut section = 1;
    let mut chain: Vec<(u8, String)> = Vec::new();
    let mut tables: Vec<Node> = Vec::new();
    let all: Vec<Node> = doc.descendants().filter(|n| xml::is(*n, W, "p")).collect();
    for (k, p) in all.iter().enumerate() {
        let p = *p;
        let style_id = xml::first_child(p, W, "pPr")
            .and_then(|x| xml::first_child(x, W, "pStyle"))
            .and_then(|x| xml::attr(x, W, "val"))
            .map(str::to_owned);
        let style_name = style_id.as_deref().and_then(|s| sheet.name_of(s));
        let text = xml::visible_text(p);
        let bookmarks: Vec<String> = p
            .descendants()
            .filter(|n| xml::is(*n, W, "bookmarkStart"))
            .filter_map(|n| xml::attr(n, W, "name").map(str::to_owned))
            .collect();
        let level = heading_level(sheet, p, style_id.as_deref().or(sheet.default_paragraph().as_deref()));
        let mut roles = Vec::new();
        let lname = style_name.clone().unwrap_or_default().to_ascii_lowercase();
        let sid = style_id.clone().unwrap_or_default();
        let in_textbox = p.ancestors().skip(1).any(|a| xml::is(a, W, "txbxContent"));
        let cell = p.ancestors().find(|a| xml::is(*a, W, "tc"));
        let semantic_id = bookmarks.iter().find_map(|b| ids.get(b).cloned());
        if let Some(l) = level {
            roles.push(format!("heading.{l}"));
            let label = text.trim().to_owned();
            chain.retain(|(lv, _)| *lv < l);
            chain.push((l, label));
        }
        let prev = k.checked_sub(1).map(|i| all[i]);
        let next_sib = p.next_sibling_element();
        let prev_sib = p.prev_sibling_element();
        if lname == "caption" || sid == crate::docx::xml::style::CAPTION || lname.contains("caption") {
            let t = text.trim_start();
            let table_like = t.starts_with('表')
                || t.to_ascii_lowercase().starts_with("table")
                || next_sib.is_some_and(|n| xml::is(n, W, "tbl"));
            let figure_like = t.starts_with('图')
                || t.to_ascii_lowercase().starts_with("fig")
                || prev.is_some_and(|q| has(q, W, "drawing"));
            roles.push(
                if table_like {
                    "table.caption"
                } else if figure_like {
                    "figure.caption"
                } else {
                    "caption"
                }
                .into(),
            );
        }
        if has(p, W, "drawing") || has(p, W, "pict") {
            roles.push("figure".into());
        }
        if has(p, xml::M, "oMathPara")
            || (has(p, xml::M, "oMath") && text.trim().is_empty())
            || sid == crate::docx::xml::style::EQUATION
        {
            roles.push("equation".into());
        }
        if lname == "title" {
            roles.push("title".into());
        }
        if lname == "subtitle" {
            roles.push("subtitle".into());
        }
        if lname.starts_with("toc ") && lname[4..].trim().parse::<u8>().is_ok() {
            roles.push("toc.entry".into());
        }
        if lname == "toc heading" || sid == crate::docx::xml::style::TOC_HEADING {
            roles.push("toc.heading".into());
        }
        if bookmarks.iter().any(|b| b.starts_with("_mdp_ref_")) || lname == "bibliography" {
            roles.push("reference".into());
        }
        if lname.contains("abstract") {
            roles.push("abstract".into());
        }
        if in_textbox {
            roles.push("textbox".into());
        }
        if let Some(id) = &semantic_id {
            roles.push(id.clone());
        }
        let table = cell.and_then(|c| {
            let tbl = c.ancestors().find(|a| xml::is(*a, W, "tbl"))?;
            if !tables.contains(&tbl) {
                tables.push(tbl);
            }
            let ti = tables.iter().position(|t| *t == tbl)? + 1;
            let tr = c.parent()?;
            let row = tr.prev_siblings().filter(|s| xml::is(*s, W, "tr")).count();
            let mut col = 1;
            for s in c.prev_siblings().skip(1).filter(|s| xml::is(*s, W, "tc")) {
                col += xml::first_child(s, W, "tcPr")
                    .and_then(|x| xml::first_child(x, W, "gridSpan"))
                    .and_then(|x| xml::attr(x, W, "val"))
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1);
            }
            Some((ti, row, col))
        });
        if table.is_some() {
            roles.push("table.cell".into());
        }
        if roles.is_empty() || roles.iter().all(|r| r == "textbox") {
            roles.push(if text.trim().is_empty() { "empty".into() } else { "body".into() });
        }
        let _ = prev_sib;
        out.push(Para {
            path: xml::path(p),
            style_id,
            style_name,
            roles,
            text,
            bookmarks,
            semantic_id,
            heading_level: level,
            heading_path: chain.iter().map(|(_, t)| t.clone()).collect(),
            section,
            table,
        });
        if xml::first_child(p, W, "pPr").and_then(|x| xml::first_child(x, W, "sectPr")).is_some() {
            section += 1;
        }
    }
    out
}

fn role_matches(roles: &[String], want: &str) -> bool {
    // `cover.*` and `cover` both mean the cover and everything under it.
    let want = want.strip_suffix(".*").unwrap_or(want);
    roles.iter().any(|r| r == want || r.strip_prefix(want).is_some_and(|rest| rest.starts_with('.')))
}

fn path_matches(chain: &[String], want: &str) -> bool {
    let segs: Vec<&str> = want.split(" > ").map(str::trim).filter(|s| !s.is_empty()).collect();
    if segs.is_empty() || segs.len() > chain.len() {
        return false;
    }
    chain[chain.len() - segs.len()..].iter().zip(&segs).all(|(c, s)| c.contains(s))
}

impl Para {
    fn matches(&self, q: &Query, ids: &IdMap) -> bool {
        if let Some(r) = &q.role {
            let bm = bookmark_of_id(r);
            let by_id = self
                .bookmarks
                .iter()
                .any(|b| *b == bm || (r.is_ascii() && b.starts_with(&format!("{bm}_"))))
                || self.semantic_id.as_deref().is_some_and(|id| id == r || id.starts_with(&format!("{r}.")));
            if !role_matches(&self.roles, r) && !by_id {
                return false;
            }
        }
        if let Some(id) = &q.id {
            let bm = bookmark_of_id(id);
            if !self.bookmarks.contains(&bm) && self.semantic_id.as_deref() != Some(id.as_str()) {
                return false;
            }
        }
        if let Some(l) = &q.label
            && !self.bookmarks.contains(&bookmark_of_label(l))
        {
            return false;
        }
        if let Some(b) = &q.bookmark
            && !self.bookmarks.contains(b)
        {
            return false;
        }
        if let Some(s) = &q.style {
            let hit = self.style_id.as_deref() == Some(s.as_str())
                || self.style_name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(s));
            if !hit {
                return false;
            }
        }
        if q.text.as_ref().is_some_and(|t| self.text.trim() != t.trim())
            || q.text_contains.as_ref().is_some_and(|t| !self.text.contains(t.as_str()))
            || q.text_starts.as_ref().is_some_and(|t| !self.text.trim_start().starts_with(t.as_str()))
            || q.text_ends.as_ref().is_some_and(|t| !self.text.trim_end().ends_with(t.as_str()))
        {
            return false;
        }
        if let Some(h) = &q.heading
            && (self.heading_level.is_none() || !path_matches(&self.heading_path, h))
        {
            return false;
        }
        if let Some(u) = &q.under
            && (self.heading_level.is_some() || !path_matches(&self.heading_path, u))
        {
            return false;
        }
        if let Some(t) = q.table {
            match self.table {
                Some((ti, r, c)) if ti == t => {
                    if q.cell.is_some_and(|cell| cell != (r, c)) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
        if q.section.is_some() && q.header.is_none() && q.footer.is_none() && q.section != Some(self.section)
        {
            return false;
        }
        let _ = ids;
        true
    }

    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "kind": "paragraph",
            "path": self.path,
            "roles": self.roles,
            "style": self.style_id,
            "style_name": self.style_name,
            "text": clip(&self.text, 240),
            "section": self.section,
        });
        if let Some(id) = &self.semantic_id {
            v["semantic_id"] = json!(id);
        }
        if !self.bookmarks.is_empty() {
            v["bookmarks"] = json!(self.bookmarks);
        }
        if let Some(l) = self.heading_level {
            v["heading_level"] = json!(l);
        }
        if !self.heading_path.is_empty() {
            v["heading_path"] = json!(self.heading_path);
        }
        if let Some((t, r, c)) = self.table {
            v["table"] = json!({ "index": t, "row": r, "column": c });
        }
        v
    }
}

pub fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(n).collect();
    out.push('…');
    out
}

/// The sectPr elements of the main document in order.
pub fn sections<'a, 'i>(doc: &'a Document<'i>) -> Vec<Node<'a, 'i>> {
    doc.descendants()
        .filter(|n| {
            xml::is(*n, W, "sectPr")
                && n.parent().is_some_and(|p| xml::is(p, W, "pPr") || xml::is(p, W, "body"))
        })
        .collect()
}

/// Header or footer part referenced by section `n` for `kind` (default, even, first).
pub fn header_footer(pkg: &Pkg, main: &str, n: usize, footer: bool, kind: &str) -> Res<(String, String)> {
    let text = pkg.text(main)?;
    let doc = xml::parse(text).map_err(|e| Fault::new("xml.malformed", e).part(main))?;
    let secs = sections(&doc);
    let sec = secs.get(n - 1).ok_or_else(|| {
        Fault::new("selector.no_match", format!("the document has {} sections", secs.len()))
    })?;
    let elem = if footer { "footerReference" } else { "headerReference" };
    let reference = sec
        .children()
        .find(|c| xml::is(*c, W, elem) && xml::attr(*c, W, "type").unwrap_or("default") == kind)
        .ok_or_else(|| {
            Fault::new(
                "selector.no_match",
                format!("section {n} has no {kind} {}", if footer { "footer" } else { "header" }),
            )
        })?;
    let rid = xml::attr(reference, xml::R, "id")
        .ok_or_else(|| Fault::new("selector.no_match", "reference has no r:id"))?;
    let rel = pkg
        .rels(main)
        .into_iter()
        .find(|r| r.id == rid)
        .and_then(|r| r.target)
        .ok_or_else(|| Fault::new("rel.dangling", format!("{rid} does not resolve")).part(main))?;
    Ok((rel, xml::path(reference)))
}

/// Resolve a query to targets.
pub fn resolve(pkg: &Pkg, q: &Query, ids: &IdMap) -> Res<Vec<Target>> {
    let main = pkg.main_part().ok_or_else(|| Fault::new("package.no_document", "no main document part"))?;
    let ns = super::select::namespaces(&q.namespaces);
    let part = if let Some(p) = &q.part {
        p.clone()
    } else if q.style_def.is_some() {
        "word/styles.xml".to_owned()
    } else if let (Some(n), Some(kind)) = (q.section, q.header.as_ref().or(q.footer.as_ref())) {
        header_footer(pkg, &main, n, q.footer.is_some(), kind)?.0
    } else {
        main.clone()
    };
    if !pkg.has(&part) {
        return Err(Fault::new("selector.no_match", format!("no part {part}")).part(&part));
    }
    let text = pkg.text(&part)?;
    let doc = xml::parse(text).map_err(|e| Fault::new("xml.malformed", e).part(&part))?;
    let styles_text = pkg.text("word/styles.xml").ok();
    let styles_doc = styles_text.and_then(|t| xml::parse(t).ok());
    let sheet = StyleSheet { doc: styles_doc.as_ref() };

    let mut out: Vec<Target> = Vec::new();
    let structural = q.xpath.is_some();
    if let Some(x) = &q.xpath {
        let sel = Selector::parse(x, &ns).map_err(|e| Fault::new("selector.syntax", e))?;
        for h in sel.eval(doc.root()) {
            let leaf = match h {
                Hit::Attribute(_, local, nsu) => Some(format!("@{}", xml::display_name(nsu, local))),
                Hit::Text(_) => Some("text()".into()),
                Hit::Element(_) => None,
            };
            let node = match h {
                Hit::Text(n) => n.parent().unwrap_or(n),
                _ => h.node(),
            };
            out.push(Target { part: part.clone(), path: xml::path(node), leaf });
        }
    }
    if let Some(id) = &q.style_def {
        let node =
            sheet.style(id).ok_or_else(|| Fault::new("selector.no_match", format!("no style {id}")))?;
        out = vec![Target { part: "word/styles.xml".into(), path: xml::path(node), leaf: None }];
        return Ok(pick(out, q.index));
    }
    let header_or_footer = q.header.is_some() || q.footer.is_some();
    if structural {
        if q.is_semantic() || q.table.is_some() {
            // Both given: keep structural hits that are (inside) a matching paragraph.
            let paras = paragraphs(&doc, &sheet, ids);
            let sem: Vec<&Para> = paras.iter().filter(|p| p.matches(q, ids)).collect();
            out.retain(|t| {
                sem.iter().any(|p| t.path == p.path || t.path.starts_with(&format!("{}/", p.path)))
            });
        }
    } else if q.is_semantic()
        || q.cell.is_some()
        || !(header_or_footer || q.table.is_some() || q.section.is_some())
    {
        let paras = paragraphs(&doc, &sheet, ids);
        let sem: Vec<&Para> = paras.iter().filter(|p| p.matches(q, ids)).collect();
        if q.cell.is_some() && !q.is_semantic() {
            // A table cell selects the cell element.
            for p in sem {
                if let Some(cut) = p.path.rfind("/w:p[") {
                    let t = Target { part: part.clone(), path: p.path[..cut].to_owned(), leaf: None };
                    if !out.contains(&t) {
                        out.push(t);
                    }
                }
            }
        } else {
            out =
                sem.iter().map(|p| Target { part: part.clone(), path: p.path.clone(), leaf: None }).collect();
        }
    } else if header_or_footer {
        out = vec![Target { part: part.clone(), path: xml::path(doc.root_element()), leaf: None }];
    } else if let Some(n) = q.table {
        let tbls: Vec<Node> = doc.descendants().filter(|n| xml::is(*n, W, "tbl")).collect();
        out = tbls
            .get(n - 1)
            .map(|t| Target { part: part.clone(), path: xml::path(*t), leaf: None })
            .into_iter()
            .collect();
    } else if let Some(n) = q.section {
        let secs = sections(&doc);
        out = secs
            .get(n - 1)
            .map(|s| Target { part: part.clone(), path: xml::path(*s), leaf: None })
            .into_iter()
            .collect();
    }
    Ok(pick(out, q.index))
}

fn pick(mut v: Vec<Target>, index: Option<usize>) -> Vec<Target> {
    match index {
        Some(i) => {
            if i <= v.len() {
                vec![v.swap_remove(i - 1)]
            } else {
                Vec::new()
            }
        }
        None => v,
    }
}

/// Find the element a target path names in a freshly parsed part.
pub fn find<'a, 'i>(doc: &'a Document<'i>, path: &str) -> Option<Node<'a, 'i>> {
    let sel = Selector::parse(path, &super::select::namespaces(&[])).ok()?;
    match sel.eval(doc.root()).first()? {
        Hit::Element(n) => Some(*n),
        _ => None,
    }
}

/// Read semantic ids from a build sidecar next to a DOCX, if it describes it.
pub fn sidecar_ids(docx: &std::path::Path) -> IdMap {
    let mut out = IdMap::new();
    let Some(dir) = docx.parent() else { return out };
    let Ok(raw) = std::fs::read(dir.join(".mdpack").join("build.json")) else { return out };
    let Ok(v) = serde_json::from_slice::<Value>(&raw) else { return out };
    for c in v["components"].as_array().into_iter().flatten() {
        for id in c["ids"].as_array().into_iter().flatten() {
            if let (Some(b), Some(i)) = (id["bookmark"].as_str(), id["id"].as_str()) {
                out.insert(b.to_owned(), i.to_owned());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selector_strings() {
        let q = Query::parse_str("role=figure.caption; text~=概览").unwrap();
        assert_eq!(q.role.as_deref(), Some("figure.caption"));
        assert_eq!(q.text_contains.as_deref(), Some("概览"));
        let q = Query::parse_str("xpath=//w:p[contains(., 'a;b')];index=2").unwrap();
        assert_eq!(q.xpath.as_deref(), Some("//w:p[contains(., 'a;b')]"));
        assert_eq!(q.index, Some(2));
        assert!(Query::parse_str("colour=red").is_err());
        let q = Query::parse_str("table=1;cell=2,3").unwrap();
        assert_eq!(q.cell, Some((2, 3)));
    }

    #[test]
    fn heading_paths() {
        let chain = vec!["1 背景".to_owned(), "1.1 动机".to_owned()];
        assert!(path_matches(&chain, "背景 > 动机"));
        assert!(path_matches(&chain, "动机"));
        assert!(!path_matches(&chain, "动机 > 背景"));
    }
}
