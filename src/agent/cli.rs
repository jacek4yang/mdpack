//! The agent commands: every one prints a single JSON envelope with `--json`,
//! never prompts, and exits with the codes in [`super::exit`].

use std::ffi::OsString;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Value, json};

use super::{Diagnostic, Envelope, Severity, exit};
use crate::build;
use crate::project::{self, Mode};

/// Options every agent command accepts.
#[derive(Debug, Default)]
pub struct Common {
    pub json: bool,
    pub compact: bool,
    /// Keep only diagnostics at or above this severity.
    pub min_severity: Option<Severity>,
    /// Keep only diagnostics whose code starts with one of these.
    pub codes: Vec<String>,
    pub limit: Option<usize>,
    pub offset: usize,
}

/// Parsed command line: positional values and `--name value` options.
#[derive(Debug, Default)]
pub struct Args {
    pub positional: Vec<String>,
    pub options: Vec<(String, Option<String>)>,
    pub common: Common,
}

/// Options that take a value.
const VALUED: &[&str] = &[
    "font-dir",
    "emit",
    "out-dir",
    "mode",
    "template",
    "id",
    "pages",
    "selector",
    "plan",
    "output",
    "o",
    "scale",
    "format",
    "part",
    "severity",
    "code",
    "limit",
    "offset",
    "name",
    "cues",
    "video",
    "evidence",
    "lang",
    "expect-label",
    "expect-edge",
    "as",
    "schema",
    "fields",
    "budget",
    "kind",
    "within",
    "page-size",
    "cursor",
];

impl Args {
    fn parse(args: Vec<OsString>) -> Result<Self, String> {
        let mut out = Self::default();
        let mut it =
            args.into_iter().map(|a| a.into_string().map_err(|_| "arguments must be UTF-8".to_owned()));
        let mut rest_positional = false;
        while let Some(a) = it.next() {
            let a = a?;
            if rest_positional || a == "-" || !a.starts_with('-') {
                out.positional.push(a);
                continue;
            }
            if a == "--" {
                rest_positional = true;
                continue;
            }
            let body = a.trim_start_matches('-');
            let (name, inline) = match body.split_once('=') {
                Some((n, v)) => (n.to_owned(), Some(v.to_owned())),
                None => (body.to_owned(), None),
            };
            let value = if inline.is_some() {
                inline
            } else if VALUED.contains(&name.as_str()) {
                Some(it.next().ok_or_else(|| format!("--{name} needs a value"))??)
            } else {
                None
            };
            match name.as_str() {
                "json" => out.common.json = true,
                "compact" => out.common.compact = true,
                "severity" => {
                    out.common.min_severity = Some(match value.as_deref() {
                        Some("error") => Severity::Error,
                        Some("warning") => Severity::Warning,
                        Some("unverified") => Severity::Unverified,
                        Some("review") => Severity::Review,
                        Some("info") => Severity::Info,
                        other => {
                            return Err(format!(
                                "--severity {other:?}: use error, warning, unverified, review or info"
                            ));
                        }
                    })
                }
                "code" => out.common.codes.extend(value.unwrap_or_default().split(',').map(str::to_owned)),
                "limit" => {
                    out.common.limit =
                        Some(value.unwrap_or_default().parse().map_err(|_| "--limit needs a number")?)
                }
                "offset" => {
                    out.common.offset =
                        value.unwrap_or_default().parse().map_err(|_| "--offset needs a number")?
                }
                _ => out.options.push((name, value)),
            }
        }
        Ok(out)
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.options.iter().rev().find(|(n, _)| n == name).and_then(|(_, v)| v.as_deref())
    }

    /// Every value of an option that may be repeated.
    pub fn all(&self, name: &str) -> Vec<&str> {
        self.options.iter().filter(|(n, _)| n == name).filter_map(|(_, v)| v.as_deref()).collect()
    }

    pub fn flag(&self, name: &str) -> bool {
        self.options.iter().any(|(n, _)| n == name)
    }

    pub(crate) fn known(&self, allowed: &[&str]) -> Result<(), String> {
        for (n, _) in &self.options {
            if !allowed.contains(&n.as_str()) && !matches!(n.as_str(), "h" | "help") {
                return Err(format!("unknown option --{n}"));
            }
        }
        Ok(())
    }

    pub(crate) fn one(&self, what: &str) -> Result<&str, String> {
        match self.positional.as_slice() {
            [one] => Ok(one),
            [] => Err(format!("missing {what}")),
            _ => Err(format!("expected one {what}, got {}", self.positional.len())),
        }
    }
}

pub const COMMANDS: &[(&str, &str)] = &[
    ("capabilities", "what this build of mdpack can do, as JSON"),
    ("schema", "print a JSON schema: schema patch --json"),
    ("init", "start a project from a template: init --template ID DIR"),
    ("check", "check a project without writing outputs: check DIR"),
    ("build", "write DOCX and PDF from a project: build DIR --emit docx,pdf"),
    ("preview", "render PDF pages to PNG: preview DIR --pages 1,2"),
    ("explain", "where a value comes from: explain DIR --id ID"),
    ("query", "find nodes in a DOCX: query FILE.docx --selector SEL"),
    ("patch", "apply a patch plan to a DOCX: patch FILE.docx --plan PLAN.json"),
    ("diff", "compare two DOCX packages: diff A.docx B.docx"),
    ("validate", "check a DOCX package: validate FILE.docx"),
    ("diagram", "draw one diagram and measure it: diagram - --lang mermaid -o out.svg"),
    ("course", "course submission checks: course check DIR"),
];

/// Options of each command, shown by `--help`.
const OPTIONS: &[(&str, &str)] = &[
    ("capabilities", "Takes no options.\n\n"),
    (
        "schema",
        "Arguments:\n    NAME              patch | result | project | template | ...; --list names them all\n\n",
    ),
    (
        "init",
        "Options:\n    --template ID     report | xidian-cyber-survey | xidian-graduate\n    --force           write into a directory that is not empty (never overwrites a file)\n\n",
    ),
    (
        "check",
        "Arguments:\n    DIR               project directory with mdpack.toml (default .)\nOptions:\n    --final | --draft | --mode final|draft   final turns placeholders into errors\n    --no-layout       skip the PDF layout pass (faster, fewer checks)\n    --embed-fonts     check editable DOCX font availability\n    --font-dir PATH   additional font directory or ZIP (repeatable)\n    --out-dir DIR     where build outputs would go (default DIR/out)\n\n",
    ),
    (
        "build",
        "Arguments:\n    DIR               project directory with mdpack.toml (default .)\nOptions:\n    --emit docx,pdf   formats to write (default both)\n    --embed-fonts | --no-embed-fonts   embed editable DOCX fonts or override font.embed\n    --font-dir PATH   additional font directory or ZIP (repeatable)\n    --final | --draft | --mode final|draft\n    --out-dir DIR     default DIR/out; a placement map and build.json go to OUT/.mdpack\n\n",
    ),
    (
        "preview",
        "Arguments:\n    DIR               project directory\nOptions:\n    --pages 1,3-4     pages to render (default 1)\n    --scale N         pixels per point (default 2)\n    --out-dir DIR     where PNGs and placement.json go\n\n",
    ),
    (
        "explain",
        "Arguments:\n    DIR               project directory\nOptions:\n    --id ID           semantic id, e.g. cover.core_paper.title; shows field, style and inherited values\n\n",
    ),
    (
        "query",
        "Arguments:\n    FILE.docx\nOptions:\n    --selector SEL    key=value pairs joined by ';', JSON, or an xpath starting with /\n                      keys: part, xpath, role, id, label, bookmark, style, text, text~, text^, text$,\n                      heading, under, table, cell, section; e.g. \"role=cover.core_paper.title\"\n    --explain         add inherited and direct formatting of each match\n    --xml             add the matched XML\n    --parts           list package parts instead\n    --part NAME       limit to one part (default the main document)\n\n",
    ),
    (
        "patch",
        "Arguments:\n    FILE.docx\nOptions:\n    --plan PLAN.json  patch plan (schema mdpack.patch/1); - reads stdin\n    --dry-run         check and show the diff, write nothing\n    -o, --output OUT  write the patched copy here (atomic, never in place)\n    --force           replace OUT if it exists\n\n",
    ),
    ("diff", "Arguments:\n    A.docx B.docx     parts added, removed and changed, with changed elements\n\n"),
    ("validate", "Arguments:\n    FILE.docx         package, relationships, XML, ids and fields\n\n"),
    (
        "diagram",
        "Arguments:\n    FILE | -          diagram source; - reads stdin\nOptions:\n    --lang mermaid|flow|sequence|svg   default from the extension, else mermaid\n    -o, --output PATH write the drawing (no clobber without --force)\n    --format svg|png\n    --expect-label T  fail unless a drawn label reads T (repeatable)\n    --expect-edge A->B  fail unless an edge joins A and B (repeatable)\n\n",
    ),
    (
        "course",
        "Usage:\n    course check DIR                 sections, counts by scope, evidence, cover and recording\n    course check --cues CUES.toml    timing of a recording plan alone\n    course check --video FILE.mp4    duration, size and tracks of a recording\nOptions:\n    --max-seconds N   recording limit (default 180)\n    --final | --draft | --mode final|draft\n\n",
    ),
];

pub fn is_agent_command(name: &str) -> bool {
    COMMANDS.iter().any(|(n, _)| *n == name)
}

/// Runs an agent command and returns the process exit code.
pub fn run(name: &str, raw: Vec<OsString>) -> ExitCode {
    let args = match Args::parse(raw) {
        Ok(a) => a,
        Err(m) => {
            return finish(
                Envelope::failure(name, "usage", &m, exit::USAGE),
                &Common { json: true, ..Default::default() },
            );
        }
    };
    if args.flag("help") || args.flag("h") {
        super::say(&help(name));
        return ExitCode::SUCCESS;
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dispatch(name, &args)));
    let envelope = match result {
        Ok(Ok(e)) => e,
        Ok(Err(Failure::Usage(m))) => Envelope::failure(name, "usage", &m, exit::USAGE),
        Ok(Err(Failure::Diag(d, code))) => {
            let mut e = Envelope::new(name, Value::Null, vec![d]);
            e = e.with_exit(code);
            e
        }
        Err(_) => Envelope::failure(
            name,
            "internal.panic",
            "mdpack stopped on an internal error; nothing was published",
            exit::FAILED,
        ),
    };
    finish(envelope, &args.common)
}

fn help(name: &str) -> String {
    let line = COMMANDS.iter().find(|(n, _)| *n == name).map_or("", |(_, d)| d);
    let own = OPTIONS.iter().find(|(n, _)| *n == name).map_or("", |(_, o)| o);
    format!(
        "mdpack {name}: {line}\n\n{own}Common options:\n    --json            print one JSON result (schema mdpack.result/1) on stdout\n    --compact         single-line JSON\n    --severity LEVEL  keep diagnostics at or above error|warning|unverified|review|info\n    --code PREFIX     keep diagnostics whose code starts with PREFIX (comma list)\n    --limit N --offset N   page through diagnostics\n\nSee `mdpack capabilities --json` and docs/agent-quickstart.md.\nEXIT STATUS: 0 ok, 1 failed or errors found, 2 wrong usage, 4 patch plan rejected"
    )
}

#[derive(Debug)]
pub enum Failure {
    Usage(String),
    Diag(Diagnostic, u8),
}

impl From<String> for Failure {
    fn from(m: String) -> Self {
        Self::Usage(m)
    }
}

impl From<Diagnostic> for Failure {
    fn from(d: Diagnostic) -> Self {
        Self::Diag(d, exit::FAILED)
    }
}

type Res = Result<Envelope, Failure>;

fn finish(mut e: Envelope, common: &Common) -> ExitCode {
    filter(&mut e, common);
    if common.json {
        e.print(common.compact);
    } else {
        human(&e);
    }
    ExitCode::from(e.exit_code)
}

/// Filters and pages the diagnostics; the tally keeps the full counts.
fn filter(e: &mut Envelope, c: &Common) {
    let total = e.diagnostics.len();
    let mut kept: Vec<Diagnostic> = e
        .diagnostics
        .drain(..)
        .filter(|d| c.min_severity.is_none_or(|m| rank(d.severity) >= rank(m)))
        .filter(|d| c.codes.is_empty() || c.codes.iter().any(|p| d.code.starts_with(p.as_str())))
        .collect();
    let matched = kept.len();
    kept = kept.into_iter().skip(c.offset).take(c.limit.unwrap_or(usize::MAX)).collect();
    if (matched != total || c.offset > 0 || c.limit.is_some())
        && let Value::Object(m) = &mut e.data
    {
        m.insert(
            "diagnostics_page".into(),
            json!({"total": total, "matched": matched, "offset": c.offset, "returned": kept.len(),
                       "next_offset": (c.offset + kept.len() < matched).then_some(c.offset + kept.len())}),
        );
    }
    e.diagnostics = kept;
}

fn rank(s: Severity) -> u8 {
    match s {
        Severity::Info => 0,
        Severity::Review => 1,
        Severity::Unverified => 2,
        Severity::Warning => 3,
        Severity::Error => 4,
    }
}

fn human(e: &Envelope) {
    let t = &e.tally;
    let state = if e.ok { "ok" } else { "failed" };
    super::say(&format!(
        "mdpack {}: {state} ({} errors, {} warnings, {} unverified, {} for review)",
        e.command, t.errors, t.warnings, t.unverified, t.review
    ));
    for d in &e.diagnostics {
        let sev = format!("{:?}", d.severity).to_lowercase();
        let place = match (&d.source, d.page) {
            (Some(s), _) => format!(" [{}{}]", s.file, s.line.map(|l| format!(":{l}")).unwrap_or_default()),
            (None, Some(p)) => format!(" [page {p}]"),
            _ => String::new(),
        };
        super::say(&format!("  {sev:<10} {}{place}: {}", d.code, d.message));
        if let Some(r) = &d.repair
            && !r.description.is_empty()
        {
            super::say(&format!("             fix: {}", r.description));
        }
    }
    if let Some(outs) = e.data.get("outputs").and_then(Value::as_array) {
        for o in outs {
            if let Some(p) = o.get("path").and_then(Value::as_str) {
                super::say(&format!("  wrote {p}"));
            }
        }
    }
}

fn dispatch(name: &str, a: &Args) -> Res {
    match name {
        "capabilities" => {
            a.known(&[])?;
            Ok(Envelope::new("capabilities", super::capabilities::report(), vec![]))
        }
        "schema" => schema(a),
        "init" => init(a),
        "check" => check(a),
        "build" => build_cmd(a),
        "preview" => preview(a),
        "explain" => explain(a),
        "query" => crate::ooxml::agent::query(a),
        "patch" => crate::ooxml::agent::patch(a),
        "diff" => crate::ooxml::agent::diff(a),
        "validate" => crate::ooxml::agent::validate(a),
        "diagram" => crate::diagram::agent::run(a),
        "course" => crate::course::run(a),
        _ => Err(Failure::Usage(format!("unknown command {name}"))),
    }
}

fn schema(a: &Args) -> Res {
    a.known(&["list"])?;
    if a.positional.is_empty() || a.flag("list") {
        let list: Vec<Value> = super::schema::SCHEMAS
            .iter()
            .map(|(n, v, d)| json!({"name": n, "version": v, "id": format!("mdpack.{n}/{v}"), "about": d}))
            .collect();
        return Ok(Envelope::new("schema", json!({"schemas": list}), vec![]));
    }
    let name = a.one("schema name")?;
    match super::schema::get(name) {
        Some(s) => Ok(Envelope::new("schema", s, vec![])),
        None => Err(Failure::Usage(format!(
            "no schema {name:?}; known: {}",
            super::schema::SCHEMAS.iter().map(|(n, _, _)| *n).collect::<Vec<_>>().join(", ")
        ))),
    }
}

fn init(a: &Args) -> Res {
    a.known(&["template", "force"])?;
    let dir = PathBuf::from(a.one("project directory")?);
    let template = a.get("template").unwrap_or("report");
    let written = project::init(template, &dir, a.flag("force"))?;
    let next = vec![
        format!("mdpack check {} --json", shell_word(&dir)),
        format!("mdpack build {} --emit docx,pdf --json", shell_word(&dir)),
    ];
    Ok(Envelope::new(
        "init",
        json!({"project": dir.display().to_string(), "template": template, "files": written, "next": next}),
        vec![
            Diagnostic::info(
                "init.placeholders",
                "the scaffold contains [[TODO: ...]] placeholders; a final build refuses them",
            )
            .repair(
                "Replace each placeholder; `mdpack check DIR --json` lists them with file and line.",
                "source",
            ),
        ],
    ))
}

fn shell_word(p: &Path) -> String {
    let s = p.display().to_string();
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)) {
        s
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn mode(a: &Args) -> Result<Option<Mode>, Failure> {
    match a.get("mode") {
        None if a.flag("final") => Ok(Some(Mode::Final)),
        None if a.flag("draft") => Ok(Some(Mode::Draft)),
        None => Ok(None),
        Some("final") => Ok(Some(Mode::Final)),
        Some("draft") => Ok(Some(Mode::Draft)),
        Some(o) => Err(Failure::Usage(format!("--mode {o:?}: use draft or final"))),
    }
}

fn project_dir(a: &Args) -> Result<PathBuf, Failure> {
    let d = PathBuf::from(a.positional.first().map_or(".", String::as_str));
    if a.positional.len() > 1 {
        return Err(Failure::Usage("expected one project directory".into()));
    }
    Ok(d)
}

fn check(a: &Args) -> Res {
    a.known(&["mode", "final", "draft", "out-dir", "no-layout", "embed-fonts", "font-dir"])?;
    let dir = project_dir(a)?;
    let prep = build::prepare(&dir, mode(a)?)?;
    let mut diagnostics = prep.diagnostics.clone();
    let mut data = json!({
        "project": dir.display().to_string(),
        "mode": prep.mode,
        "template": prep.project.template.as_ref().map(|t| json!({"id": t.info.id, "version": t.info.version})),
        "files": prep.project.parts.iter().map(|p| json!({"file": p.file, "lines": p.lines})).collect::<Vec<_>>(),
        "references": prep.resolved.references.len(),
        "citations": prep.resolved.citations.len(),
    });
    let mut cfg = prep.config();
    cfg.font.embed |= a.flag("embed-fonts");
    cfg.font.paths.splice(..0, a.all("font-dir").into_iter().map(PathBuf::from));
    if cfg.font.embed {
        match crate::docx::fonts::resolve(&cfg.font) {
            Ok(fonts) => {
                data["docx_fonts"] = json!(
                    fonts
                        .iter()
                        .map(|f| json!({
                            "family":f.family, "style": f.style, "bytes":f.bytes.len()
                        }))
                        .collect::<Vec<_>>()
                )
            }
            Err(e) => diagnostics.push(Diagnostic::error("font.embed", e.to_string())),
        }
    }
    #[allow(unused_mut)]
    let mut placement: Option<Value> = None;
    #[cfg(feature = "pdf")]
    if !a.flag("no-layout") {
        match crate::pdf::render(&prep, &cfg) {
            Ok(r) => {
                data["layout"] = json!({"pages": r.pages, "measured_by": crate::pdf::ENGINE});
                diagnostics.extend(r.diagnostics);
                placement = Some(r.placement);
            }
            Err(d) => diagnostics.push(d),
        }
    }
    if let Some(course) = crate::course::project_checks_with(&prep, placement.as_ref()) {
        data["course"] = course.0;
        diagnostics.extend(course.1);
    }
    let out_dir = a.get("out-dir").map_or_else(|| dir.join("out"), PathBuf::from);
    diagnostics.extend(build::staleness(&dir, &out_dir));
    let mut e = Envelope::new("check", data, diagnostics);
    // A draft check fails only on errors that a draft build would also refuse.
    if prep.mode == Mode::Draft && e.tally.errors > 0 {
        e = e.with_exit(exit::FAILED);
    }
    Ok(e)
}

fn build_cmd(a: &Args) -> Res {
    a.known(&["emit", "out-dir", "mode", "final", "draft", "embed-fonts", "no-embed-fonts", "font-dir"])?;
    let dir = project_dir(a)?;
    let mut options =
        build::Options { out_dir: a.get("out-dir").map(PathBuf::from), mode: mode(a)?, ..Default::default() };
    options.embed_fonts = match (a.flag("embed-fonts"), a.flag("no-embed-fonts")) {
        (true, true) => return Err(Failure::Usage("choose one font embedding mode".into())),
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    };
    options.font_dirs = a.all("font-dir").into_iter().map(PathBuf::from).collect();
    if let Some(e) = a.get("emit") {
        options.emit = e
            .split(',')
            .map(|f| {
                build::Format::parse(f)
                    .ok_or_else(|| Failure::Usage(format!("--emit {f:?}: use docx, pdf or docx,pdf")))
            })
            .collect::<Result<_, _>>()?;
        options.emit.dedup();
    }
    let (data, diagnostics, ok) = build::build(&dir, &options)?;
    let e = Envelope::new("build", data, diagnostics);
    Ok(if ok { e } else { e.with_exit(exit::FAILED) })
}

#[cfg(feature = "pdf")]
fn pages_arg(a: &Args) -> Result<Vec<usize>, Failure> {
    let Some(p) = a.get("pages") else { return Ok(vec![]) };
    let mut out = Vec::new();
    for part in p.split(',') {
        let part = part.trim();
        if let Some((x, y)) = part.split_once('-') {
            let (x, y): (usize, usize) = (
                x.parse().map_err(|_| Failure::Usage(format!("--pages {part:?}")))?,
                y.parse().map_err(|_| Failure::Usage(format!("--pages {part:?}")))?,
            );
            if x == 0 || y < x || y - x > 500 {
                return Err(Failure::Usage(format!("--pages {part:?}")));
            }
            out.extend(x..=y);
        } else {
            let n: usize =
                part.parse().map_err(|_| Failure::Usage(format!("--pages {part:?}: write 1,2 or 3-5")))?;
            if n == 0 {
                return Err(Failure::Usage("pages count from 1".into()));
            }
            out.push(n);
        }
    }
    Ok(out)
}

#[cfg(feature = "pdf")]
fn preview(a: &Args) -> Res {
    a.known(&["pages", "out-dir", "scale", "mode", "final", "draft"])?;
    let dir = project_dir(a)?;
    let pages = pages_arg(a)?;
    let scale: f32 = a
        .get("scale")
        .map_or(Ok(2.0), str::parse)
        .map_err(|_| Failure::Usage("--scale needs a number".into()))?;
    if !(0.25..=8.0).contains(&scale) {
        return Err(Failure::Usage("--scale must be between 0.25 and 8 pixels per point".into()));
    }
    let prep = build::prepare(&dir, mode(a)?)?;
    let cfg = prep.config();
    let r = crate::pdf::render(&prep, &cfg)?;
    let out_dir = a
        .get("out-dir")
        .map_or_else(|| dir.join("out").join(build::SIDECAR_DIR).join("proof"), PathBuf::from);
    let images = crate::pdf::previews(&r.document, &pages, scale, &out_dir, &prep.project.output_name())?;
    let map = out_dir.join("placement.json");
    std::fs::write(&map, serde_json::to_vec_pretty(&r.placement).unwrap_or_default())
        .map_err(|e| Diagnostic::error("preview.write", e.to_string()))?;
    let mut diagnostics = prep.diagnostics.clone();
    diagnostics.extend(r.diagnostics);
    Ok(Envelope::new(
        "preview",
        json!({
            "pages": r.pages,
            "images": images,
            "placement": map.display().to_string(),
            "label": "engine preview: the same layout the PDF uses, rendered by typst-render; not an independent rasterization of the PDF bytes",
            "submission": false,
        }),
        diagnostics,
    ))
}

#[cfg(not(feature = "pdf"))]
fn preview(_: &Args) -> Res {
    Err(Failure::Diag(
        Diagnostic::error("pdf.not_built", "this mdpack was built without the pdf feature"),
        exit::FAILED,
    ))
}

/// Where a semantic id's value comes from: template style chain, project
/// value, Word bookmark, and its place on the PDF page when a build exists.
fn explain(a: &Args) -> Res {
    a.known(&["id", "out-dir"])?;
    let dir = project_dir(a)?;
    let id = a
        .get("id")
        .ok_or_else(|| Failure::Usage("--id is required, e.g. --id cover.core_paper.title".into()))?;
    let prep = build::prepare(&dir, None)?;
    let cfg = prep.config();
    let mut matches = Vec::new();
    if let Some(t) = &prep.project.template {
        for c in prep.components() {
            for n in &c.nodes {
                let crate::template::expand::Node::Para { id: nid, role, style, runs } = n else { continue };
                if !(nid == id || nid.starts_with(&format!("{id}."))) {
                    continue;
                }
                let (resolved, chain) = t.resolved_style(style).unwrap_or_default();
                let body = f64::from(cfg.size.body.0);
                let size = resolved.size.map_or(body, |l| l.pt(body));
                let len = |l: Option<crate::template::length::Length>| {
                    l.map(|l| {
                        let pt = l.pt(size);
                        json!({"raw": String::from(l), "pt": round2(pt), "mm": round2(pt * 25.4 / 72.0), "twips": (pt * 20.0).round()})
                    })
                };
                // Which link of the chain sets each value.
                let mut set_by = serde_json::Map::new();
                for s in chain.iter().rev() {
                    if let Some(st) = t.spec.styles.get(s) {
                        for (k, v) in style_fields(st) {
                            if v {
                                set_by.insert(k.into(), json!(s));
                            }
                        }
                    }
                }
                let text: String = runs.iter().map(|r| r.text.as_str()).collect();
                matches.push(json!({
                    "id": nid,
                    "component": c.component,
                    "role": role,
                    "text_chars": text.chars().count(),
                    "style": {
                        "name": style,
                        "word_style_id": crate::template::word::style_id(t, style),
                        "chain": chain,
                        "set_by": set_by,
                        "font": resolved.font.clone().unwrap_or_else(|| "body".into()),
                        "font_family_word": crate::template::word::family(resolved.font.as_deref().unwrap_or("body"), &cfg),
                        "size": len(resolved.size).unwrap_or(json!({"raw": "inherit", "pt": body})),
                        "bold": resolved.bold.unwrap_or(false),
                        "italic": resolved.italic.unwrap_or(false),
                        "align": resolved.align,
                        "space_before": len(resolved.before),
                        "space_after": len(resolved.after),
                        "line": resolved.line,
                        "first_indent": len(resolved.first_indent),
                        "keep_with_next": resolved.keep_with_next,
                    },
                    "word": {"part": "word/document.xml", "bookmark": crate::template::word::bookmark(nid),
                             "selector": format!("role={role}"), "query": format!("mdpack query OUT.docx --selector 'id={nid}' --json")},
                    "override": {"scope": "project", "how": format!("[template.styles.{style}] in mdpack.toml overrides this style for this project only")},
                }));
            }
        }
    }
    // Block ids (b12) and cross-reference names from the last build.
    let out_dir = a.get("out-dir").map_or_else(|| dir.join("out"), PathBuf::from);
    let side: Option<Value> = std::fs::read(out_dir.join(build::SIDECAR_DIR).join(build::SIDECAR))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok());
    let placement: Option<Value> = std::fs::read(
        out_dir.join(build::SIDECAR_DIR).join(format!("{}.placement.json", prep.project.output_name())),
    )
    .ok()
    .and_then(|b| serde_json::from_slice(&b).ok());
    if let Some(p) = &placement {
        for m in matches.iter_mut() {
            let nid = m["id"].as_str().unwrap_or_default().to_owned();
            if let Some(el) =
                p["elements"].as_array().and_then(|els| els.iter().find(|e| e["id"] == nid.as_str()))
            {
                m["pdf"] = json!({"placed": el["placed"], "measured_by": p["engine"]});
            }
        }
        if let Some(el) = p["elements"].as_array().and_then(|els| els.iter().find(|e| e["id"] == id)) {
            matches.push(json!({"id": id, "kind": el["kind"], "file": el["file"], "line": el["line"], "pdf": {"placed": el["placed"]}}));
        }
    }
    if let Some(t) = prep.resolved.targets.get(id) {
        matches.push(json!({"id": id, "target": t}));
    }
    let mut diagnostics = Vec::new();
    if matches.is_empty() {
        diagnostics.push(
            Diagnostic::error("explain.not_found", format!("nothing has the id {id:?}"))
                .repair("Ids come from the template (cover.core_paper.title), the build sidecar (b12) or labels (fig:arch).", "none"),
        );
    }
    if placement.is_none() {
        diagnostics.push(
            Diagnostic::unverified("explain.no_build", "no build yet: page positions are not known")
                .repair("Run mdpack build first.", "build"),
        );
    }
    let stale = side.is_some() && !build::staleness(&dir, &out_dir).is_empty();
    Ok(Envelope::new("explain", json!({"id": id, "matches": matches, "build_is_stale": stale}), diagnostics))
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn style_fields(s: &crate::template::Style) -> [(&'static str, bool); 12] {
    [
        ("font", s.font.is_some()),
        ("latin_font", s.latin_font.is_some()),
        ("size", s.size.is_some()),
        ("bold", s.bold.is_some()),
        ("italic", s.italic.is_some()),
        ("align", s.align.is_some()),
        ("space_before", s.before.is_some()),
        ("space_after", s.after.is_some()),
        ("line", s.line.is_some()),
        ("first_indent", s.first_indent.is_some()),
        ("keep_with_next", s.keep_with_next.is_some()),
        ("page_break_before", s.page_break_before.is_some()),
    ]
}

/// Reads a plan: a path, or `-` for stdin.
pub fn read_input(arg: &str) -> Result<Vec<u8>, Failure> {
    if arg == "-" {
        let mut b = Vec::new();
        std::io::stdin()
            .take(16 << 20)
            .read_to_end(&mut b)
            .map_err(|e| Diagnostic::error("input.read", format!("stdin: {e}")))?;
        Ok(b)
    } else {
        std::fs::read(arg)
            .map_err(|e| Failure::Diag(Diagnostic::error("input.read", format!("{arg}: {e}")), exit::FAILED))
    }
}
