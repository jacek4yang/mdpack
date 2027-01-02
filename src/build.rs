//! `mdpack build`: one project, one resolved document, DOCX and PDF from it.
//!
//! The build reads the project, resolves numbers, references and citations,
//! expands the template's front matter and writes each requested output to a
//! temporary file in the output directory, renaming it into place only when
//! it is complete. A sidecar `.mdpack/build.json` records the digests of every
//! input and output and a source map from each Word block to its file and
//! line, so a later command can tell when an output is stale and where a
//! problem in it came from. Proofs and caches live in `.mdpack/` too and are
//! never part of the submission set.

use std::collections::BTreeMap;
use std::fs;
#[cfg(feature = "pdf")]
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};

use crate::agent::{Diagnostic, Severity};
use crate::diag::Diagnostics;
use crate::project::{Mode, Project};
use crate::template::{expand, word};
use crate::{biblio, docx};

pub const SIDECAR_DIR: &str = ".mdpack";
pub const SIDECAR: &str = "build.json";
pub const SIDECAR_SCHEMA: &str = "mdpack.build/1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Docx,
    Pdf,
}

impl Format {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "docx" => Some(Self::Docx),
            "pdf" => Some(Self::Pdf),
            _ => None,
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Pdf => "pdf",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    pub emit: Vec<Format>,
    pub embed_fonts: Option<bool>,
    pub font_dirs: Vec<PathBuf>,
    pub out_dir: Option<PathBuf>,
    /// Overrides `[project].mode`.
    pub mode: Option<Mode>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            emit: vec![Format::Docx, Format::Pdf],
            out_dir: None,
            mode: None,
            embed_fonts: None,
            font_dirs: Vec::new(),
        }
    }
}

/// Everything the writers need, resolved once.
#[derive(Debug)]
pub struct Prepared {
    pub project: Project,
    pub mode: Mode,
    /// Resolved Markdown, bibliography included.
    pub markdown: String,
    /// Assembled-source line of every line of `markdown`; `None` for lines
    /// that came from the bibliography.
    pub lines: Vec<Option<usize>>,
    pub resolved: crate::xref::Resolved,
    pub front: Vec<FrontItem>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug)]
pub enum FrontItem {
    Component(expand::Expanded),
    Toc,
    Body,
}

#[derive(Debug, Clone, Serialize)]
pub struct Output {
    pub format: Format,
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pages: Option<usize>,
}

/// Loads and resolves a project; the diagnostics say what a final build
/// would refuse.
pub fn prepare(dir: &Path, mode: Option<Mode>) -> Result<Prepared, Diagnostic> {
    let mut project = Project::load(dir)?;
    let mode = mode.unwrap_or(project.settings.mode);
    let mut diagnostics = std::mem::take(&mut project.problems);
    let (resolved, problems) = project.resolve();
    diagnostics.extend(problems);

    // Unresolved author placeholders.
    let sev = if mode == Mode::Final { Severity::Error } else { Severity::Warning };
    for o in project.placeholders() {
        diagnostics.push(
            Diagnostic::new("project.placeholder", sev, "placeholder text is still in the source")
                .source(o.file, Some(o.line))
                .repair("Replace the [[TODO: ...]] marker with the final text.", "source"),
        );
    }
    for path in project.value_placeholders() {
        diagnostics.push(
            Diagnostic::new("project.placeholder", sev, format!("{path} is still a placeholder"))
                .id(path.clone())
                .source(crate::project::MANIFEST, None)
                .repair(format!("Set {path} in mdpack.toml."), "project"),
        );
    }
    // Required fields and record bounds.
    if let Some(t) = &project.template {
        for (path, f) in &t.spec.fields {
            let v = project.value(path);
            let empty = match v {
                None => true,
                Some(toml::Value::String(s)) => s.trim().is_empty(),
                Some(toml::Value::Array(a)) => a.is_empty(),
                _ => false,
            };
            if f.required && empty {
                diagnostics.push(
                    Diagnostic::error(
                        "template.required_field",
                        format!("{path} is required by {}", t.info.id),
                    )
                    .id(path.clone())
                    .rule(format!("{}/fields/{path}", t.info.id))
                    .source(crate::project::MANIFEST, None)
                    .repair(format!("Add {path} to mdpack.toml."), "project"),
                );
            }
            if let Some(toml::Value::Array(a)) = v {
                if f.min.is_some_and(|m| a.len() < m) || f.max.is_some_and(|m| a.len() > m) {
                    diagnostics.push(
                        Diagnostic::error("template.record_count", format!("{path} has {} entries", a.len()))
                            .id(path.clone())
                            .expected(format!(
                                "{}..{}",
                                f.min.unwrap_or(0),
                                f.max.map_or("".into(), |m| m.to_string())
                            ))
                            .observed(a.len().to_string()),
                    );
                }
                for (i, rec) in a.iter().enumerate() {
                    for key in &f.record_keys {
                        let missing =
                            rec.get(key).is_none_or(|x| x.as_str().is_some_and(|s| s.trim().is_empty()));
                        if missing {
                            diagnostics.push(
                                Diagnostic::error("template.record_key", format!("{path}[{i}] has no {key}"))
                                    .id(format!("{path}.{i}.{key}"))
                                    .source(crate::project::MANIFEST, None)
                                    .repair(
                                        format!("Add {key} to entry {} of [[{path}]].", i + 1),
                                        "project",
                                    ),
                            );
                        }
                    }
                }
            }
        }
    }

    // Bibliography, only when something is cited.
    let mut markdown = resolved.markdown.clone();
    let mut lines: Vec<Option<usize>> = resolved.lines.iter().map(|&l| Some(l)).collect();
    let cited = resolved.cited_keys();
    if !cited.is_empty() {
        let heading = project
            .template
            .as_ref()
            .map(|t| t.spec.bibliography.heading.clone())
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| if project.zh() { "参考文献".to_owned() } else { "References".to_owned() });
        let bib = biblio::markdown(&cited, &project.references, &heading);
        markdown.push_str("\n\n");
        lines.push(None);
        lines.push(None);
        for _ in bib.split('\n') {
            lines.push(None);
        }
        lines.pop();
        markdown.push_str(&bib);
    }
    if let Some(min) = project.template.as_ref().and_then(|t| t.spec.checks.min_references)
        && cited.len() < min
    {
        diagnostics.push(
            Diagnostic::new("cite.too_few", sev, format!("{} references are cited", cited.len()))
                .expected(format!(">= {min}"))
                .observed(cited.len().to_string())
                .repair("Cite the sources the text relies on with [@key].", "source"),
        );
    }

    // Front matter.
    let mut front = Vec::new();
    match &project.template {
        Some(t) => {
            for item in &t.spec.front {
                match item.as_str() {
                    "toc" => front.push(FrontItem::Toc),
                    "body" => front.push(FrontItem::Body),
                    name => match expand::component(t, name, &project.values) {
                        Ok(Some(e)) => front.push(FrontItem::Component(e)),
                        Ok(None) => {}
                        Err(e) => diagnostics.push(
                            Diagnostic::error("template.expand", e)
                                .id(name.to_owned())
                                .rule(format!("{}/components/{name}", t.info.id)),
                        ),
                    },
                }
            }
        }
        None => front.push(FrontItem::Body),
    }
    Ok(Prepared { project, mode, markdown, lines, resolved, front, diagnostics })
}

impl Prepared {
    pub fn has_errors(&self) -> bool {
        self.diagnostics.iter().any(|d| d.severity == Severity::Error)
    }

    /// File and line of a line of the resolved Markdown (0-based).
    pub fn origin_of_line(&self, line: usize) -> (String, Option<usize>) {
        match self.lines.get(line).copied().flatten() {
            Some(l) => {
                let o = self.project.origin(l);
                (o.file, Some(o.line))
            }
            None => {
                (self.project.settings.bibliography.clone().unwrap_or_else(|| "bibliography".into()), None)
            }
        }
    }

    pub fn components(&self) -> impl Iterator<Item = &expand::Expanded> {
        self.front.iter().filter_map(|f| match f {
            FrontItem::Component(c) => Some(c),
            _ => None,
        })
    }

    /// The configuration the writers use, with the template's front matter applied.
    pub fn config(&self) -> crate::config::Config {
        let mut cfg = self.project.config.clone();
        let settings = &self.project.settings;
        cfg.font.paths = settings.fonts.iter().map(|d| self.project.dir.join(d)).collect();
        cfg.font.project_only = settings.font_profile.as_deref() == Some("portable");
        if self.front.iter().any(|f| matches!(f, FrontItem::Toc)) {
            cfg.toc.enabled = true;
        }
        cfg
    }

    fn extras(&self, cfg: &crate::config::Config) -> docx::Extras {
        let mut extras = docx::Extras::default();
        let Some(t) = &self.project.template else { return extras };
        extras.styles = word::styles_xml(t, cfg, &[]);
        let mut id = 900_000_000u32;
        for item in &self.front {
            match item {
                FrontItem::Component(c) => {
                    extras.prelude.push_str(&word::component_xml(t, c, cfg, &mut id));
                    if c.own_page {
                        extras.restart_numbering = true;
                        extras.prelude.push_str(&word::own_page_break(cfg, c.centered));
                    }
                }
                FrontItem::Toc | FrontItem::Body => break,
            }
        }
        extras.title = self.project.value("meta.title").and_then(|v| v.as_str()).map(str::to_owned);
        extras
    }
}

/// Builds the requested outputs. Returns the envelope data and diagnostics;
/// the error is for problems that stopped the build before any output.
/// Both writers read the same Markdown and may report the same thing about
/// it (an unsupported tag, a diagram kept as code). One finding is listed once,
/// naming every writer that met it.
fn merge_repeats(diagnostics: &mut Vec<Diagnostic>) {
    let key = |d: &Diagnostic| {
        (
            d.severity,
            d.message.clone(),
            d.source.as_ref().map(|s| (s.file.clone(), s.line)),
            d.id.clone(),
            d.page,
        )
    };
    let mut seen: Vec<(_, usize)> = Vec::new();
    let mut out: Vec<Diagnostic> = Vec::with_capacity(diagnostics.len());
    for d in diagnostics.drain(..) {
        let k = key(&d);
        if let Some((_, i)) = seen.iter().find(|(s, _)| *s == k) {
            let first = &mut out[*i];
            for p in d.provenance {
                if !first.provenance.contains(&p) {
                    first.provenance.push(p);
                }
            }
            continue;
        }
        seen.push((k, out.len()));
        out.push(d);
    }
    *diagnostics = out;
}

pub fn build(dir: &Path, options: &Options) -> Result<(Value, Vec<Diagnostic>, bool), Diagnostic> {
    let started = std::time::Instant::now();
    let prep = prepare(dir, options.mode)?;
    let mut diagnostics = prep.diagnostics.clone();
    if prep.mode == Mode::Final && prep.has_errors() {
        let data = json!({
            "project": dir.display().to_string(),
            "mode": prep.mode,
            "outputs": [],
            "refused": "final build has unresolved errors; nothing was written",
        });
        return Ok((data, diagnostics, false));
    }
    let out_dir = options.out_dir.clone().unwrap_or_else(|| dir.join("out"));
    fs::create_dir_all(&out_dir).map_err(|e| {
        Diagnostic::error("build.out_dir", format!("cannot create {}: {e}", out_dir.display()))
    })?;
    let name = prep.project.output_name();
    let mut cfg = prep.config();
    cfg.font.embed = options.embed_fonts.unwrap_or(cfg.font.embed);
    cfg.font.paths.splice(..0, options.font_dirs.iter().cloned());
    let mut outputs = Vec::new();
    let mut source_map = Vec::new();
    let mut timings = BTreeMap::new();

    for format in &options.emit {
        let t0 = std::time::Instant::now();
        let path = out_dir.join(format!("{name}.{}", format.ext()));
        match format {
            Format::Docx => {
                let mut groups = Vec::new();
                let mut diag = Diagnostics::default();
                let mut extras = prep.extras(&cfg);
                extras.links = docx::LinkBase::for_output(&path)
                    .map_err(|e| Diagnostic::error("build.out_dir", e.to_string()))?;
                let tmp = tempfile::NamedTempFile::new_in(&out_dir)
                    .map_err(|e| Diagnostic::error("build.write", format!("{}: {e}", out_dir.display())))?;
                let result = docx::convert_project(
                    &prep.markdown,
                    &prep.project.dir,
                    cfg.clone(),
                    None,
                    tmp.as_file(),
                    &mut diag,
                    &extras,
                    &mut groups,
                );
                if let Err(e) = result {
                    diagnostics.push(Diagnostic::error("docx.failed", e.to_string()));
                    continue;
                }
                for w in diag.warnings() {
                    let (file, line) = w.line.map_or((String::new(), None), |l| prep.origin_of_line(l - 1));
                    let mut d = writer_diagnostic(&w.message, prep.mode);
                    if !file.is_empty() {
                        d = d.source(file, line);
                    }
                    diagnostics.push(d.provenance("docx writer"));
                }
                let mut counter = crate::diag::LineCounter::new(&prep.markdown);
                for (i, g) in groups.iter().enumerate() {
                    if !g.visible {
                        continue;
                    }
                    let line = counter.line_at(g.start) - 1;
                    let (file, src_line) = prep.origin_of_line(line);
                    source_map.push(json!({
                        "block": i,
                        "bookmark": format!("mdpack_b{i}"),
                        "kind": g.kind,
                        "heading": g.heading,
                        "file": file,
                        "line": src_line,
                    }));
                }
                publish(tmp, &path)?;
            }
            Format::Pdf => {
                #[cfg(feature = "pdf")]
                {
                    let tmp = tempfile::NamedTempFile::new_in(&out_dir).map_err(|e| {
                        Diagnostic::error("build.write", format!("{}: {e}", out_dir.display()))
                    })?;
                    match crate::pdf::render(&prep, &cfg) {
                        Ok(r) => {
                            diagnostics.extend(r.diagnostics);
                            tmp.as_file()
                                .write_all(&r.bytes)
                                .map_err(|e| Diagnostic::error("build.write", e.to_string()))?;
                            publish(tmp, &path)?;
                            fs::create_dir_all(out_dir.join(SIDECAR_DIR)).ok();
                            // The generated layout source, for diagnosis and reproducibility.
                            fs::write(out_dir.join(SIDECAR_DIR).join(format!("{name}.typ")), &r.source).ok();
                            let map = out_dir.join(SIDECAR_DIR).join(format!("{name}.placement.json"));
                            fs::write(&map, serde_json::to_vec_pretty(&r.placement).unwrap_or_default()).ok();
                        }
                        Err(d) => {
                            diagnostics.push(d);
                            continue;
                        }
                    }
                }
                #[cfg(not(feature = "pdf"))]
                {
                    diagnostics.push(
                        Diagnostic::error("pdf.not_built", "this mdpack was built without the pdf feature")
                            .repair("Rebuild with the default features, or emit docx only.", "build"),
                    );
                    continue;
                }
            }
        }
        let bytes = fs::read(&path).map_err(|e| Diagnostic::error("build.read_back", e.to_string()))?;
        let pages = if *format == Format::Pdf { pdf_pages(&bytes) } else { None };
        outputs.push(Output {
            format: *format,
            path: path.display().to_string(),
            sha256: crate::ooxml::digest(&bytes),
            bytes: bytes.len() as u64,
            pages,
        });
        timings.insert(format.ext(), t0.elapsed().as_millis() as u64);
    }

    let sidecar = json!({
        "schema": SIDECAR_SCHEMA,
        "mdpack_version": env!("CARGO_PKG_VERSION"),
        "mode": prep.mode,
        "template": prep.project.template.as_ref().map(|t| json!({"id": t.info.id, "version": t.info.version, "chain": t.chain})),
        "inputs": inputs(&prep),
        "outputs": outputs,
        "source_map": source_map,
        "targets": prep.resolved.targets,
        "citations": prep.resolved.citations,
        "components": prep.components().map(|c| json!({
            "component": c.component,
            "own_page": c.own_page,
            "max_pages": c.max_pages,
            "ids": c.nodes.iter().filter_map(|n| match n { expand::Node::Para { id, role, style, .. } => Some(json!({"id": id, "role": role, "style": style, "bookmark": word::bookmark(id)})), _ => None }).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    });
    let side_dir = out_dir.join(SIDECAR_DIR);
    fs::create_dir_all(&side_dir).ok();
    let side_path = side_dir.join(SIDECAR);
    fs::write(&side_path, serde_json::to_vec_pretty(&sidecar).unwrap_or_default())
        .map_err(|e| Diagnostic::error("build.sidecar", format!("{}: {e}", side_path.display())))?;

    merge_repeats(&mut diagnostics);
    let ok =
        !diagnostics.iter().any(|d| d.severity == Severity::Error) && outputs.len() == options.emit.len();
    let data = json!({
        "project": dir.display().to_string(),
        "mode": prep.mode,
        "template": prep.project.template.as_ref().map(|t| json!({"id": t.info.id, "version": t.info.version})),
        "outputs": outputs,
        "sidecar": side_path.display().to_string(),
        "submission_set": outputs.iter().map(|o| o.path.clone()).collect::<Vec<_>>(),
        "excluded": [side_dir.display().to_string()],
        "counts": {
            "figures": prep.resolved.targets.values().filter(|t| t.kind == crate::xref::Kind::Figure).count(),
            "tables": prep.resolved.targets.values().filter(|t| t.kind == crate::xref::Kind::Table).count(),
            "equations": prep.resolved.targets.values().filter(|t| t.kind == crate::xref::Kind::Equation).count(),
            "citations": prep.resolved.citations.len(),
        },
        "timings_ms": timings,
        "elapsed_ms": started.elapsed().as_millis() as u64,
    });
    Ok((data, diagnostics, ok))
}

fn publish(tmp: tempfile::NamedTempFile, path: &Path) -> Result<(), Diagnostic> {
    tmp.as_file().sync_all().ok();
    // Temporary files are private; a published output gets ordinary permissions.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        tmp.as_file().set_permissions(fs::Permissions::from_mode(0o644)).ok();
    }
    tmp.persist(path)
        .map_err(|e| Diagnostic::error("build.publish", format!("{}: {}", path.display(), e.error)))?;
    Ok(())
}

fn pdf_pages(bytes: &[u8]) -> Option<usize> {
    lopdf::Document::load_mem(bytes).ok().map(|d| d.get_pages().len())
}

fn writer_diagnostic(message: &str, mode: Mode) -> Diagnostic {
    let hard = if mode == Mode::Final { Severity::Error } else { Severity::Warning };
    let (code, sev, repair) = if message.starts_with("image left out") {
        ("asset.missing", hard, "Fix the image path or add the file to the project.")
    } else if message.contains("diagram kept as source code") {
        ("diagram.raw", hard, "Fix the diagram syntax so it renders, or replace it with an image.")
    } else if message.starts_with("equation:") {
        (
            "math.unsupported",
            Severity::Warning,
            "Rewrite the construct with supported TeX, or mark the equation for review.",
        )
    } else if message.starts_with("unknown cross-reference") {
        ("xref.unknown_link", hard, "Use @fig:, @tbl:, @eq: or @sec: references.")
    } else if message.starts_with("linked file not found") || message.starts_with("link target") {
        ("link.broken", Severity::Warning, "Fix the link target.")
    } else {
        ("docx.note", Severity::Warning, "")
    };
    let d = Diagnostic::new(code, sev, message.to_owned());
    if repair.is_empty() { d } else { d.repair(repair, "source") }
}

/// Digests of everything the outputs depend on.
pub fn inputs(prep: &Prepared) -> Value {
    let p = &prep.project;
    let bib = p
        .settings
        .bibliography
        .as_ref()
        .and_then(|b| fs::read(p.dir.join(b)).ok())
        .map(|b| crate::ooxml::digest(&b));
    json!({
        "manifest_sha256": p.manifest_sha256,
        "files": p.parts,
        "bibliography_sha256": bib,
        "template": p.template.as_ref().map(|t| format!("{}@{}", t.info.id, t.info.version)),
        "mdpack": env!("CARGO_PKG_VERSION"),
    })
}

/// Compares a sidecar with the project as it is now.
pub fn staleness(dir: &Path, out_dir: &Path) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let Ok(text) = fs::read(out_dir.join(SIDECAR_DIR).join(SIDECAR)) else { return out };
    let Ok(side): Result<Value, _> = serde_json::from_slice(&text) else { return out };
    let Ok(prep) = prepare(dir, None) else { return out };
    let now = inputs(&prep);
    if side.get("inputs") != Some(&now) {
        out.push(
            Diagnostic::warning("build.stale", "the project changed after the last build; outputs are stale")
                .repair("Run mdpack build again.", "build"),
        );
    }
    if let Some(outs) = side.get("outputs").and_then(Value::as_array) {
        for o in outs {
            let (Some(path), Some(sha)) = (o["path"].as_str(), o["sha256"].as_str()) else { continue };
            match fs::read(path) {
                Ok(b) if crate::ooxml::digest(&b) == sha => {}
                Ok(_) => out.push(
                    Diagnostic::warning("build.output_changed", format!("{path} changed after the build"))
                        .repair(
                            "A DOCX patch does not change the PDF; rebuild or patch both deliberately.",
                            "build",
                        ),
                ),
                Err(_) => out.push(Diagnostic::warning("build.output_missing", format!("{path} is missing"))),
            }
        }
    }
    out
}
