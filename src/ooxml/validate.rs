//! Package validation: content types, relationships, XML, ids and the child
//! order of the property containers edits touch.

use std::collections::{BTreeMap, BTreeSet};

use crate::agent::Diagnostic;

use super::pkg::Pkg;
use super::xml::{self, W};

/// Relationship types that bring active or external content.
pub const ACTIVE_RELS: &[&str] = &[
    "/vbaProject",
    "/activeXControl",
    "/activeXControlBinary",
    "/oleObject",
    "/package",
    "/attachedTemplate",
    "/frame",
    "/subDocument",
    "/externalLinkPath",
];

pub fn is_active_content_type(ct: &str) -> bool {
    let ct = ct.to_ascii_lowercase();
    ct.contains("macroenabled")
        || ct.contains("vbaproject")
        || ct.contains("activex")
        || ct.contains("oleobject")
}

/// Every problem found, with stable codes. Errors make a package invalid.
/// What `validate` looks at, for the `checks` list in its output.
pub const CHECKS: &[&str] = &[
    "content types for every part",
    "active content (macros, ActiveX, OLE objects)",
    "relationship ids, targets and orphans",
    "external relationships",
    "XML well-formedness, encoding, DTDs and namespace prefixes",
    "r:id references against each part's relationships",
    "child element order for pPr, rPr, sectPr, tblPr, tcPr and style",
    "bookmark ids and names",
    "field begin/separate/end balance",
    "drawing ids",
    "digital signatures",
];

pub fn validate(pkg: &Pkg) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    if pkg.signed {
        out.push(
            Diagnostic::info(
                "package.signed",
                "the package carries a digital signature; mdpack opens it read-only",
            )
            .rule("ooxml.read_only"),
        );
    }
    let ct = pkg.content_types();
    if !pkg.has("[Content_Types].xml") {
        out.push(
            Diagnostic::error("package.no_content_types", "[Content_Types].xml is missing")
                .part("[Content_Types].xml", None),
        );
    }
    for e in pkg.parts() {
        if e.name == "[Content_Types].xml" {
            continue;
        }
        match ct.of(&e.name) {
            None => out.push(
                Diagnostic::error("package.no_content_type", format!("{} has no content type", e.name))
                    .part(&e.name, None)
                    .repair("add an Override or Default entry to [Content_Types].xml", "package"),
            ),
            Some(t) if is_active_content_type(&t) => out.push(
                Diagnostic::warning("package.active_content", format!("{} is active content ({t})", e.name))
                    .part(&e.name, None),
            ),
            _ => {}
        }
    }
    for name in ct.overrides.keys() {
        if !pkg.parts().any(|e| e.name.eq_ignore_ascii_case(name)) {
            out.push(
                Diagnostic::warning(
                    "package.stale_override",
                    format!("[Content_Types].xml names a missing part /{name}"),
                )
                .part("[Content_Types].xml", None),
            );
        }
    }

    // Relationships.
    let mut rel_ids: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for e in pkg.parts().filter(|e| e.name.ends_with(".rels")) {
        let Some(src) = super::pkg::rels_source(&e.name) else { continue };
        let text = match std::str::from_utf8(&e.data) {
            Ok(t) => t,
            Err(_) => {
                out.push(
                    Diagnostic::error("xml.encoding", format!("{} is not UTF-8", e.name)).part(&e.name, None),
                );
                continue;
            }
        };
        let Ok(doc) = xml::parse(text) else { continue };
        let mut ids = BTreeSet::new();
        for n in doc.root_element().children().filter(|n| n.is_element()) {
            let id = n.attribute("Id").unwrap_or_default().to_owned();
            if !ids.insert(id.clone()) {
                out.push(
                    Diagnostic::error("rel.duplicate_id", format!("relationship id {id} is used twice"))
                        .part(&e.name, Some(format!("Id={id}"))),
                );
            }
        }
        if !src.is_empty() && !pkg.has(&src) {
            out.push(
                Diagnostic::warning("rel.orphan", format!("{} describes a missing part {src}", e.name))
                    .part(&e.name, None),
            );
        }
        for r in super::pkg::parse_rels(&src, text).unwrap_or_default() {
            if r.external {
                let active = ACTIVE_RELS.iter().any(|k| r.kind.ends_with(k));
                let d = if active {
                    Diagnostic::warning(
                        "rel.external_active",
                        format!("{} links external active content: {}", r.id, r.target_raw),
                    )
                } else {
                    Diagnostic::info(
                        "rel.external",
                        format!(
                            "{} points outside the package ({}); it is never fetched",
                            r.id,
                            r.short_kind()
                        ),
                    )
                };
                out.push(d.part(&e.name, Some(format!("Id={}", r.id))).observed(r.target_raw.clone()));
                continue;
            }
            match &r.target {
                None => out.push(
                    Diagnostic::error(
                        "rel.unsafe_target",
                        format!("{} targets {} outside the package", r.id, r.target_raw),
                    )
                    .part(&e.name, Some(format!("Id={}", r.id))),
                ),
                Some(t) if !pkg.has(t) => out.push(
                    Diagnostic::error("rel.dangling", format!("{} targets missing part {t}", r.id))
                        .part(&e.name, Some(format!("Id={}", r.id)))
                        .expected(t.clone()),
                ),
                Some(t) => {
                    if ACTIVE_RELS.iter().any(|k| r.kind.ends_with(k)) {
                        out.push(
                            Diagnostic::warning(
                                "package.active_content",
                                format!("{} links active content {t}", r.id),
                            )
                            .part(&e.name, Some(format!("Id={}", r.id))),
                        );
                    }
                }
            }
        }
        rel_ids.insert(src, ids);
    }

    // XML parts.
    let mut doc_pr: BTreeMap<String, String> = BTreeMap::new();
    for e in pkg.parts() {
        if !pkg.is_xml(&e.name) || e.name.ends_with(".rels") {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&e.data) else {
            out.push(
                Diagnostic::error("xml.encoding", format!("{} is not UTF-8", e.name)).part(&e.name, None),
            );
            continue;
        };
        let doc = match xml::parse(text) {
            Ok(d) => d,
            Err(m) => {
                let code = if m.contains("prefix") || m.contains("namespace") {
                    "xml.unbound_prefix"
                } else if m.contains("DTD") {
                    "xml.dtd"
                } else {
                    "xml.malformed"
                };
                out.push(Diagnostic::error(code, format!("{}: {m}", e.name)).part(&e.name, None));
                continue;
            }
        };
        // r:id and friends must name a relationship of this part.
        let ids = rel_ids.get(&e.name);
        for n in doc.descendants().filter(|n| n.is_element()) {
            for a in n.attributes().filter(|a| a.namespace() == Some(xml::R)) {
                if !ids.is_some_and(|s| s.contains(a.value())) && !a.value().is_empty() {
                    out.push(
                        Diagnostic::error(
                            "rel.missing_id",
                            format!(
                                "{} refers to relationship {} that {} does not define",
                                xml::display_name(n.tag_name().namespace(), n.tag_name().name()),
                                a.value(),
                                e.name
                            ),
                        )
                        .part(&e.name, Some(xml::path(n))),
                    );
                }
            }
        }
        if doc.root_element().tag_name().namespace() != Some(W) {
            continue;
        }
        for (path, msg) in xml::order_problems(&doc) {
            out.push(
                Diagnostic::error("xml.child_order", msg)
                    .part(&e.name, Some(path))
                    .rule("ECMA-376 Part 1 sequence"),
            );
        }
        let mut starts: BTreeMap<String, String> = BTreeMap::new();
        let mut names: BTreeSet<String> = BTreeSet::new();
        let mut ends: BTreeSet<String> = BTreeSet::new();
        let mut field_depth: i32 = 0;
        for n in doc.descendants().filter(|n| n.is_element()) {
            if xml::is(n, W, "bookmarkStart") {
                let id = xml::attr(n, W, "id").unwrap_or_default().to_owned();
                let name = xml::attr(n, W, "name").unwrap_or_default().to_owned();
                if starts.insert(id.clone(), name.clone()).is_some() {
                    out.push(
                        Diagnostic::error("bookmark.duplicate_id", format!("bookmark id {id} is used twice"))
                            .part(&e.name, Some(xml::path(n))),
                    );
                }
                if !name.is_empty() && name != "_GoBack" && !names.insert(name.clone()) {
                    out.push(
                        Diagnostic::error(
                            "bookmark.duplicate_name",
                            format!("bookmark {name} is defined twice"),
                        )
                        .part(&e.name, Some(xml::path(n))),
                    );
                }
            } else if xml::is(n, W, "bookmarkEnd") {
                ends.insert(xml::attr(n, W, "id").unwrap_or_default().to_owned());
            } else if xml::is(n, W, "fldChar") && !n.ancestors().any(|a| xml::is(a, xml::MC, "Fallback")) {
                match xml::attr(n, W, "fldCharType") {
                    Some("begin") => field_depth += 1,
                    Some("end") => {
                        field_depth -= 1;
                        if field_depth < 0 {
                            out.push(
                                Diagnostic::error("field.unbalanced", "a field ends that never began")
                                    .part(&e.name, Some(xml::path(n))),
                            );
                            field_depth = 0;
                        }
                    }
                    _ => {}
                }
            } else if xml::is(n, xml::WP, "docPr") {
                let id = n.attribute("id").unwrap_or_default().to_owned();
                if let Some(first) = doc_pr.insert(format!("{}#{id}", e.name), xml::path(n)) {
                    out.push(
                        Diagnostic::warning("drawing.duplicate_id", format!("drawing id {id} is used twice"))
                            .part(&e.name, Some(first)),
                    );
                }
            } else if xml::is(n, W, "body") {
                let kids: Vec<_> = n.children().filter(|c| c.is_element()).collect();
                if let Some(pos) = kids.iter().position(|c| xml::is(*c, W, "sectPr"))
                    && pos + 1 != kids.len()
                {
                    out.push(
                        Diagnostic::error("xml.child_order", "w:sectPr must be the last child of w:body")
                            .part(&e.name, Some(xml::path(kids[pos]))),
                    );
                }
            }
        }
        if field_depth > 0 {
            out.push(
                Diagnostic::error("field.unbalanced", format!("{field_depth} field(s) begin but never end"))
                    .part(&e.name, None),
            );
        }
        for (id, name) in &starts {
            if !ends.contains(id) {
                out.push(
                    Diagnostic::warning("bookmark.unclosed", format!("bookmark {name} (id {id}) has no end"))
                        .part(&e.name, None),
                );
            }
        }
    }
    if pkg.main_part().is_none() {
        out.push(Diagnostic::error(
            "package.no_document",
            "no officeDocument relationship and no word/document.xml",
        ));
    }
    out
}

/// A stable key for comparing diagnostics before and after an edit.
pub fn key(d: &Diagnostic) -> String {
    format!("{}|{}|{:?}", d.code, d.message, d.part)
}
