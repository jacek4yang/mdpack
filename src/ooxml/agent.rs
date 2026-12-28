//! `query`, `patch`, `diff`, `validate` on Word packages.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::pkg::{Fault, Pkg};
use super::plan::{self, Plan};
use super::props::{self, StyleSheet};
use super::semantic::{self, IdMap, Query};
use super::{diff as pkgdiff, validate as pkgvalidate, xml};
use crate::agent::cli::{Args, Failure, read_input};
use crate::agent::{Diagnostic, Envelope, Severity, exit};

type Res = Result<Envelope, Failure>;

/// Default number of matches returned per page.
const PAGE: usize = 50;
/// Raw XML returned per match, at most.
const XML_CLIP: usize = 64 * 1024;

fn fault(f: &Fault) -> Diagnostic {
    let d = Diagnostic::error(f.code, &f.message);
    match &f.part {
        Some(p) => d.part(p, None),
        None => d,
    }
}

fn open(path: &str) -> Result<(Pkg, IdMap), Failure> {
    let bytes = std::fs::read(path)
        .map_err(|e| Failure::Diag(Diagnostic::error("input.read", format!("{path}: {e}")), exit::FAILED))?;
    let pkg = Pkg::open(bytes).map_err(|f| {
        Failure::Diag(fault(&f).repair("check that this is a .docx file", "input"), exit::FAILED)
    })?;
    Ok((pkg, semantic::sidecar_ids(Path::new(path))))
}

fn page_of<T: Clone>(items: &[T], a: &Args) -> (Vec<T>, Value) {
    let offset = a.common.offset;
    let limit = a.common.limit.unwrap_or(PAGE);
    let page: Vec<T> = items.iter().skip(offset).take(limit).cloned().collect();
    let next = (offset + page.len() < items.len()).then_some(offset + page.len());
    let info = json!({ "total": items.len(), "offset": offset, "returned": page.len(), "next_offset": next });
    (page, info)
}

fn layout_note() -> Value {
    json!({
        "measured": false,
        "label": "structural",
        "note": "paths and roles come from the package structure; Word lays out pages when it opens the file. Use `mdpack preview` on the project for measured geometry."
    })
}

fn inventory(pkg: &Pkg) -> Vec<Value> {
    let cts = pkg.content_types();
    let mut incoming: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for src in std::iter::once(String::new()).chain(pkg.rel_sources()) {
        for r in pkg.rels(&src) {
            if let Some(t) = &r.target {
                let from = if src.is_empty() { "package" } else { src.as_str() };
                incoming.entry(t.clone()).or_default().push(format!("{from}#{}", r.id));
            }
        }
    }
    pkg.parts()
        .filter(|e| !e.name.ends_with('/'))
        .map(|e| {
            let rels: Vec<Value> = if super::pkg::rels_source(&e.name).is_some() {
                Vec::new()
            } else {
                pkg.rels(&e.name)
                    .iter()
                    .map(|r| {
                        json!({ "id": r.id, "type": r.short_kind(),
                                "target": r.target.clone().unwrap_or_else(|| r.target_raw.clone()), "external": r.external })
                    })
                    .collect()
            };
            let mut v = json!({
                "part": e.name,
                "content_type": cts.of(&e.name),
                "bytes": e.data.len(),
                "sha256": super::digest(&e.data),
                "xml": pkg.is_xml(&e.name),
            });
            if !rels.is_empty() {
                v["relationships"] = json!(rels);
            }
            if let Some(i) = incoming.get(&e.name) {
                v["referenced_by"] = json!(i);
            }
            v
        })
        .collect()
}

fn parse_selector(s: &str) -> Result<Query, Failure> {
    if s.trim_start().starts_with('{') {
        let v: Value = serde_json::from_str(s).map_err(|e| Failure::Usage(format!("selector JSON: {e}")))?;
        Query::from_json(&v).map_err(|f| Failure::Usage(f.message))
    } else {
        Query::parse_str(s).map_err(|f| Failure::Usage(f.message))
    }
}

fn read_part<'p>(pkg: &'p Pkg, part: &str) -> Result<&'p str, Failure> {
    pkg.text(part).map_err(|f| Failure::Diag(fault(&f), exit::FAILED))
}

pub fn query(a: &Args) -> Res {
    a.known(&[
        "json", "compact", "severity", "code", "limit", "offset", "selector", "part", "explain", "xml",
        "parts",
    ])?;
    let file = a.one("DOCX file")?.to_owned();
    let (pkg, ids) = open(&file)?;
    let mut data =
        json!({ "file": file, "sha256": pkg.sha256, "signed": pkg.signed, "main_part": pkg.main_part() });
    let mut diags = Vec::new();
    if pkg.signed {
        diags.push(Diagnostic::info(
            "package.signed",
            "the package is digitally signed; patch will refuse to change it",
        ));
    }
    if a.flag("parts") {
        let inv = inventory(&pkg);
        let (page, info) = page_of(&inv, a);
        data["parts"] = json!(page);
        data["page"] = info;
        return Ok(Envelope::new("query", data, diags));
    }
    let Some(sel) = a.get("selector") else {
        if let (Some(part), true) = (a.get("part"), a.flag("xml")) {
            let text = read_part(&pkg, part)?;
            data["part"] = json!(part);
            data["xml_sha256"] = json!(super::digest(text.as_bytes()));
            data["xml"] = json!(text);
            return Ok(Envelope::new("query", data, diags));
        }
        return outline(&pkg, &ids, a, data, diags);
    };
    let mut q = parse_selector(sel)?;
    if let Some(p) = a.get("part") {
        q.part = Some(p.to_owned());
    }
    let targets = semantic::resolve(&pkg, &q, &ids).map_err(|f| {
        let code = if f.code.starts_with("selector") { exit::USAGE } else { exit::FAILED };
        Failure::Diag(
            fault(&f).repair("see `mdpack schema query --json` for selector keys", "selector"),
            code,
        )
    })?;
    let (page, info) = page_of(&targets, a);
    let st_text = pkg.text("word/styles.xml").ok();
    let st = st_text.and_then(|t| xml::parse(t).ok());
    let sheet = StyleSheet { doc: st.as_ref() };
    let ns = super::select::namespaces(&q.namespaces);
    let mut matches = Vec::new();
    for t in &page {
        let text = read_part(&pkg, &t.part)?;
        let Ok(doc) = xml::parse(text) else { continue };
        let Some(node) = semantic::find(&doc, &t.path) else { continue };
        let mut m = json!({
            "part": t.part,
            "path": t.path,
            "element": xml::display_name(node.tag_name().namespace(), node.tag_name().name()),
            "xml_sha256": super::digest(&text.as_bytes()[node.range()]),
        });
        if let Some(leaf) = &t.leaf {
            m["leaf"] = json!(leaf);
            let step = if leaf.starts_with('@') { leaf.clone() } else { "text()".into() };
            if let Ok(s) = super::select::Selector::parse(&format!("{}/{step}", t.path), &ns) {
                m["value"] =
                    json!(s.eval(doc.root()).iter().map(super::select::Hit::value).collect::<Vec<_>>());
            }
        }
        if node.has_tag_name((xml::W, "p")) {
            let paras = semantic::paragraphs(&doc, &sheet, &ids);
            if let Some(p) = paras.iter().find(|p| p.path == t.path) {
                m["paragraph"] = p.to_json();
            }
        } else {
            m["text"] = json!(semantic::clip(&xml::visible_text(node), 400));
        }
        if a.flag("explain") && ["p", "r", "style"].iter().any(|l| node.has_tag_name((xml::W, *l))) {
            m["explain"] = props::explain(&sheet, node);
        }
        if a.flag("xml") {
            let raw = &text[node.range()];
            m["xml"] = json!(semantic::clip(raw, XML_CLIP));
            if raw.len() > XML_CLIP {
                m["xml_truncated"] = json!(true);
            }
        }
        matches.push(m);
    }
    data["selector"] = json!(sel);
    data["count"] = json!(targets.len());
    data["matches"] = json!(matches);
    data["page"] = info;
    data["layout"] = layout_note();
    if targets.is_empty() {
        diags.push(
            Diagnostic::info("selector.no_match", "the selector matched nothing")
                .repair("drop a key, or run `mdpack query FILE --json` for the outline", "selector"),
        );
    }
    Ok(Envelope::new("query", data, diags))
}

fn outline(pkg: &Pkg, ids: &IdMap, a: &Args, mut data: Value, diags: Vec<Diagnostic>) -> Res {
    let main = pkg.main_part().ok_or_else(|| {
        Failure::Diag(Diagnostic::error("package.no_document", "no main document part"), exit::FAILED)
    })?;
    let text = read_part(pkg, &main)?;
    let doc = xml::parse(text)
        .map_err(|e| Failure::Diag(Diagnostic::error("xml.malformed", e).part(&main, None), exit::FAILED))?;
    let st = pkg.text("word/styles.xml").ok().and_then(|t| xml::parse(t).ok());
    let paras = semantic::paragraphs(&doc, &StyleSheet { doc: st.as_ref() }, ids);
    let mut roles: BTreeMap<String, usize> = BTreeMap::new();
    for p in &paras {
        for r in &p.roles {
            *roles.entry(r.clone()).or_default() += 1;
        }
    }
    let outline: Vec<Value> = paras
        .iter()
        .filter(|p| p.roles.iter().any(|r| r != "body" && r != "table.cell" && r != "empty"))
        .map(semantic::Para::to_json)
        .collect();
    let (page, info) = page_of(&outline, a);
    data["paragraphs"] = json!(paras.len());
    data["sections"] = json!(semantic::sections(&doc).len());
    data["tables"] = json!(doc.descendants().filter(|n| xml::is(*n, xml::W, "tbl")).count());
    data["roles"] = json!(roles);
    data["outline"] = json!(page);
    data["page"] = info;
    data["layout"] = layout_note();
    data["semantic_ids"] = json!(if ids.is_empty() {
        "none: no build sidecar next to this file"
    } else {
        "from the build sidecar"
    });
    Ok(Envelope::new("query", data, diags))
}

fn changed_parts(before: &Pkg, after: &Pkg) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut modified, mut added, mut removed) = (Vec::new(), Vec::new(), Vec::new());
    for e in after.parts() {
        match before.get(&e.name) {
            None => added.push(e.name.clone()),
            Some(b) if b.data != e.data => modified.push(e.name.clone()),
            _ => {}
        }
    }
    for e in before.parts() {
        if !after.has(&e.name) {
            removed.push(e.name.clone());
        }
    }
    (modified, added, removed)
}

/// PDFs that the build sidecar next to `input` lists; a DOCX patch leaves them stale.
fn stale_outputs(input: &Path) -> Vec<String> {
    let Some(dir) = input.parent() else { return Vec::new() };
    let Ok(raw) = std::fs::read(dir.join(".mdpack").join("build.json")) else { return Vec::new() };
    let Ok(v) = serde_json::from_slice::<Value>(&raw) else { return Vec::new() };
    v["outputs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| o["path"].as_str())
        .filter(|p| p.ends_with(".pdf"))
        .map(str::to_owned)
        .collect()
}

fn rejected(data: Value, diags: Vec<Diagnostic>) -> Res {
    Ok(Envelope::new("patch", data, diags).with_exit(exit::REJECTED))
}

pub fn patch(a: &Args) -> Res {
    // Every patch result says whether anything was written.
    match patch_inner(a) {
        Err(Failure::Diag(d, code)) => {
            Ok(Envelope::new("patch", json!({ "file": a.positional.first(), "written": false }), vec![d])
                .with_exit(code))
        }
        other => other,
    }
}

fn patch_inner(a: &Args) -> Res {
    a.known(&[
        "json", "compact", "severity", "code", "limit", "offset", "plan", "dry-run", "output", "o", "force",
    ])?;
    let file = a.one("DOCX file")?.to_owned();
    let plan_arg = a
        .get("plan")
        .ok_or_else(|| Failure::Usage("--plan PLAN.json (or - for stdin) is required".into()))?;
    let dry = a.flag("dry-run");
    let output = a.get("output").or_else(|| a.get("o")).map(PathBuf::from);
    if !dry && output.is_none() {
        return Err(Failure::Usage("give -o OUT.docx, or --dry-run to preview".into()));
    }
    let raw = read_input(plan_arg)?;
    let plan_json: Value = serde_json::from_slice(&raw).map_err(|e| {
        Failure::Diag(Diagnostic::error("plan.invalid", format!("plan JSON: {e}")), exit::REJECTED)
    })?;
    let plan = Plan::parse(&plan_json).map_err(|f| {
        Failure::Diag(
            fault(&f).repair("compare the plan with `mdpack schema patch --json`", "plan"),
            exit::REJECTED,
        )
    })?;
    let (pkg, ids) = open(&file)?;
    let mut diags = Vec::new();
    let mut data = json!({ "file": file, "base_sha256": pkg.sha256, "dry_run": dry, "written": false });
    if pkg.signed {
        return Err(Failure::Diag(
            Diagnostic::error(
                "package.signed",
                "the package is digitally signed; changing it would break the signature",
            )
            .repair("ask the signer for an unsigned copy", "input"),
            exit::REJECTED,
        ));
    }
    match &plan.base_sha256 {
        None if dry => diags.push(
            Diagnostic::warning(
                "plan.no_base",
                "the plan does not pin base_sha256; a real run will refuse it",
            )
            .suggest(json!({ "base_sha256": pkg.sha256 }))
            .repair("add base_sha256 to the plan", "plan"),
        ),
        None => {
            return Err(Failure::Diag(
                Diagnostic::error("plan.no_base", "the plan does not pin base_sha256")
                    .expected("base_sha256 of the file being patched")
                    .suggest(json!({ "base_sha256": pkg.sha256 }))
                    .repair("add base_sha256 to the plan (dry runs print it)", "plan"),
                exit::REJECTED,
            ));
        }
        Some(b) if !b.eq_ignore_ascii_case(&pkg.sha256) => {
            // A file that already has every edit is not a conflict.
            let mut probe = pkg.clone();
            if let Ok(r) = plan::execute(&mut probe, &plan, &ids)
                && changed_parts(&pkg, &probe) == (Vec::new(), Vec::new(), Vec::new())
            {
                data["status"] = json!("already_applied");
                data["edits"] = json!(r.iter().map(plan::Report::to_json).collect::<Vec<_>>());
                diags.push(Diagnostic::info(
                    "plan.already_applied",
                    "the file differs from base_sha256 but already has every edit; nothing to write",
                ));
                return Ok(Envelope::new("patch", data, diags));
            }
            return Err(Failure::Diag(
                Diagnostic::error("plan.stale_base", "the file changed since the plan was written")
                    .expected(b.clone())
                    .observed(pkg.sha256.clone())
                    .repair("query the current file again and rewrite the plan against it", "plan"),
                exit::REJECTED,
            ));
        }
        Some(_) => {}
    }
    let base_keys: BTreeSet<String> = pkgvalidate::validate(&pkg).iter().map(pkgvalidate::key).collect();
    let mut work = pkg.clone();
    let reports = match plan::execute(&mut work, &plan, &ids) {
        Ok(r) => r,
        Err((f, so_far)) => {
            let edits: Vec<Value> = so_far.iter().map(plan::Report::to_json).collect();
            return rejected(
                json!({ "file": file, "base_sha256": pkg.sha256, "written": false, "edits_before_failure": edits }),
                vec![
                    fault(&f)
                        .rule(plan::SCHEMA)
                        .repair("fix the edit named in the message; nothing was written", "plan"),
                ],
            );
        }
    };
    data["edits"] = json!(reports.iter().map(plan::Report::to_json).collect::<Vec<_>>());
    let (modified, added, removed) = changed_parts(&pkg, &work);
    if modified.is_empty() && added.is_empty() && removed.is_empty() {
        data["status"] = json!("already_applied");
        diags.push(Diagnostic::info(
            "plan.already_applied",
            "every edit is already in the file; nothing to write",
        ));
        return Ok(Envelope::new("patch", data, diags));
    }
    let outside: Vec<String> = modified
        .iter()
        .chain(&added)
        .chain(&removed)
        .filter(|p| !plan.allowed_parts.iter().any(|g| plan::glob(g, p)))
        .cloned()
        .collect();
    if !outside.is_empty() {
        let mut wanted = plan.allowed_parts.clone();
        wanted.extend(outside.iter().cloned());
        return rejected(
            json!({ "file": file, "written": false, "edits": data["edits"].clone(), "parts_needed": outside }),
            vec![
                Diagnostic::error(
                    "plan.scope",
                    format!("the plan would change parts it does not allow: {}", outside.join(", ")),
                )
                .expected(plan.allowed_parts.clone())
                .observed(outside.clone())
                .suggest(json!({ "allowed_parts": wanted }))
                .repair("add these parts to allowed_parts if the change is intended", "plan"),
            ],
        );
    }
    // Validate the result: anything new and serious rejects the plan.
    let bytes = work.to_bytes().map_err(|f| Failure::Diag(fault(&f), exit::FAILED))?;
    let reopened =
        Pkg::open(bytes.clone()).map_err(|f| Failure::Diag(fault(&f).rule("reopen"), exit::FAILED))?;
    let new_issues: Vec<Diagnostic> = pkgvalidate::validate(&reopened)
        .into_iter()
        .filter(|d| !base_keys.contains(&pkgvalidate::key(d)))
        .collect();
    let errors = new_issues.iter().filter(|d| d.severity == Severity::Error).count();
    if errors > 0 {
        let mut ds = vec![
            Diagnostic::error(
                "plan.invalid_result",
                format!("the patched package would have {errors} new problem(s); nothing was written"),
            )
            .repair("see the diagnostics that follow", "plan"),
        ];
        ds.extend(new_issues.into_iter().filter(|d| d.severity == Severity::Error));
        return rejected(json!({ "file": file, "written": false, "edits": data["edits"].clone() }), ds);
    }
    for mut d in new_issues {
        d.message = format!("new after patch: {}", d.message);
        diags.push(d);
    }
    // Untouched parts must come back byte-identical.
    let touched: BTreeSet<&String> = modified.iter().chain(&added).chain(&removed).collect();
    for e in pkg.parts().filter(|e| !touched.contains(&e.name)) {
        if reopened.get(&e.name).map(|x| &x.data) != Some(&e.data) {
            return Err(Failure::Diag(
                Diagnostic::error(
                    "patch.untouched_changed",
                    format!("{} changed although no edit touched it", e.name),
                )
                .part(&e.name, None),
                exit::FAILED,
            ));
        }
    }
    let failures = plan::verify(&reopened, &plan, &reports, &ids);
    if !failures.is_empty() {
        let ds = failures
            .iter()
            .map(|(id, m)| {
                Diagnostic::error("plan.verify_failed", format!("{id}: {m}"))
                    .id(id.clone())
                    .repair("the edit did not have the effect the plan expected; nothing was written", "plan")
            })
            .collect();
        return rejected(json!({ "file": file, "written": false, "edits": data["edits"].clone() }), ds);
    }
    let (d, _) = pkgdiff::diff(&pkg, &reopened, &ids);
    data["changes"] = json!({ "modified": modified, "added": added, "removed": removed });
    data["diff"] = d;
    data["sha256_after"] = json!(super::digest(&bytes));
    let mut risks = Vec::new();
    for p in modified.iter().chain(&added) {
        if p.starts_with("word/")
            && let Ok(t) = reopened.text(p)
            && (t.contains("fldChar") || t.contains("fldSimple"))
        {
            risks.push(json!({ "part": p, "risk": "fields",
                "note": "field results are cached; Word recomputes them when fields are updated" }));
        }
    }
    for r in &reports {
        for n in &r.note {
            risks.push(json!({ "edit": r.id, "risk": "copy_on_write", "note": n }));
        }
    }
    data["risks"] = json!(risks);
    let stale = stale_outputs(Path::new(&file));
    data["artifacts"] =
        json!({ "docx_updated": !dry, "pdf_updated": false, "source_updated": false, "stale": stale });
    diags.push(
        Diagnostic::info(
            "patch.docx_only",
            "this patch changes the DOCX only; the PDF and the Markdown source are not updated",
        )
        .repair("to change both outputs, edit the source or a project override and rebuild", "project"),
    );
    if dry {
        data["status"] = json!("ready");
        return Ok(Envelope::new("patch", data, diags));
    }
    let out = output.unwrap_or_default();
    let same = std::fs::canonicalize(&out).ok().is_some_and(|o| std::fs::canonicalize(&file).ok() == Some(o));
    if (out.exists() || same) && !a.flag("force") {
        return Err(Failure::Diag(
            Diagnostic::error("output.exists", format!("{} exists", out.display()))
                .repair("choose another -o path, or pass --force to replace it", "command"),
            exit::FAILED,
        ));
    }
    publish(&out, &bytes, a.flag("force"))?;
    data["written"] = json!(true);
    data["status"] = json!("written");
    data["output"] = json!(out.display().to_string());
    Ok(Envelope::new("patch", data, diags))
}

/// Write to a temporary file beside `out`, then rename it into place.
pub(crate) fn publish(out: &Path, bytes: &[u8], replace: bool) -> Result<(), Failure> {
    let fail = |m: String| Failure::Diag(Diagnostic::error("output.write", m), exit::FAILED);
    let dir = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut tmp = tempfile::Builder::new()
        .prefix(".mdpack-patch")
        .tempfile_in(dir)
        .map_err(|e| fail(format!("{}: {e}", dir.display())))?;
    std::io::Write::write_all(&mut tmp, bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|e| fail(e.to_string()))?;
    let done = if replace { tmp.persist(out).map(drop) } else { tmp.persist_noclobber(out).map(drop) };
    done.map_err(|e| fail(format!("{}: {}", out.display(), e.error)))
}

pub fn diff(a: &Args) -> Res {
    a.known(&["json", "compact", "severity", "code", "limit", "offset"])?;
    let [x, y] = a.positional.as_slice() else {
        return Err(Failure::Usage("diff takes two DOCX files".into()));
    };
    let (pa, ids) = open(x)?;
    let (pb, _) = open(y)?;
    let (mut d, _) = pkgdiff::diff(&pa, &pb, &ids);
    d["files"] = json!([x, y]);
    Ok(Envelope::new("diff", d, Vec::new()))
}

pub fn validate(a: &Args) -> Res {
    a.known(&["json", "compact", "severity", "code", "limit", "offset"])?;
    let file = a.one("DOCX file")?.to_owned();
    let (pkg, _) = open(&file)?;
    let diags = pkgvalidate::validate(&pkg);
    let data = json!({
        "file": file,
        "sha256": pkg.sha256,
        "parts": pkg.parts().filter(|e| !e.name.ends_with('/')).count(),
        "signed": pkg.signed,
        "checks": pkgvalidate::CHECKS,
        "not_checked": ["full ECMA-376 schema validation", "page layout"],
    });
    Ok(Envelope::new("validate", data, diags))
}
