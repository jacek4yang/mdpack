//! Compare two OOXML packages: parts, relationships, content types, XML
//! structure and paragraph text.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use roxmltree::Node;
use serde_json::{Value, json};
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline};

use super::pkg::Pkg;
use super::props::{self, StyleSheet};
use super::semantic::{self, IdMap};
use super::xml::{self, W};

const DEADLINE: Duration = Duration::from_secs(2);
/// Most XML changes reported per part.
const MAX_XML_CHANGES: usize = 200;

fn deadline() -> Option<Instant> {
    Some(Instant::now() + DEADLINE)
}

#[derive(Debug, Default)]
pub struct Summary {
    pub parts_added: usize,
    pub parts_removed: usize,
    pub parts_modified: usize,
    pub parts_unchanged: usize,
    pub xml_changes: usize,
    pub paragraphs_changed: usize,
}

/// Full comparison as JSON plus counts.
pub fn diff(a: &Pkg, b: &Pkg, ids: &IdMap) -> (Value, Summary) {
    let mut sum = Summary::default();
    let names: BTreeSet<&str> =
        a.parts().chain(b.parts()).map(|e| e.name.as_str()).filter(|n| !n.ends_with('/')).collect();
    let mut parts = Vec::new();
    let mut details = Vec::new();
    for name in names {
        let (ea, eb) = (a.get(name), b.get(name));
        let status = match (ea, eb) {
            (Some(x), Some(y)) if x.data == y.data => "unchanged",
            (Some(_), Some(_)) => "modified",
            (None, Some(_)) => "added",
            (Some(_), None) => "removed",
            (None, None) => continue,
        };
        match status {
            "unchanged" => sum.parts_unchanged += 1,
            "modified" => sum.parts_modified += 1,
            "added" => sum.parts_added += 1,
            _ => sum.parts_removed += 1,
        }
        if status == "unchanged" {
            continue;
        }
        let mut row = json!({ "part": name, "status": status });
        if let Some(x) = ea {
            row["sha256_before"] = json!(super::digest(&x.data));
            row["bytes_before"] = json!(x.data.len());
        }
        if let Some(y) = eb {
            row["sha256_after"] = json!(super::digest(&y.data));
            row["bytes_after"] = json!(y.data.len());
        }
        parts.push(row);
        if status != "modified" {
            continue;
        }
        if super::pkg::rels_source(name).is_some() {
            details.push(rel_diff(a, b, name));
            continue;
        }
        if name == "[Content_Types].xml" {
            details.push(content_type_diff(a, b));
            continue;
        }
        if let (Ok(ta), Ok(tb)) = (a.text(name), b.text(name))
            && let (Ok(da), Ok(db)) = (xml::parse(ta), xml::parse(tb))
        {
            let mut changes = Vec::new();
            xml_diff(ta, da.root_element(), tb, db.root_element(), &mut changes);
            sum.xml_changes += changes.len();
            let truncated = changes.len() > MAX_XML_CHANGES;
            changes.truncate(MAX_XML_CHANGES);
            let mut d = json!({ "part": name, "xml_changes": changes });
            if truncated {
                d["xml_changes_truncated"] = json!(true);
            }
            if name.starts_with("word/") && da.descendants().any(|n| xml::is(n, W, "p")) {
                let sa = a.text("word/styles.xml").ok().and_then(|t| xml::parse(t).ok());
                let sb = b.text("word/styles.xml").ok().and_then(|t| xml::parse(t).ok());
                let paras = paragraph_diff(
                    &da,
                    &StyleSheet { doc: sa.as_ref() },
                    &db,
                    &StyleSheet { doc: sb.as_ref() },
                    ids,
                );
                sum.paragraphs_changed += paras.len();
                d["paragraphs"] = json!(paras);
            }
            details.push(d);
        }
    }
    let v = json!({
        "base_sha256": a.sha256,
        "other_sha256": b.sha256,
        "identical_bytes": a.original == b.original,
        "summary": {
            "parts_added": sum.parts_added,
            "parts_removed": sum.parts_removed,
            "parts_modified": sum.parts_modified,
            "parts_unchanged": sum.parts_unchanged,
            "xml_changes": sum.xml_changes,
            "paragraphs_changed": sum.paragraphs_changed,
        },
        "parts": parts,
        "details": details,
    });
    (v, sum)
}

fn rel_diff(a: &Pkg, b: &Pkg, rels_part: &str) -> Value {
    let src = super::pkg::rels_source(rels_part).unwrap_or_default();
    let (ra, rb) = (a.rels(&src), b.rels(&src));
    let mut changes = Vec::new();
    for r in &ra {
        match rb.iter().find(|x| x.id == r.id) {
            None => changes.push(
                json!({ "change": "removed", "id": r.id, "type": r.short_kind(), "target": r.target_raw }),
            ),
            Some(x) if x != r => changes.push(json!({
                "change": "modified", "id": r.id,
                "before": { "type": r.short_kind(), "target": r.target_raw, "external": r.external },
                "after": { "type": x.short_kind(), "target": x.target_raw, "external": x.external },
            })),
            _ => {}
        }
    }
    for x in rb.iter().filter(|x| !ra.iter().any(|r| r.id == x.id)) {
        changes.push(json!({ "change": "added", "id": x.id, "type": x.short_kind(), "target": x.target_raw, "external": x.external }));
    }
    json!({ "part": rels_part, "source": if src.is_empty() { "package".to_owned() } else { src }, "relationships": changes })
}

fn content_type_diff(a: &Pkg, b: &Pkg) -> Value {
    let (ca, cb) = (a.content_types(), b.content_types());
    let mut changes = Vec::new();
    for (kind, ma, mb) in
        [("default", &ca.defaults, &cb.defaults), ("override", &ca.overrides, &cb.overrides)]
    {
        for (k, v) in ma {
            match mb.get(k) {
                None => {
                    changes.push(json!({ "change": "removed", "kind": kind, "key": k, "content_type": v }))
                }
                Some(w) if w != v => changes
                    .push(json!({ "change": "modified", "kind": kind, "key": k, "before": v, "after": w })),
                _ => {}
            }
        }
        for (k, w) in mb.iter().filter(|(k, _)| !ma.contains_key(*k)) {
            changes.push(json!({ "change": "added", "kind": kind, "key": k, "content_type": w }));
        }
    }
    json!({ "part": "[Content_Types].xml", "content_types": changes })
}

fn raw<'t>(text: &'t str, n: Node) -> &'t str {
    &text[n.range()]
}

fn start_tag<'t>(text: &'t str, n: Node) -> &'t str {
    let t = xml::tags(text, n);
    &text[n.range().start..t.start_end]
}

fn attrs(n: Node) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> =
        n.attributes().map(|a| (xml::display_name(a.namespace(), a.name()), a.value().to_owned())).collect();
    v.sort();
    v
}

fn direct_text(n: Node) -> String {
    n.children().filter(|c| c.is_text()).filter_map(|c| c.text()).collect()
}

/// Minimal structural differences between two elements, aligned by content.
fn xml_diff(ta: &str, a: Node, tb: &str, b: Node, out: &mut Vec<Value>) {
    if out.len() > MAX_XML_CHANGES {
        return;
    }
    if raw(ta, a) == raw(tb, b) {
        return;
    }
    if a.tag_name() != b.tag_name() {
        out.push(json!({ "change": "replaced", "path": xml::path(a), "path_after": xml::path(b) }));
        return;
    }
    if start_tag(ta, a) != start_tag(tb, b) {
        let (xa, xb) = (attrs(a), attrs(b));
        let mut changes = Vec::new();
        for (k, v) in &xa {
            match xb.iter().find(|(kk, _)| kk == k) {
                None => changes.push(json!({ "attribute": k, "before": v, "after": Value::Null })),
                Some((_, w)) if w != v => changes.push(json!({ "attribute": k, "before": v, "after": w })),
                _ => {}
            }
        }
        for (k, w) in xb.iter().filter(|(k, _)| !xa.iter().any(|(kk, _)| kk == k)) {
            changes.push(json!({ "attribute": k, "before": Value::Null, "after": w }));
        }
        if !changes.is_empty() {
            out.push(json!({ "change": "attributes", "path": xml::path(b), "attributes": changes }));
        } else {
            out.push(json!({ "change": "namespace_declarations", "path": xml::path(b) }));
        }
    }
    let (sa, sb) = (direct_text(a), direct_text(b));
    if sa != sb {
        out.push(json!({ "change": "text", "path": xml::path(b), "before": semantic::clip(&sa, 200), "after": semantic::clip(&sb, 200) }));
    }
    let ca: Vec<Node> = a.children().filter(|c| c.is_element()).collect();
    let cb: Vec<Node> = b.children().filter(|c| c.is_element()).collect();
    let ka: Vec<&str> = ca.iter().map(|n| raw(ta, *n)).collect();
    let kb: Vec<&str> = cb.iter().map(|n| raw(tb, *n)).collect();
    for op in capture_diff_slices_deadline(Algorithm::Myers, &ka, &kb, deadline()) {
        match op {
            DiffOp::Equal { .. } => {}
            DiffOp::Delete { old_index, old_len, .. } => {
                for n in &ca[old_index..old_index + old_len] {
                    out.push(
                        json!({ "change": "removed", "path": xml::path(*n), "element": n.tag_name().name() }),
                    );
                }
            }
            DiffOp::Insert { new_index, new_len, .. } => {
                for n in &cb[new_index..new_index + new_len] {
                    out.push(json!({ "change": "inserted", "path": xml::path(*n), "element": n.tag_name().name() }));
                }
            }
            DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                let pairs = old_len.min(new_len);
                for i in 0..pairs {
                    xml_diff(ta, ca[old_index + i], tb, cb[new_index + i], out);
                }
                for n in &ca[old_index + pairs..old_index + old_len] {
                    out.push(
                        json!({ "change": "removed", "path": xml::path(*n), "element": n.tag_name().name() }),
                    );
                }
                for n in &cb[new_index + pairs..new_index + new_len] {
                    out.push(json!({ "change": "inserted", "path": xml::path(*n), "element": n.tag_name().name() }));
                }
            }
        }
    }
}

/// Paragraph-level changes: text, and direct formatting on paragraphs whose
/// text did not change.
fn paragraph_diff(
    da: &roxmltree::Document,
    sa: &StyleSheet,
    db: &roxmltree::Document,
    sb: &StyleSheet,
    ids: &IdMap,
) -> Vec<Value> {
    let pa = semantic::paragraphs(da, sa, ids);
    let pb = semantic::paragraphs(db, sb, ids);
    let ka: Vec<&str> = pa.iter().map(|p| p.text.as_str()).collect();
    let kb: Vec<&str> = pb.iter().map(|p| p.text.as_str()).collect();
    let mut out = Vec::new();
    let format_changes = |i: usize, j: usize, out: &mut Vec<Value>| {
        let (Some(na), Some(nb)) = (semantic::find(da, &pa[i].path), semantic::find(db, &pb[j].path)) else {
            return;
        };
        let mut fmt = Vec::new();
        for prop in
            props::PROPS.iter().filter(|p| matches!(p.scope, props::Scope::Paragraph | props::Scope::Run))
        {
            let (x, y) = (props::direct(na, prop), props::direct(nb, prop));
            if x != y {
                fmt.push(json!({ "property": prop.name, "before": x, "after": y }));
            }
        }
        if !fmt.is_empty() || pa[i].style_id != pb[j].style_id {
            let mut v = json!({ "change": "formatting", "path": pb[j].path, "roles": pb[j].roles, "text": semantic::clip(&pb[j].text, 80), "direct": fmt });
            if pa[i].style_id != pb[j].style_id {
                v["style"] = json!({ "before": pa[i].style_id, "after": pb[j].style_id });
            }
            if let Some(id) = &pb[j].semantic_id {
                v["id"] = json!(id);
            }
            out.push(v);
        }
    };
    for op in capture_diff_slices_deadline(Algorithm::Myers, &ka, &kb, deadline()) {
        match op {
            DiffOp::Equal { old_index, new_index, len } => {
                for k in 0..len {
                    format_changes(old_index + k, new_index + k, &mut out);
                }
            }
            DiffOp::Delete { old_index, old_len, .. } => {
                for p in &pa[old_index..old_index + old_len] {
                    out.push(json!({ "change": "removed", "path": p.path, "roles": p.roles, "text": semantic::clip(&p.text, 200) }));
                }
            }
            DiffOp::Insert { new_index, new_len, .. } => {
                for p in &pb[new_index..new_index + new_len] {
                    out.push(json!({ "change": "inserted", "path": p.path, "roles": p.roles, "text": semantic::clip(&p.text, 200) }));
                }
            }
            DiffOp::Replace { old_index, old_len, new_index, new_len } => {
                let pairs = old_len.min(new_len);
                for k in 0..pairs {
                    let (p, q) = (&pa[old_index + k], &pb[new_index + k]);
                    let mut v = json!({ "change": "text", "path": q.path, "roles": q.roles, "before": semantic::clip(&p.text, 200), "after": semantic::clip(&q.text, 200) });
                    if let Some(id) = &q.semantic_id {
                        v["id"] = json!(id);
                    }
                    out.push(v);
                    format_changes(old_index + k, new_index + k, &mut out);
                }
                for p in &pa[old_index + pairs..old_index + old_len] {
                    out.push(json!({ "change": "removed", "path": p.path, "roles": p.roles, "text": semantic::clip(&p.text, 200) }));
                }
                for p in &pb[new_index + pairs..new_index + new_len] {
                    out.push(json!({ "change": "inserted", "path": p.path, "roles": p.roles, "text": semantic::clip(&p.text, 200) }));
                }
            }
        }
    }
    out
}
