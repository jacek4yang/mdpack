//! Patch plans (`mdpack.patch/1`): versioned, transactional edits of a DOCX.
//!
//! A plan pins the package it was written for (`base_sha256`), names the parts
//! it may change (`allowed_parts`), and gives each edit a selector, an expected
//! match count, optional preconditions and post-conditions. Edits run in order
//! on an in-memory copy; any failure rejects the whole plan and nothing is
//! written.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::pkg::{Fault, Pkg, Res};
use super::props::{self, StyleSheet};
use super::select::{self, Hit, Selector};
use super::semantic::{self, IdMap, Query, Target};
use super::xml::{self, Splice, W};

pub const SCHEMA: &str = "mdpack.patch/1";

#[derive(Debug, Clone)]
pub struct Plan {
    pub base_sha256: Option<String>,
    pub allowed_parts: Vec<String>,
    pub namespaces: Vec<(String, String)>,
    pub edits: Vec<Edit>,
}

#[derive(Debug, Clone)]
pub struct Edit {
    pub id: String,
    pub select: Option<Query>,
    pub expect_count: Count,
    pub expect: Vec<(String, Value)>,
    pub op: Op,
    pub verify: Vec<Verify>,
    pub copy_on_write: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    Exactly(usize),
    AtLeast(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    Before,
    After,
    FirstChild,
    LastChild,
}

#[derive(Debug, Clone)]
pub enum Op {
    Set { prop: &'static props::Prop, value: Value },
    Unset { prop: &'static props::Prop },
    ReplaceText { find: String, replace: String },
    SetText { text: String },
    SetAttr { name: Option<(String, String)>, value: String },
    RemoveAttr { name: Option<(String, String)> },
    Insert { xml: String, position: Position },
    Replace { xml: String },
    Remove,
    Move { to: Query, position: Position },
    Clone { to: Query, position: Position, keep_bookmarks: bool },
    AddPart { part: String, content_type: String, data: Vec<u8> },
    ReplacePart { part: String, data: Vec<u8> },
    RemovePart { part: String },
    AddRel { source: String, kind: String, target: String, external: bool, id: Option<String> },
    RemoveRel { source: String, id: String },
}

impl Op {
    pub fn name(&self) -> &'static str {
        match self {
            Op::Set { .. } => "set",
            Op::Unset { .. } => "unset",
            Op::ReplaceText { .. } => "replace_text",
            Op::SetText { .. } => "set_text",
            Op::SetAttr { .. } => "set_attr",
            Op::RemoveAttr { .. } => "remove_attr",
            Op::Insert { .. } => "insert",
            Op::Replace { .. } => "replace",
            Op::Remove => "remove",
            Op::Move { .. } => "move",
            Op::Clone { .. } => "clone",
            Op::AddPart { .. } => "add_part",
            Op::ReplacePart { .. } => "replace_part",
            Op::RemovePart { .. } => "remove_part",
            Op::AddRel { .. } => "add_rel",
            Op::RemoveRel { .. } => "remove_rel",
        }
    }

    fn needs_target(&self) -> bool {
        !matches!(
            self,
            Op::AddPart { .. }
                | Op::ReplacePart { .. }
                | Op::RemovePart { .. }
                | Op::AddRel { .. }
                | Op::RemoveRel { .. }
        )
    }

    /// Edits after which the selected node keeps its path.
    fn in_place(&self) -> bool {
        matches!(
            self,
            Op::Set { .. }
                | Op::Unset { .. }
                | Op::ReplaceText { .. }
                | Op::SetText { .. }
                | Op::SetAttr { .. }
                | Op::RemoveAttr { .. }
        )
    }
}

#[derive(Debug, Clone)]
pub struct Verify {
    pub select: Option<Query>,
    pub xpath: Option<String>,
    pub property: Option<&'static props::Prop>,
    pub equals: Option<Value>,
    pub absent: bool,
    pub count: Option<usize>,
}

fn invalid(m: impl Into<String>) -> Fault {
    Fault::new("plan.invalid", m)
}

fn qname(s: &str, ns: &[(String, String)]) -> Res<(String, String)> {
    if let Some(rest) = s.strip_prefix("Q{") {
        let (u, l) = rest.split_once('}').ok_or_else(|| invalid(format!("bad name {s}")))?;
        return Ok((u.to_owned(), l.to_owned()));
    }
    match s.split_once(':') {
        Some(("xml", l)) => Ok((xml::XML.to_owned(), l.to_owned())),
        Some((p, l)) => {
            let u = ns
                .iter()
                .find(|(q, _)| q == p)
                .map(|(_, u)| u.clone())
                .ok_or_else(|| invalid(format!("unbound prefix {p} in {s}")))?;
            Ok((u, l.to_owned()))
        }
        None => Ok((String::new(), s.to_owned())),
    }
}

fn position(v: &Value) -> Res<Position> {
    Ok(match v.as_str().unwrap_or("after") {
        "before" => Position::Before,
        "after" => Position::After,
        "first_child" | "prepend" => Position::FirstChild,
        "last_child" | "append" => Position::LastChild,
        other => {
            return Err(invalid(format!("position {other:?}: use before, after, first_child or last_child")));
        }
    })
}

fn data_of(e: &serde_json::Map<String, Value>) -> Res<Vec<u8>> {
    if let Some(t) = e.get("text").and_then(Value::as_str) {
        return Ok(t.as_bytes().to_vec());
    }
    if let Some(b) = e.get("base64").and_then(Value::as_str) {
        use base64::Engine as _;
        return base64::engine::general_purpose::STANDARD
            .decode(b.trim())
            .map_err(|e| invalid(format!("base64: {e}")));
    }
    Err(invalid("give the part's content as text or base64"))
}

fn short_rel(kind: &str) -> String {
    if kind.contains("://") {
        kind.to_owned()
    } else {
        format!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}")
    }
}

impl Plan {
    pub fn parse(v: &Value) -> Res<Self> {
        let o = v.as_object().ok_or_else(|| invalid("a plan is a JSON object"))?;
        let version_ok = o.get("schema").and_then(Value::as_str) == Some(SCHEMA)
            || o.get("schema_version").and_then(Value::as_u64) == Some(1);
        if !version_ok {
            return Err(invalid(format!(
                "unknown plan version; set \"schema\": \"{SCHEMA}\" (or \"schema_version\": 1)"
            )));
        }
        for k in o.keys() {
            if !matches!(
                k.as_str(),
                "schema"
                    | "schema_version"
                    | "base_sha256"
                    | "allowed_parts"
                    | "namespaces"
                    | "edits"
                    | "description"
                    | "target"
            ) {
                return Err(invalid(format!("unknown plan field {k:?}")));
            }
        }
        let namespaces: Vec<(String, String)> = match o.get("namespaces") {
            Some(Value::Object(m)) => m
                .iter()
                .map(|(p, u)| {
                    Ok((
                        p.clone(),
                        u.as_str().ok_or_else(|| invalid("namespace URIs are strings"))?.to_owned(),
                    ))
                })
                .collect::<Res<_>>()?,
            None => Vec::new(),
            _ => return Err(invalid("namespaces is an object of prefix to URI")),
        };
        let ns = select::namespaces(&namespaces);
        let allowed_parts = o
            .get("allowed_parts")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("allowed_parts lists the parts this plan may change"))?
            .iter()
            .map(|p| p.as_str().map(str::to_owned).ok_or_else(|| invalid("allowed_parts holds strings")))
            .collect::<Res<Vec<_>>>()?;
        let edits = o.get("edits").and_then(Value::as_array).ok_or_else(|| invalid("edits is a list"))?;
        if edits.is_empty() {
            return Err(invalid("a plan needs at least one edit"));
        }
        let mut out = Vec::new();
        for (i, e) in edits.iter().enumerate() {
            let e = e.as_object().ok_or_else(|| invalid(format!("edit {} is not an object", i + 1)))?;
            out.push(parse_edit(i, e, &namespaces, &ns)?);
        }
        Ok(Self {
            base_sha256: o.get("base_sha256").and_then(Value::as_str).map(str::to_owned),
            allowed_parts,
            namespaces,
            edits: out,
        })
    }
}

fn parse_query(v: &Value, ns: &[(String, String)]) -> Res<Query> {
    let mut q = Query::from_json(v)?;
    if q.namespaces.is_empty() {
        q.namespaces = ns.to_vec();
    }
    Ok(q)
}

fn parse_edit(
    i: usize,
    e: &serde_json::Map<String, Value>,
    ns_decl: &[(String, String)],
    ns: &[(String, String)],
) -> Res<Edit> {
    const FIELDS: &[&str] = &[
        "id",
        "select",
        "expect_count",
        "expect",
        "op",
        "property",
        "value",
        "find",
        "replace",
        "text",
        "name",
        "xml",
        "position",
        "to",
        "keep_bookmarks",
        "part",
        "content_type",
        "base64",
        "source",
        "type",
        "target",
        "external",
        "rel_id",
        "verify",
        "copy_on_write",
        "note",
    ];
    for k in e.keys() {
        if !FIELDS.contains(&k.as_str()) {
            return Err(invalid(format!("edit {}: unknown field {k:?}", i + 1)));
        }
    }
    let id = e.get("id").and_then(Value::as_str).map_or_else(|| format!("edit-{}", i + 1), str::to_owned);
    let s = |k: &str| -> Res<String> {
        e.get(k)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| invalid(format!("{id}: {k} is required")))
    };
    let op_name = s("op")?;
    let prop = || -> Res<&'static props::Prop> {
        let n = s("property")?;
        props::lookup(&n).ok_or_else(|| {
            invalid(format!("{id}: unknown property {n:?}; run `mdpack schema patch` for the list"))
        })
    };
    let op = match op_name.as_str() {
        "set" => Op::Set {
            prop: prop()?,
            value: e.get("value").cloned().ok_or_else(|| invalid(format!("{id}: value is required")))?,
        },
        "unset" => Op::Unset { prop: prop()? },
        "replace_text" => Op::ReplaceText { find: s("find")?, replace: s("replace")? },
        "set_text" => Op::SetText { text: s("text")? },
        "set_attr" => Op::SetAttr {
            name: e.get("name").and_then(Value::as_str).map(|n| qname(n, ns)).transpose()?,
            value: match e.get("value") {
                Some(Value::String(v)) => v.clone(),
                Some(Value::Number(n)) => n.to_string(),
                Some(Value::Bool(b)) => b.to_string(),
                _ => return Err(invalid(format!("{id}: value is required"))),
            },
        },
        "remove_attr" => {
            Op::RemoveAttr { name: e.get("name").and_then(Value::as_str).map(|n| qname(n, ns)).transpose()? }
        }
        "insert" => {
            Op::Insert { xml: s("xml")?, position: position(e.get("position").unwrap_or(&json!("after")))? }
        }
        "replace" => Op::Replace { xml: s("xml")? },
        "remove" => Op::Remove,
        "move" => Op::Move {
            to: parse_query(e.get("to").ok_or_else(|| invalid(format!("{id}: to is required")))?, ns_decl)?,
            position: position(e.get("position").unwrap_or(&json!("after")))?,
        },
        "clone" => Op::Clone {
            to: parse_query(e.get("to").ok_or_else(|| invalid(format!("{id}: to is required")))?, ns_decl)?,
            position: position(e.get("position").unwrap_or(&json!("after")))?,
            keep_bookmarks: e.get("keep_bookmarks").and_then(Value::as_bool).unwrap_or(false),
        },
        "add_part" => Op::AddPart { part: s("part")?, content_type: s("content_type")?, data: data_of(e)? },
        "replace_part" => Op::ReplacePart { part: s("part")?, data: data_of(e)? },
        "remove_part" => Op::RemovePart { part: s("part")? },
        "add_rel" => Op::AddRel {
            source: s("source")?,
            kind: short_rel(&s("type")?),
            target: s("target")?,
            external: e.get("external").and_then(Value::as_bool).unwrap_or(false),
            id: e.get("rel_id").and_then(Value::as_str).map(str::to_owned),
        },
        "remove_rel" => Op::RemoveRel { source: s("source")?, id: s("rel_id")? },
        other => {
            return Err(invalid(format!(
                "{id}: unknown op {other:?}; ops: set, unset, replace_text, set_text, set_attr, remove_attr, insert, replace, remove, move, clone, add_part, replace_part, remove_part, add_rel, remove_rel"
            )));
        }
    };
    let select = e.get("select").map(|v| parse_query(v, ns_decl)).transpose()?;
    if op.needs_target() && select.is_none() {
        return Err(invalid(format!("{id}: {} needs select", op.name())));
    }
    let expect_count = match e.get("expect_count") {
        None => Count::Exactly(1),
        Some(Value::Number(n)) => {
            Count::Exactly(n.as_u64().ok_or_else(|| invalid("expect_count is a whole number"))? as usize)
        }
        Some(Value::Object(m)) if m.contains_key("min") => {
            Count::AtLeast(m["min"].as_u64().unwrap_or(1) as usize)
        }
        Some(_) => return Err(invalid(format!("{id}: expect_count is a number or {{\"min\": n}}"))),
    };
    let expect: Vec<(String, Value)> = match e.get("expect") {
        Some(Value::Object(m)) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        None => Vec::new(),
        Some(_) => return Err(invalid(format!("{id}: expect is an object"))),
    };
    for (k, _) in &expect {
        let ok = k == "text"
            || k == "text_contains"
            || k == "xml_sha256"
            || k.starts_with("attr:")
            || ((k.starts_with("effective.") || k.starts_with("direct.")) && props::lookup(k).is_some());
        if !ok {
            return Err(invalid(format!(
                "{id}: unknown expectation {k:?} (effective.PROP, direct.PROP, text, text_contains, attr:NAME, xml_sha256)"
            )));
        }
    }
    let mut verify = Vec::new();
    for v in e.get("verify").and_then(Value::as_array).into_iter().flatten() {
        let o = v.as_object().ok_or_else(|| invalid(format!("{id}: verify entries are objects")))?;
        let property = o
            .get("property")
            .and_then(Value::as_str)
            .map(|p| props::lookup(p).ok_or_else(|| invalid(format!("{id}: unknown property {p}"))))
            .transpose()?;
        let vf = Verify {
            select: o.get("select").map(|s| parse_query(s, ns_decl)).transpose()?,
            xpath: o.get("xpath").and_then(Value::as_str).map(str::to_owned),
            property,
            equals: o.get("equals").cloned(),
            absent: o.get("absent").and_then(Value::as_bool).unwrap_or(false),
            count: o.get("count").and_then(Value::as_u64).map(|n| n as usize),
        };
        if vf.select.is_none() && vf.xpath.as_deref().is_some_and(|x| !x.starts_with('/')) && !op.in_place() {
            return Err(invalid(format!(
                "{id}: relative verify paths need an edit that keeps its node; give verify a select"
            )));
        }
        if let Some(x) = &vf.xpath {
            Selector::parse(x, ns).map_err(|m| invalid(format!("{id}: verify xpath: {m}")))?;
        }
        verify.push(vf);
    }
    Ok(Edit {
        id,
        select,
        expect_count,
        expect,
        op,
        verify,
        copy_on_write: e.get("copy_on_write").and_then(Value::as_bool).unwrap_or(true),
    })
}

/// What happened to one edit.
#[derive(Debug, Clone)]
pub struct Report {
    pub id: String,
    pub op: &'static str,
    pub status: &'static str,
    pub targets: Vec<Value>,
    pub note: Vec<String>,
}

impl Report {
    pub fn to_json(&self) -> Value {
        let mut v = json!({ "id": self.id, "op": self.op, "status": self.status, "matches": self.targets.len(), "targets": self.targets });
        if !self.note.is_empty() {
            v["notes"] = json!(self.note);
        }
        v
    }
}

/// Run every edit on `pkg`. On failure the package is in an unknown state and
/// must be dropped; the reports so far say how far the plan got.
pub fn execute(pkg: &mut Pkg, plan: &Plan, ids: &IdMap) -> Result<Vec<Report>, (Fault, Vec<Report>)> {
    let mut reports = Vec::new();
    let mut set_values: BTreeMap<(String, String, String), Value> = BTreeMap::new();
    for edit in &plan.edits {
        match run_edit(pkg, plan, edit, ids, &mut set_values) {
            Ok(r) => reports.push(r),
            Err(f) => {
                let f = Fault { message: format!("{}: {}", edit.id, f.message), ..f };
                return Err((f, reports));
            }
        }
    }
    Ok(reports)
}

fn node_digest(text: &str, n: roxmltree::Node) -> String {
    super::digest(&text.as_bytes()[n.range()])
}

fn run_edit(
    pkg: &mut Pkg,
    plan: &Plan,
    edit: &Edit,
    ids: &IdMap,
    set_values: &mut BTreeMap<(String, String, String), Value>,
) -> Res<Report> {
    let mut report = Report {
        id: edit.id.clone(),
        op: edit.op.name(),
        status: "applied",
        targets: Vec::new(),
        note: Vec::new(),
    };
    if !edit.op.needs_target() {
        let changed = part_op(pkg, plan, &edit.op, &mut report)?;
        if !changed {
            report.status = "already_applied";
        }
        return Ok(report);
    }
    let q = edit.select.as_ref().ok_or_else(|| invalid("select is required"))?;
    let mut targets = semantic::resolve(pkg, q, ids)?;
    let n = targets.len();
    let ok = match edit.expect_count {
        Count::Exactly(k) => n == k,
        Count::AtLeast(k) => n >= k,
    };
    if !ok {
        let code = if n == 0 { "selector.no_match" } else { "selector.ambiguous" };
        let mut f = Fault::new(
            code,
            format!(
                "selector matched {n} node(s), expected {}",
                match edit.expect_count {
                    Count::Exactly(k) => format!("exactly {k}"),
                    Count::AtLeast(k) => format!("at least {k}"),
                }
            ),
        );
        f.part = targets.first().map(|t| t.part.clone());
        return Err(f);
    }
    // Copy-on-write for a header or footer shared by several sections.
    if let (Some(sec), true) = (q.section, q.header.is_some() || q.footer.is_some())
        && edit.copy_on_write
        && (edit.op.in_place() || matches!(edit.op, Op::Insert { .. } | Op::Replace { .. } | Op::Remove))
        && let Some((from, to)) = copy_on_write(
            pkg,
            sec,
            q.footer.is_some(),
            q.header.as_ref().or(q.footer.as_ref()).map_or("default", String::as_str),
        )?
    {
        for t in &mut targets {
            if t.part == from {
                t.part = to.clone();
            }
        }
        report
            .note
            .push(format!("{from} is shared by other sections; edited a copy, {to}, for section {sec} only"));
    }
    // Group by part; edits in one part are computed against one parse.
    let mut parts: Vec<String> = targets.iter().map(|t| t.part.clone()).collect();
    parts.dedup();
    let mut any_change = false;
    let mut all_noop = true;
    let mut failed_expect: Option<Fault> = None;
    for part in parts {
        let text = pkg.text(&part)?.to_owned();
        let doc = xml::parse(&text).map_err(|e| Fault::new("xml.malformed", e).part(&part))?;
        let styles_text = pkg.text("word/styles.xml").ok().map(str::to_owned);
        let styles_doc = styles_text.as_deref().and_then(|t| xml::parse(t).ok());
        let sheet = StyleSheet { doc: styles_doc.as_ref() };
        let mut splices: Vec<Splice> = Vec::new();
        for t in targets.iter().filter(|t| t.part == part) {
            let node = semantic::find(&doc, &t.path).ok_or_else(|| {
                Fault::new("selector.no_match", format!("{} not found", t.path)).part(&part)
            })?;
            let mut info =
                json!({ "part": part, "path": t.path, "xml_sha256_before": node_digest(&text, node) });
            if node.has_tag_name((W, "p")) {
                info["text_before"] = json!(semantic::clip(&xml::visible_text(node), 160));
            }
            if let Err(f) = check_expect(&text, node, &sheet, &edit.expect, t, &mut info) {
                failed_expect.get_or_insert(f);
            }
            let mut s = edit_splices(pkg, ids, &text, &doc, node, t, edit, &plan.namespaces, &mut info)?;
            // Conflicting values for one property on one node.
            if let Op::Set { prop, value } = &edit.op {
                let key = (part.clone(), t.path.clone(), prop.name.to_owned());
                if let Some(prev) = set_values.get(&key)
                    && prev != value
                {
                    return Err(Fault::new(
                        "plan.conflict",
                        format!("{} is set to {prev} and to {value} on {}", prop.name, t.path),
                    )
                    .part(&part));
                }
                set_values.insert(key, value.clone());
            }
            let would =
                xml::apply(&text, s.clone()).map_err(|m| Fault::new("plan.overlap", m).part(&part))?;
            if would != text {
                all_noop = false;
            } else {
                s.clear();
            }
            splices.extend(s);
            report.targets.push(info);
        }
        if splices.is_empty() {
            continue;
        }
        let new = xml::apply(&text, splices)
            .map_err(|m| Fault::new("plan.overlap", format!("edits overlap: {m}")).part(&part))?;
        xml::parse(&new).map_err(|e| {
            Fault::new("plan.malformed_result", format!("the edit would leave {part} malformed: {e}"))
                .part(&part)
        })?;
        drop(doc);
        pkg.set(&part, new.into_bytes());
        any_change = true;
    }
    if all_noop && !any_change {
        report.status = "already_applied";
        return Ok(report);
    }
    if let Some(f) = failed_expect {
        return Err(f);
    }
    Ok(report)
}

/// The string a selector match stands for: the attribute's value when the
/// selector ended on `@name`, otherwise the element's visible text.
fn leaf_value(node: roxmltree::Node, t: &Target) -> Res<String> {
    if let Some(a) = t.leaf.as_deref().and_then(|l| l.strip_prefix('@')) {
        let (u, l) = qname(a, &select::namespaces(&[]))?;
        let ns = (!u.is_empty()).then_some(u.as_str());
        return Ok(node
            .attributes()
            .find(|x| x.name() == l && x.namespace() == ns)
            .map(|x| x.value().to_owned())
            .unwrap_or_default());
    }
    Ok(select::string_value(node))
}

fn check_expect(
    text: &str,
    node: roxmltree::Node,
    sheet: &StyleSheet,
    expect: &[(String, Value)],
    t: &Target,
    info: &mut Value,
) -> Res<()> {
    for (k, want) in expect {
        let have: Value = if let Some(p) = k.strip_prefix("effective.") {
            let prop = props::lookup(p).ok_or_else(|| invalid(format!("unknown property {p}")))?;
            props::effective(sheet, node, prop).value.unwrap_or(Value::Null)
        } else if let Some(p) = k.strip_prefix("direct.") {
            let prop = props::lookup(p).ok_or_else(|| invalid(format!("unknown property {p}")))?;
            props::direct(node, prop).unwrap_or(Value::Null)
        } else if k == "text" {
            json!(leaf_value(node, t)?)
        } else if k == "text_contains" {
            json!(leaf_value(node, t)?.contains(want.as_str().unwrap_or_default()))
        } else if k == "xml_sha256" {
            json!(node_digest(text, node))
        } else if let Some(a) = k.strip_prefix("attr:") {
            let (u, l) = qname(a, &select::namespaces(&[]))?;
            let ns = (!u.is_empty()).then_some(u.as_str());
            node.attributes()
                .find(|x| x.name() == l && x.namespace() == ns)
                .map_or(Value::Null, |x| json!(x.value()))
        } else {
            Value::Null
        };
        let want_cmp = if k == "text_contains" { json!(true) } else { want.clone() };
        if !values_equal(&have, &want_cmp) {
            info["expectation_failed"] = json!({ "key": k, "expected": want, "observed": have });
            return Err(Fault::new(
                "plan.precondition",
                format!("{k} is {have} at {}, the plan expected {want}", t.path),
            )
            .part(&t.part));
        }
    }
    Ok(())
}

fn values_equal(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-6,
        _ => a == b || a.as_str().zip(b.as_str()).is_some_and(|(x, y)| x == y),
    }
}

/// `w:t` elements that hold cached field results.
fn field_result_texts(p: roxmltree::Node) -> Vec<roxmltree::NodeId> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut in_result = Vec::new();
    for n in p.descendants().filter(|n| n.is_element()) {
        if xml::is(n, W, "fldChar") {
            match xml::attr(n, W, "fldCharType") {
                Some("begin") => {
                    depth += 1;
                    in_result.push(false);
                }
                Some("separate") => {
                    if let Some(x) = in_result.last_mut() {
                        *x = true;
                    }
                }
                Some("end") => {
                    depth -= 1;
                    in_result.pop();
                }
                _ => {}
            }
        } else if xml::is(n, W, "t")
            && (depth > 0 && in_result.iter().any(|x| *x)
                || n.ancestors().any(|a| xml::is(a, W, "fldSimple")))
        {
            out.push(n.id());
        }
    }
    out
}

fn paragraphs_in<'a, 'i>(node: roxmltree::Node<'a, 'i>) -> Vec<roxmltree::Node<'a, 'i>> {
    if node.has_tag_name((W, "p")) {
        return vec![node];
    }
    node.descendants()
        .filter(|n| n.has_tag_name((W, "p")) && !n.ancestors().any(|a| xml::is(a, W, "txbxContent")))
        .collect()
}

fn replace_text_splices(
    text: &str,
    p: roxmltree::Node,
    find: &str,
    replace: &str,
    count: &mut usize,
) -> Res<Vec<Splice>> {
    if find.is_empty() {
        return Err(invalid("find must not be empty"));
    }
    let segs = xml::segments(p);
    let mut offsets = Vec::new();
    let mut full = String::new();
    for s in &segs {
        offsets.push(full.len());
        full.push_str(&s.text);
    }
    let fields = field_result_texts(p);
    // Per segment, local edits (range, replacement).
    let mut local: BTreeMap<usize, Vec<(std::ops::Range<usize>, String)>> = BTreeMap::new();
    let mut from = 0;
    while let Some(rel) = full[from..].find(find) {
        let a = from + rel;
        let b = a + find.len();
        let mut first = true;
        for (i, s) in segs.iter().enumerate() {
            let (sa, sb) = (offsets[i], offsets[i] + s.text.len());
            if sb <= a || sa >= b || s.text.is_empty() {
                continue;
            }
            let Some(el) = s.element else {
                return Err(Fault::new(
                    "text.spans_markup",
                    format!("{find:?} spans a tab or line break; select a smaller piece of text"),
                ));
            };
            if fields.contains(&el.id()) {
                return Err(Fault::new(
                    "text.in_field",
                    format!("{find:?} is inside a field result; edit the field or its target instead"),
                ));
            }
            let r = a.max(sa) - sa..b.min(sb) - sa;
            local.entry(i).or_default().push((r, if first { replace.to_owned() } else { String::new() }));
            first = false;
        }
        *count += 1;
        from = b;
    }
    let mut out = Vec::new();
    for (i, edits) in local {
        let seg = &segs[i];
        let mut s = seg.text.clone();
        for (r, rep) in edits.into_iter().rev() {
            s.replace_range(r, &rep);
        }
        if let Some(el) = seg.element {
            out.extend(xml::set_t(text, el, &s));
        }
    }
    Ok(out)
}

fn set_text_splices(text: &str, p: roxmltree::Node, value: &str) -> Res<Vec<Splice>> {
    let complex = p.descendants().any(|n| {
        xml::is(n, W, "fldChar")
            || xml::is(n, W, "fldSimple")
            || xml::is(n, W, "drawing")
            || xml::is(n, xml::M, "oMath")
            || xml::is(n, W, "tab")
            || xml::is(n, W, "br")
    });
    if complex {
        return Err(Fault::new(
            "text.complex_paragraph",
            "the paragraph holds fields, drawings, math, tabs or breaks; use replace_text on the part you mean",
        ));
    }
    let ts: Vec<_> = xml::segments(p).into_iter().filter_map(|s| s.element).collect();
    let mut out = Vec::new();
    if let Some((first, rest)) = ts.split_first() {
        out.extend(xml::set_t(text, *first, value));
        for t in rest {
            out.extend(xml::set_t(text, *t, ""));
        }
    } else {
        let w = match p.lookup_prefix(W) {
            Some("") => String::new(),
            Some(x) => format!("{x}:"),
            None => "w:".into(),
        };
        let space =
            if value.starts_with(' ') || value.ends_with(' ') { " xml:space=\"preserve\"" } else { "" };
        out.extend(xml::insert_last(
            text,
            p,
            &format!("<{w}r><{w}t{space}>{}</{w}t></{w}r>", xml::escape_text(value)),
        ));
    }
    Ok(out)
}

fn fragment_xml(
    src: &str,
    ns: &[(String, String)],
    scope: roxmltree::Node,
    drop_bookmarks: bool,
) -> Res<String> {
    let wrapped = xml::wrap_fragment(src, &select::namespaces(ns));
    let doc = xml::parse(&wrapped).map_err(|e| Fault::new("plan.bad_xml", format!("xml fragment: {e}")))?;
    let mut out = String::new();
    for c in doc.root_element().children() {
        if c.is_element() {
            if drop_bookmarks && (xml::is(c, W, "bookmarkStart") || xml::is(c, W, "bookmarkEnd")) {
                continue;
            }
            out.push_str(&xml::fragment(c, scope));
        } else if c.is_text() && !c.text().unwrap_or("").trim().is_empty() {
            return Err(Fault::new("plan.bad_xml", "text outside elements in an xml fragment"));
        }
    }
    if out.is_empty() {
        return Err(Fault::new("plan.bad_xml", "the xml fragment has no elements"));
    }
    Ok(out)
}

fn place(text: &str, target: roxmltree::Node, position: Position, xmlstr: &str) -> Vec<Splice> {
    match position {
        Position::Before => vec![Splice::insert(target.range().start, xmlstr.to_owned())],
        Position::After => vec![Splice::insert(target.range().end, xmlstr.to_owned())],
        Position::FirstChild => xml::insert_first(text, target, xmlstr),
        Position::LastChild => {
            // The body's section properties stay last.
            if target.has_tag_name((W, "body"))
                && let Some(sp) =
                    target.children().rfind(|c| c.is_element()).filter(|c| c.has_tag_name((W, "sectPr")))
            {
                return vec![Splice::insert(sp.range().start, xmlstr.to_owned())];
            }
            xml::insert_last(text, target, xmlstr)
        }
    }
}

fn scope_node<'a, 'i>(target: roxmltree::Node<'a, 'i>, position: Position) -> roxmltree::Node<'a, 'i> {
    match position {
        Position::Before | Position::After => target.parent().filter(|p| p.is_element()).unwrap_or(target),
        _ => target,
    }
}

#[allow(clippy::too_many_arguments)]
fn edit_splices(
    pkg: &Pkg,
    ids: &IdMap,
    text: &str,
    doc: &roxmltree::Document,
    node: roxmltree::Node,
    t: &Target,
    edit: &Edit,
    ns: &[(String, String)],
    info: &mut Value,
) -> Res<Vec<Splice>> {
    let leaf_name = || -> Option<(String, String)> {
        let l = t.leaf.as_deref()?.strip_prefix('@')?;
        qname(l, &select::namespaces(ns)).ok()
    };
    Ok(match &edit.op {
        Op::Set { prop, value } => {
            info["before"] = props::direct(node, prop).unwrap_or(Value::Null);
            info["after"] = value.clone();
            props::edit(text, node, prop, Some(value))?
        }
        Op::Unset { prop } => {
            info["before"] = props::direct(node, prop).unwrap_or(Value::Null);
            props::edit(text, node, prop, None)?
        }
        Op::ReplaceText { find, replace } => {
            let mut count = 0;
            let mut out = Vec::new();
            for p in paragraphs_in(node) {
                out.extend(replace_text_splices(text, p, find, replace, &mut count)?);
            }
            info["occurrences"] = json!(count);
            if count == 0 {
                let already =
                    paragraphs_in(node).iter().any(|p| xml::visible_text(*p).contains(replace.as_str()));
                if !already {
                    return Err(Fault::new(
                        "text.not_found",
                        format!("{find:?} does not occur in the selected text"),
                    ));
                }
            }
            out
        }
        Op::SetText { text: value } => {
            let p = if node.has_tag_name((W, "p")) {
                node
            } else if node.has_tag_name((W, "tc")) {
                node.children()
                    .find(|c| c.has_tag_name((W, "p")))
                    .ok_or_else(|| Fault::new("plan.wrong_target", "the cell has no paragraph"))?
            } else {
                // Any other element: replace its content with text.
                return Ok(xml::set_content(text, node, &xml::escape_text(value)));
            };
            set_text_splices(text, p, value)?
        }
        Op::SetAttr { name, value } => {
            let (u, l) = name
                .clone()
                .or_else(leaf_name)
                .ok_or_else(|| invalid("set_attr needs name (or a selector ending in @attr)"))?;
            xml::set_attr(text, node, &u, &l, value)
        }
        Op::RemoveAttr { name } => {
            let (u, l) = name
                .clone()
                .or_else(leaf_name)
                .ok_or_else(|| invalid("remove_attr needs name (or a selector ending in @attr)"))?;
            xml::remove_attr(text, node, &u, &l)
        }
        Op::Insert { xml: frag, position } => {
            let s = fragment_xml(frag, ns, scope_node(node, *position), false)?;
            place(text, node, *position, &s)
        }
        Op::Replace { xml: frag } => {
            if node.parent().is_some_and(|p| p.is_root()) {
                return Err(invalid("replace the whole part with replace_part"));
            }
            let s = fragment_xml(frag, ns, scope_node(node, Position::Before), false)?;
            vec![Splice::new(node.range(), s)]
        }
        Op::Remove => {
            if node.parent().is_some_and(|p| p.is_root()) {
                return Err(invalid("remove a whole part with remove_part"));
            }
            if node.has_tag_name((W, "p")) && node.descendants().any(|d| d.has_tag_name((W, "sectPr"))) {
                return Err(Fault::new(
                    "plan.unsafe_remove",
                    "this paragraph ends a section; removing it would merge two sections",
                ));
            }
            vec![Splice::new(node.range(), "")]
        }
        Op::Move { to, position } | Op::Clone { to, position, .. } => {
            let mut q = to.clone();
            if q.part.is_none() {
                q.part = Some(t.part.clone());
            }
            if q.part.as_deref() != Some(t.part.as_str()) {
                return Err(invalid("move and clone stay inside one part"));
            }
            // The package still holds the text this edit started from.
            let dests: Vec<Target> = semantic::resolve(pkg, &q, ids)?;
            if dests.len() != 1 {
                return Err(Fault::new(
                    if dests.is_empty() { "selector.no_match" } else { "selector.ambiguous" },
                    format!("destination matched {} nodes, expected 1", dests.len()),
                ));
            }
            let dest = semantic::find(doc, &dests[0].path)
                .ok_or_else(|| Fault::new("selector.no_match", "destination not found"))?;
            if dest == node || dest.ancestors().any(|a| a == node) {
                return Err(invalid("the destination is inside the node being moved"));
            }
            info["destination"] = json!(dests[0].path);
            let keep = matches!(edit.op, Op::Clone { keep_bookmarks: true, .. })
                || matches!(edit.op, Op::Move { .. });
            let raw = if keep {
                text[node.range()].to_owned()
            } else {
                let mut s = String::new();
                strip_bookmarks(text, node, &mut s);
                s
            };
            let mut out = place(text, dest, *position, &raw);
            if matches!(edit.op, Op::Move { .. }) {
                out.push(Splice::new(node.range(), ""));
            }
            out
        }
        _ => Vec::new(),
    })
}

fn strip_bookmarks(text: &str, node: roxmltree::Node, out: &mut String) {
    let mut pos = node.range().start;
    for d in node
        .descendants()
        .filter(|d| d.has_tag_name((W, "bookmarkStart")) || d.has_tag_name((W, "bookmarkEnd")))
    {
        let r = d.range();
        if r.start >= pos {
            out.push_str(&text[pos..r.start]);
            pos = r.end;
        }
    }
    out.push_str(&text[pos..node.range().end]);
}

/// Clone a shared header or footer so section `sec` gets its own copy.
fn copy_on_write(pkg: &mut Pkg, sec: usize, footer: bool, kind: &str) -> Res<Option<(String, String)>> {
    let main = pkg.main_part().ok_or_else(|| Fault::new("package.no_document", "no main document"))?;
    let (part, ref_path) = semantic::header_footer(pkg, &main, sec, footer, kind)?;
    let rels = pkg.rels(&main);
    let text = pkg.text(&main)?.to_owned();
    let doc = xml::parse(&text).map_err(|e| Fault::new("xml.malformed", e).part(&main))?;
    let elem = if footer { "footerReference" } else { "headerReference" };
    let users = doc
        .descendants()
        .filter(|n| xml::is(*n, W, elem))
        .filter(|n| {
            xml::attr(*n, xml::R, "id")
                .and_then(|id| rels.iter().find(|r| r.id == id))
                .and_then(|r| r.target.as_deref())
                == Some(part.as_str())
        })
        .count();
    if users < 2 {
        return Ok(None);
    }
    // New part name next to the old one.
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", &part));
    let stem: String =
        file.trim_end_matches(".xml").trim_end_matches(|c: char| c.is_ascii_digit()).to_owned();
    let new_name = (1..10_000)
        .map(|i| if dir.is_empty() { format!("{stem}{i}.xml") } else { format!("{dir}/{stem}{i}.xml") })
        .find(|n| !pkg.has(n))
        .unwrap_or_default();
    let data = pkg.get(&part).map(|e| e.data.clone()).unwrap_or_default();
    pkg.set(&new_name, data);
    let old_rels = super::rels_name(&part);
    if let Some(r) = pkg.get(&old_rels).map(|e| e.data.clone()) {
        pkg.set(&super::rels_name(&new_name), r);
    }
    let ct = pkg
        .content_type(&part)
        .ok_or_else(|| Fault::new("package.no_content_type", format!("{part} has no content type")))?;
    add_override(pkg, &new_name, &ct)?;
    let kind_uri = rels
        .iter()
        .find(|r| r.target.as_deref() == Some(part.as_str()))
        .map(|r| r.kind.clone())
        .unwrap_or_default();
    let rel_target = relative_target(&main, &new_name);
    let rid = add_rel_entry(pkg, &main, &kind_uri, &rel_target, false, None)?;
    // Point this section's reference at the copy.
    let reference = semantic::find(&doc, &ref_path)
        .ok_or_else(|| Fault::new("selector.no_match", "reference vanished"))?;
    let s = xml::set_attr(&text, reference, xml::R, "id", &rid);
    let new_text = xml::apply(&text, s).map_err(|m| Fault::new("plan.overlap", m))?;
    drop(doc);
    pkg.set(&main, new_text.into_bytes());
    Ok(Some((part, new_name)))
}

fn relative_target(source: &str, target: &str) -> String {
    let sdir: Vec<&str> = source.rsplit_once('/').map(|(d, _)| d.split('/').collect()).unwrap_or_default();
    let t: Vec<&str> = target.split('/').collect();
    let common = sdir.iter().zip(&t).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = std::iter::repeat_n("..".to_owned(), sdir.len() - common).collect();
    parts.extend(t[common..].iter().map(|s| (*s).to_owned()));
    parts.join("/")
}

fn add_override(pkg: &mut Pkg, part: &str, ct: &str) -> Res<()> {
    let cts = pkg.content_types();
    if cts.of(part).as_deref() == Some(ct) {
        return Ok(());
    }
    let text = pkg.text("[Content_Types].xml")?.to_owned();
    let doc = xml::parse(&text).map_err(|e| Fault::new("xml.malformed", e).part("[Content_Types].xml"))?;
    let root = doc.root_element();
    let prefix = match root.lookup_prefix(xml::CT) {
        Some("") | None => String::new(),
        Some(p) => format!("{p}:"),
    };
    let lower = format!("/{}", part.to_ascii_lowercase());
    let mut s = Vec::new();
    if let Some(existing) = root.children().find(|n| {
        n.tag_name().name() == "Override"
            && n.attribute("PartName").is_some_and(|p| p.to_ascii_lowercase() == lower)
    }) {
        s.extend(xml::set_attr(&text, existing, "", "ContentType", ct));
    } else {
        s.extend(xml::insert_last(
            &text,
            root,
            &format!(
                "<{prefix}Override PartName=\"/{}\" ContentType=\"{}\"/>",
                xml::escape_attr(part),
                xml::escape_attr(ct)
            ),
        ));
    }
    let new = xml::apply(&text, s).map_err(|m| Fault::new("plan.overlap", m))?;
    drop(doc);
    pkg.set("[Content_Types].xml", new.into_bytes());
    Ok(())
}

fn add_rel_entry(
    pkg: &mut Pkg,
    source: &str,
    kind: &str,
    target: &str,
    external: bool,
    id: Option<&str>,
) -> Res<String> {
    let name = if source.is_empty() { "_rels/.rels".to_owned() } else { super::rels_name(source) };
    let text = match pkg.text(&name) {
        Ok(t) => t.to_owned(),
        Err(_) => format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"{}\"></Relationships>",
            xml::PKG_REL
        ),
    };
    let existing = super::pkg::parse_rels(source, &text)?;
    let rid = match id {
        Some(i) => {
            if existing.iter().any(|r| r.id == i) {
                return Err(Fault::new("rel.duplicate_id", format!("{name} already has {i}")).part(&name));
            }
            i.to_owned()
        }
        None => {
            let max = existing
                .iter()
                .filter_map(|r| r.id.strip_prefix("rId").and_then(|n| n.parse::<u32>().ok()))
                .max()
                .unwrap_or(0);
            format!("rId{}", max + 1)
        }
    };
    let doc = xml::parse(&text).map_err(|e| Fault::new("xml.malformed", e).part(&name))?;
    let root = doc.root_element();
    let prefix = match root.lookup_prefix(xml::PKG_REL) {
        Some("") | None => String::new(),
        Some(p) => format!("{p}:"),
    };
    let mode = if external { " TargetMode=\"External\"" } else { "" };
    let s = xml::insert_last(
        &text,
        root,
        &format!(
            "<{prefix}Relationship Id=\"{rid}\" Type=\"{}\" Target=\"{}\"{mode}/>",
            xml::escape_attr(kind),
            xml::escape_attr(target)
        ),
    );
    let new = xml::apply(&text, s).map_err(|m| Fault::new("plan.overlap", m))?;
    drop(doc);
    pkg.set(&name, new.into_bytes());
    Ok(rid)
}

fn part_op(pkg: &mut Pkg, _plan: &Plan, op: &Op, report: &mut Report) -> Res<bool> {
    match op {
        Op::AddPart { part, content_type, data } => {
            super::safe_path(part).map_err(|e| Fault::new("part.unsafe_name", e.to_string()))?;
            if super::validate::is_active_content_type(content_type)
                || part.to_ascii_lowercase().contains("vbaproject")
            {
                return Err(Fault::new(
                    "patch.active_content",
                    "plans may not add macros, ActiveX or embedded objects",
                )
                .part(part));
            }
            if pkg.get(part).is_some_and(|e| e.data == *data) {
                return Ok(false);
            }
            if pkg.has(part) {
                return Err(
                    Fault::new("part.exists", format!("{part} already exists; use replace_part")).part(part)
                );
            }
            if content_type.ends_with("xml") {
                let t = std::str::from_utf8(data)
                    .map_err(|_| Fault::new("xml.encoding", "XML parts are UTF-8").part(part))?;
                xml::parse(t).map_err(|e| Fault::new("plan.bad_xml", e).part(part))?;
            }
            pkg.set(part, data.clone());
            add_override(pkg, part, content_type)?;
            report.targets.push(json!({ "part": part, "bytes": data.len(), "content_type": content_type }));
            Ok(true)
        }
        Op::ReplacePart { part, data } => {
            let e = pkg
                .get(part)
                .ok_or_else(|| Fault::new("part.missing", format!("no part {part}")).part(part))?;
            if e.data == *data {
                return Ok(false);
            }
            if pkg.is_xml(part) {
                let t = std::str::from_utf8(data)
                    .map_err(|_| Fault::new("xml.encoding", "XML parts are UTF-8").part(part))?;
                xml::parse(t).map_err(|e| Fault::new("plan.bad_xml", e).part(part))?;
            }
            report.targets.push(json!({ "part": part, "sha256_before": super::digest(&e.data), "sha256_after": super::digest(data) }));
            pkg.set(part, data.clone());
            Ok(true)
        }
        Op::RemovePart { part } => {
            if !pkg.has(part) {
                return Ok(false);
            }
            let users: Vec<String> = pkg
                .rel_sources()
                .into_iter()
                .flat_map(|s| {
                    pkg.rels(&s)
                        .into_iter()
                        .filter(|r| r.target.as_deref() == Some(part.as_str()))
                        .map(move |r| format!("{}#{}", if s.is_empty() { "package" } else { &s }, r.id))
                })
                .collect();
            if !users.is_empty() {
                return Err(Fault::new(
                    "part.referenced",
                    format!(
                        "{part} is still referenced by {}; remove those relationships first",
                        users.join(", ")
                    ),
                )
                .part(part));
            }
            pkg.remove(part);
            pkg.remove(&super::rels_name(part));
            report.targets.push(json!({ "part": part, "removed": true }));
            Ok(true)
        }
        Op::AddRel { source, kind, target, external, id } => {
            if super::validate::ACTIVE_RELS.iter().any(|k| kind.ends_with(k)) {
                return Err(Fault::new(
                    "patch.disallowed_rel",
                    format!("relationships of type {kind} are not allowed in plans"),
                ));
            }
            if *external && !kind.ends_with("/hyperlink") {
                return Err(Fault::new(
                    "patch.disallowed_rel",
                    "only hyperlinks may point outside the package",
                ));
            }
            if !source.is_empty() && !pkg.has(source) {
                return Err(Fault::new("part.missing", format!("no source part {source}")).part(source));
            }
            if !*external {
                let resolved = super::resolve_part(source, target).map_err(|_| {
                    Fault::new("patch.disallowed_rel", format!("{target} leaves the package"))
                })?;
                if !pkg.has(&resolved) {
                    return Err(Fault::new(
                        "rel.dangling",
                        format!("{target} resolves to {resolved}, which does not exist"),
                    ));
                }
                if let Some(i) = id
                    && pkg.rels(source).iter().any(|r| {
                        r.id == *i && r.target.as_deref() == Some(resolved.as_str()) && r.kind == *kind
                    })
                {
                    return Ok(false);
                }
            }
            let rid = add_rel_entry(pkg, source, kind, target, *external, id.as_deref())?;
            report.targets.push(json!({ "source": source, "rel_id": rid, "type": kind, "target": target }));
            Ok(true)
        }
        Op::RemoveRel { source, id } => {
            let name = super::rels_name(source);
            let text = pkg.text(&name)?.to_owned();
            let doc = xml::parse(&text).map_err(|e| Fault::new("xml.malformed", e).part(&name))?;
            let Some(n) = doc
                .root_element()
                .children()
                .find(|n| n.is_element() && n.attribute("Id") == Some(id.as_str()))
            else {
                return Ok(false);
            };
            if let Ok(src_text) = pkg.text(source)
                && let Ok(sdoc) = xml::parse(src_text)
                && sdoc
                    .descendants()
                    .any(|d| d.attributes().any(|a| a.namespace() == Some(xml::R) && a.value() == id))
            {
                return Err(Fault::new("rel.in_use", format!("{source} still refers to {id}")).part(source));
            }
            let new = xml::apply(&text, vec![Splice::new(n.range(), "")])
                .map_err(|m| Fault::new("plan.overlap", m))?;
            drop(doc);
            pkg.set(&name, new.into_bytes());
            report.targets.push(json!({ "source": source, "rel_id": id, "removed": true }));
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// `word/header*.xml` style globs.
pub fn glob(pattern: &str, name: &str) -> bool {
    fn go(p: &[u8], n: &[u8]) -> bool {
        match (p.first(), n.first()) {
            (None, None) => true,
            (Some(b'*'), _) => go(&p[1..], n) || (!n.is_empty() && go(p, &n[1..])),
            (Some(a), Some(b)) if a == b => go(&p[1..], &n[1..]),
            _ => false,
        }
    }
    go(pattern.as_bytes(), name.as_bytes())
}

/// Check post-conditions against the rewritten package.
pub fn verify(pkg: &Pkg, plan: &Plan, reports: &[Report], ids: &IdMap) -> Vec<(String, String)> {
    let mut failures = Vec::new();
    let ns = select::namespaces(&plan.namespaces);
    for (edit, rep) in plan.edits.iter().zip(reports) {
        for v in &edit.verify {
            // Context nodes: the edited targets, or a fresh selection.
            let contexts: Vec<Target> = match &v.select {
                Some(q) => match semantic::resolve(pkg, q, ids) {
                    Ok(t) => t,
                    Err(f) => {
                        failures.push((edit.id.clone(), f.message));
                        continue;
                    }
                },
                None => rep
                    .targets
                    .iter()
                    .filter_map(|t| {
                        Some(Target {
                            part: t["part"].as_str()?.to_owned(),
                            path: t["path"].as_str()?.to_owned(),
                            leaf: None,
                        })
                    })
                    .map(|mut t| {
                        // A copy-on-write edit lives in the copy.
                        if let Some(note) = rep.note.iter().find(|n| n.contains("edited a copy"))
                            && let Some(to) = note.split(", ").nth(1)
                        {
                            t.part = to.to_owned();
                        }
                        t
                    })
                    .collect(),
            };
            if contexts.is_empty() && v.count != Some(0) {
                failures.push((edit.id.clone(), "verify selected nothing".into()));
                continue;
            }
            for c in &contexts {
                let Ok(text) = pkg.text(&c.part) else {
                    failures.push((edit.id.clone(), format!("{} is missing", c.part)));
                    continue;
                };
                let Ok(doc) = xml::parse(text) else { continue };
                let Some(node) = semantic::find(&doc, &c.path) else {
                    failures.push((edit.id.clone(), format!("{} no longer exists", c.path)));
                    continue;
                };
                if let Some(prop) = v.property {
                    let styles_text = pkg.text("word/styles.xml").ok();
                    let sdoc = styles_text.and_then(|t| xml::parse(t).ok());
                    let sheet = StyleSheet { doc: sdoc.as_ref() };
                    let have = props::effective(&sheet, node, prop).value.unwrap_or(Value::Null);
                    if let Some(want) = &v.equals
                        && !values_equal(&have, want)
                    {
                        failures.push((edit.id.clone(), format!("{} is {have}, expected {want}", prop.name)));
                    }
                    continue;
                }
                let Some(x) = &v.xpath else { continue };
                let Ok(sel) = Selector::parse(x, &ns) else { continue };
                let hits = sel.eval(node);
                if v.absent && !hits.is_empty() {
                    failures.push((edit.id.clone(), format!("{x} should be absent at {}", c.path)));
                }
                if let Some(n) = v.count
                    && hits.len() != n
                {
                    failures.push((
                        edit.id.clone(),
                        format!("{x} matched {} times at {}, expected {n}", hits.len(), c.path),
                    ));
                }
                if let Some(want) = &v.equals {
                    let want = want.as_str().map_or_else(|| want.to_string(), str::to_owned);
                    let vals: Vec<String> = hits.iter().map(Hit::value).collect();
                    if vals.is_empty() || vals.iter().any(|h| *h != want) {
                        failures.push((
                            edit.id.clone(),
                            format!("{x} is {vals:?} at {}, expected {want:?}", c.path),
                        ));
                    }
                }
                if !v.absent && v.count.is_none() && v.equals.is_none() && hits.is_empty() {
                    failures.push((edit.id.clone(), format!("{x} should exist at {}", c.path)));
                }
            }
        }
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob("word/header*.xml", "word/header3.xml"));
        assert!(!glob("word/header*.xml", "word/footer1.xml"));
        assert!(glob("word/document.xml", "word/document.xml"));
    }

    #[test]
    fn relative_targets() {
        assert_eq!(relative_target("word/document.xml", "word/header4.xml"), "header4.xml");
        assert_eq!(relative_target("word/document.xml", "customXml/item1.xml"), "../customXml/item1.xml");
    }

    #[test]
    fn plans_need_scope_and_version() {
        assert!(Plan::parse(&json!({"schema": SCHEMA, "edits": []})).is_err());
        let ok = Plan::parse(&json!({
            "schema_version": 1, "allowed_parts": ["word/document.xml"],
            "edits": [{"select": {"role": "heading.1"}, "op": "set", "property": "space_after_pt", "value": 6}]
        }));
        assert!(ok.is_ok());
        let bad = Plan::parse(&json!({
            "schema_version": 1, "allowed_parts": [],
            "edits": [{"select": "role=x", "op": "frobnicate"}]
        }));
        assert!(bad.unwrap_err().message.contains("unknown op"));
    }
}
