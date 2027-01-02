//! `mdpack capabilities --json`: what this build can do, so an agent can plan
//! without trying commands. Everything here is read from the code that does
//! the work (command table, schema list, property catalogue, validator checks,
//! built-in templates), not written by hand twice.

use std::path::Path;

use serde_json::{Value, json};

use super::cli::COMMANDS;
use super::exit;

/// Diagram families drawn in-process, and whether the report names edge ends.
const DIAGRAM_FAMILIES: &[(&str, bool)] = &[
    ("flowchart", true),
    ("sequence", true),
    ("architecture", true),
    ("class", false),
    ("state", false),
    ("er", false),
    ("gantt", false),
    ("pie", false),
    ("mindmap", false),
    ("timeline", false),
    ("gitgraph", false),
    ("journey", false),
    ("kanban", false),
    ("quadrant", false),
    ("requirement", false),
    ("sankey", false),
    ("xychart", false),
    ("block", false),
    ("c4", false),
    ("packet", false),
];

pub fn report() -> Value {
    let pdf = cfg!(feature = "pdf");
    let diagrams = cfg!(feature = "diagrams");
    let templates: Vec<Value> = crate::template::BUILTINS
        .iter()
        .map(|b| match crate::template::load(b.id, Path::new(".")) {
            Ok(t) => json!({
                "id": t.info.id,
                "version": t.info.version,
                "kind": t.info.kind,
                "title": t.info.title,
                "extends": t.info.extends,
                "provenance": t.info.provenance,
                "unverified": t.info.unverified,
                "certified": false,
            }),
            Err(e) => json!({ "id": b.id, "error": e }),
        })
        .collect();
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "features": {
            "pdf": pdf,
            "diagrams": diagrams,
            "svg": cfg!(feature = "svg"),
            "network": false,
            "template_code": false,
            "helper_executables": false,
        },
        "commands": COMMANDS.iter().map(|(n, h)| json!({ "name": n, "help": h })).collect::<Vec<_>>(),
        "legacy_commands": ["pack", "docx", "unpack", "strip", "inspect"],
        "json": {
            "envelope": "mdpack.result/1",
            "stdout": "exactly one JSON document, also on failure",
            "prompts": false,
            "exit_codes": {
                "ok": exit::OK, "failed": exit::FAILED, "usage": exit::USAGE,
                "partial": exit::PARTIAL, "rejected": exit::REJECTED,
            },
            "severities": ["error", "warning", "unverified", "review", "info"],
            "pagination": ["--limit", "--offset"],
            "filters": ["--severity", "--code"],
        },
        "schemas": super::schema::SCHEMAS.iter().map(|(n, v, h)| json!({
            "name": n, "id": format!("mdpack.{n}/{v}"), "help": h,
        })).collect::<Vec<_>>(),
        "formats": {
            "input": ["markdown (CommonMark + GFM, Typora extensions)", "mdpack project (mdpack.toml)", "docx (recovery, query, patch)", "bibtex"],
            "output": {
                "docx": true,
                "docx_font_embedding": true,
                "pdf": pdf,
                "png_preview": pdf,
                "placement_map": pdf,
                "diagram_svg": diagrams,
                "diagram_png": diagrams,
                "package_zip": true,
            },
        },
        "renderer": {
            "pdf": pdf_engine(),
            "diagrams": if diagrams { json!("merman 0.13.1 (in-process)") } else { Value::Null },
            "svg": if cfg!(feature = "svg") { json!("resvg (in-process)") } else { Value::Null },
            "math": "LaTeX subset to OMML (DOCX) and Typst (PDF), in-process",
            "placement": if pdf { json!({ "units": "pt", "origin": "top-left", "measured": true }) } else { Value::Null },
        },
        "diagrams": {
            "languages": ["mermaid", "flow", "sequence"],
            "families": DIAGRAM_FAMILIES.iter().map(|(f, named)| json!({ "family": f, "edges_named": named })).collect::<Vec<_>>(),
            "report": ["nodes", "edges", "labels", "bbox (px)", "clipped text", "text outside the canvas"],
            "assertions": ["--expect-label", "--expect-edge FROM->TO"],
            "max_source_bytes": 64 * 1024,
        },
        "templates": templates,
        "edit": {
            "scope": "existing DOCX packages; untouched parts are copied byte for byte",
            "transactional": true,
            "dry_run": true,
            "base_digest": "sha256",
            "ops": ["set", "unset", "replace_text", "set_text", "set_attr", "remove_attr", "insert", "replace", "remove", "move", "clone", "add_part", "replace_part", "remove_part", "add_rel", "remove_rel"],
            "selectors": "namespace-aware paths, semantic roles (cover.*, heading, caption ...), ids and text matches",
            "properties": crate::ooxml::props::PROPS.iter().map(|p| p.name).collect::<Vec<_>>(),
            "checks": ["text", "text_contains", "equals", "absent", "count", "effective.<property>", "direct.<property>"],
            "limits": {
                "zip_entries": crate::ooxml::Limits::default().entries,
                "entry_bytes": crate::ooxml::Limits::default().entry,
                "total_bytes": crate::ooxml::Limits::default().total,
                "compression_ratio": crate::ooxml::Limits::default().ratio,
                "dtd": false,
                "external_relationships_followed": false,
                "macros_kept_active": false,
            },
        },
        "validation": crate::ooxml::validate::CHECKS,
        "course": {
            "profile": "xidian-cyber-survey",
            "checks": ["section roles", "word counts by scope", "core paper evidence (recorded, never inferred)", "cue plan timing", "MP4 duration and resolution", "camera rectangle against placed elements"],
            "never": ["infers acceptance, CCF rank or approval", "certifies authorship", "trims text", "synthesises or uploads video", "submits anything"],
        },
        "limits": [
            "Fonts come from the system or the project; mdpack ships none. A face without bold is set in its regular weight.",
            "PDF placement boxes are measured; DOCX has no page geometry until Word lays it out.",
            "Diagram edge ends are named only for flowchart, sequence and architecture drawings.",
            "Course evidence, originality and video content are left to a person.",
        ],
    })
}

#[cfg(feature = "pdf")]
fn pdf_engine() -> Value {
    json!(crate::pdf::ENGINE)
}

#[cfg(not(feature = "pdf"))]
fn pdf_engine() -> Value {
    Value::Null
}

#[cfg(test)]
mod tests {
    #[test]
    fn report_names_real_things() {
        let r = super::report();
        assert!(r["commands"].as_array().unwrap().iter().any(|c| c["name"] == "patch"));
        assert_eq!(r["templates"].as_array().unwrap().len(), crate::template::BUILTINS.len());
        for t in r["templates"].as_array().unwrap() {
            assert!(t["error"].is_null(), "{t}");
        }
        assert!(r["edit"]["properties"].as_array().unwrap().len() > 30);
    }
}
