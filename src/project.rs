//! Multi-file Markdown projects.
//!
//! A project is a directory with `mdpack.toml`:
//!
//! ```toml
//! [project]
//! template = "xidian-cyber-survey"   # built-in id or a path
//! files = ["content/01-intro.md"]    # order of the body; default: *.md sorted
//! bibliography = "refs.bib"
//! mode = "draft"                     # or "final"
//! output = "survey"                  # base name of the outputs
//!
//! [meta]                             # values the template asks for
//! title = "..."
//!
//! [page]                             # any mdpack.toml style table overrides
//! margin_left = 30                   # the template's [config]
//! ```
//!
//! Sources stay as they are: the build reads them and writes nothing next to
//! them. Typora keeps opening each file on its own.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use toml::{Table, Value};

use crate::agent::Diagnostic;
use crate::biblio;
use crate::config::Config;
use crate::template::{self, Template};
use crate::xref;

pub const MANIFEST: &str = "mdpack.toml";
/// Marks text the author still has to write. Final builds refuse it.
pub const PLACEHOLDER: &str = "[[TODO";

/// Top-level tables of a manifest that are mdpack style settings.
const CONFIG_TABLES: &[&str] = &[
    "lang",
    "syntax",
    "page",
    "font",
    "size",
    "paragraph",
    "heading",
    "toc",
    "table",
    "code",
    "figure",
    "footnote",
    "math",
    "diagram",
    "color",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Draft,
    Final,
}

#[derive(Debug, Clone, Default, Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub template: Option<String>,
    /// Refuse to build when the template's version differs.
    pub template_version: Option<String>,
    pub files: Vec<String>,
    pub bibliography: Option<String>,
    pub mode: Mode,
    pub output: Option<String>,
    /// Extra font directories, relative to the project.
    pub fonts: Vec<String>,
    /// `system` (installed and bundled fonts), `portable` (bundled and
    /// project fonts only), `strict` (fail on any substitution).
    pub font_profile: Option<String>,
    /// Recording plan (cue times, video, camera rectangle), relative to the
    /// project. Default: `recording/cues.toml` when it exists.
    pub recording: Option<String>,
}

/// One source file and where it sits in the assembled text.
#[derive(Debug, Clone, Serialize)]
pub struct Part {
    /// Path relative to the project, with `/`.
    pub file: String,
    /// First line (0-based) in the assembled source.
    pub start_line: usize,
    pub lines: usize,
    pub sha256: String,
    pub bytes: usize,
}

#[derive(Debug)]
pub struct Project {
    pub dir: PathBuf,
    pub settings: Settings,
    /// `meta`, `papers` and the other manifest tables.
    pub values: Value,
    pub template: Option<Template>,
    pub config: Config,
    pub parts: Vec<Part>,
    /// All files joined; each starts on a fresh paragraph.
    pub source: String,
    pub references: BTreeMap<String, biblio::Reference>,
    pub problems: Vec<Diagnostic>,
    pub manifest_sha256: String,
}

/// Where an assembled-source line came from.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Origin {
    pub file: String,
    /// 1-based.
    pub line: usize,
}

impl Project {
    /// Loads the manifest, template, sources and bibliography. Problems that
    /// still let a build start are in `problems`; the error is for the rest.
    pub fn load(dir: &Path) -> Result<Self, Diagnostic> {
        let manifest_path = dir.join(MANIFEST);
        let text = fs::read_to_string(&manifest_path).map_err(|e| {
            Diagnostic::error("project.no_manifest", format!("cannot read {}: {e}", manifest_path.display()))
                .repair(
                    "Run `mdpack init --template <id> DIR` or create mdpack.toml with a [project] table.",
                    "project",
                )
        })?;
        let mut table: Table = toml::from_str(&text).map_err(|e| {
            let line = e.span().map(|s| text[..s.start].matches('\n').count() + 1);
            Diagnostic::error("project.manifest_syntax", format!("mdpack.toml: {}", e.message()))
                .source(MANIFEST, line)
                .repair("Fix the TOML syntax at the reported line.", "project")
        })?;
        let settings: Settings = match table.remove("project") {
            Some(v) => v.try_into().map_err(|e: toml::de::Error| {
                Diagnostic::error("project.settings", format!("[project]: {}", e.message()))
                    .source(MANIFEST, None)
            })?,
            None => Settings::default(),
        };
        let mut overrides = Table::new();
        for key in CONFIG_TABLES {
            if let Some(v) = table.remove(*key) {
                overrides.insert((*key).to_owned(), v);
            }
        }
        let mut problems = Vec::new();
        let template = match &settings.template {
            Some(t) => Some(template::load(t, dir).map_err(|e| {
                Diagnostic::error("template.load", e).source(MANIFEST, None).repair(
                    "Use a built-in template (mdpack capabilities --json lists them) or a valid path.",
                    "project",
                )
            })?),
            None => None,
        };
        if let (Some(t), Some(want)) = (&template, &settings.template_version)
            && !t.info.version.starts_with(want.as_str())
        {
            problems.push(
                    Diagnostic::error(
                        "template.version",
                        format!("the project asks for template version {want}, this mdpack has {}", t.info.version),
                    )
                    .expected(want.clone())
                    .observed(t.info.version.clone())
                    .repair("Update template_version after reviewing the template's changes, or use a matching mdpack.", "project"),
                );
        }
        // Config: defaults <- template [config] <- project tables.
        let mut merged = template.as_ref().map(|t| t.config.clone()).unwrap_or_default();
        template::merge(&mut merged, overrides);
        let mut config = Config::from_table(merged).map_err(|e| {
            Diagnostic::error("project.config", e.to_string())
                .source(MANIFEST, None)
                .repair("Correct the style table named in the message.", "project")
        })?;
        // The resolver numbers figures and equations; the writers must not count again.
        config.figure.numbering = false;
        config.math.numbering = crate::config::EquationNumbering::None;
        config.heading.title_from_h1 = false;

        let files = if settings.files.is_empty() { discover(dir) } else { settings.files.clone() };
        let mut parts = Vec::new();
        let mut source = String::new();
        let mut line = 0usize;
        for f in &files {
            if f.contains("..") || Path::new(f).is_absolute() {
                problems.push(
                    Diagnostic::error("project.file_outside", format!("{f} is outside the project"))
                        .source(MANIFEST, None),
                );
                continue;
            }
            let path = dir.join(f);
            let bytes = match fs::read(&path) {
                Ok(b) => b,
                Err(e) => {
                    problems.push(
                        Diagnostic::error("project.missing_file", format!("cannot read {f}: {e}"))
                            .source(MANIFEST, None)
                            .repair(format!("Create {f} or remove it from [project].files."), "project"),
                    );
                    continue;
                }
            };
            let Ok(text) = String::from_utf8(bytes.clone()) else {
                problems.push(
                    Diagnostic::error("project.not_utf8", format!("{f} is not UTF-8"))
                        .source(f.clone(), None),
                );
                continue;
            };
            let text = crate::markdown::strip_bom(&text);
            let text = rebase(text, Path::new(f).parent().unwrap_or(Path::new("")));
            if !source.is_empty() {
                source.push_str("\n\n");
                line += 2;
            }
            let lines = text.split('\n').count();
            parts.push(Part {
                file: f.clone(),
                start_line: line,
                lines,
                sha256: crate::ooxml::digest(&bytes),
                bytes: bytes.len(),
            });
            source.push_str(&text);
            line += lines - 1;
        }
        if parts.is_empty() && problems.is_empty() {
            problems.push(
                Diagnostic::error("project.no_sources", "the project has no Markdown files")
                    .repair("List the files in [project].files or add .md files to the project.", "project"),
            );
        }
        let mut references = BTreeMap::new();
        if let Some(bib) = &settings.bibliography {
            match fs::read_to_string(dir.join(bib)) {
                Ok(text) => match biblio::parse(&text) {
                    Ok((refs, probs)) => {
                        for p in probs {
                            let line =
                                p.id.as_deref()
                                    .and_then(|k| refs.iter().find(|r| r.key == k))
                                    .map(|r| r.line);
                            problems.push(p.source(bib.clone(), line));
                        }
                        for r in refs {
                            references.insert(r.key.clone(), r);
                        }
                    }
                    Err(e) => problems.push(
                        Diagnostic::error("bib.syntax", format!("{bib}: {e}")).source(bib.clone(), None),
                    ),
                },
                Err(e) => problems.push(
                    Diagnostic::error("bib.missing", format!("cannot read {bib}: {e}"))
                        .source(MANIFEST, None)
                        .repair("Create the bibliography file or remove [project].bibliography.", "project"),
                ),
            }
        }
        Ok(Self {
            dir: dir.to_owned(),
            values: Value::Table(table),
            template,
            config,
            parts,
            source,
            references,
            problems,
            manifest_sha256: crate::ooxml::digest(text.as_bytes()),
            settings,
        })
    }

    pub fn output_name(&self) -> String {
        self.settings.output.clone().unwrap_or_else(|| {
            self.dir.file_name().map_or_else(|| "document".into(), |n| n.to_string_lossy().into_owned())
        })
    }

    pub fn zh(&self) -> bool {
        match self.config.lang {
            crate::config::Lang::Zh => true,
            crate::config::Lang::En => false,
            crate::config::Lang::Auto => crate::text::has_cjk(&self.source),
        }
    }

    pub fn scheme(&self) -> xref::Scheme {
        let n = self.template.as_ref().map(|t| t.spec.numbering.clone()).unwrap_or_default();
        xref::Scheme {
            chapter_figures: n.figures == "chapter",
            chapter_tables: n.tables == "chapter",
            chapter_equations: n.equations == "chapter",
            separator: if n.separator.is_empty() { "-".into() } else { n.separator.clone() },
            all_equations: n.all_equations,
            zh: self.zh(),
            superscript_citations: true,
        }
    }

    /// Resolves numbers and references, with problems mapped to files.
    pub fn resolve(&self) -> (xref::Resolved, Vec<Diagnostic>) {
        let keys: Vec<String> = self.references.keys().cloned().collect();
        let mut resolved = xref::resolve(&self.source, &self.scheme(), &keys);
        let problems = std::mem::take(&mut resolved.problems)
            .into_iter()
            .map(|(line, d)| {
                let o = self.origin(line);
                d.source(o.file, Some(o.line))
            })
            .collect();
        (resolved, problems)
    }

    /// File and line of an assembled-source line (0-based).
    pub fn origin(&self, line: usize) -> Origin {
        let part = self.parts.iter().rev().find(|p| p.start_line <= line);
        match part {
            Some(p) => Origin { file: p.file.clone(), line: line - p.start_line + 1 },
            None => Origin { file: MANIFEST.into(), line: 0 },
        }
    }

    /// Lines of the assembled source with the placeholder marker.
    pub fn placeholders(&self) -> Vec<Origin> {
        self.source
            .split('\n')
            .enumerate()
            .filter(|(_, l)| l.contains(PLACEHOLDER))
            .map(|(i, _)| self.origin(i))
            .collect()
    }

    /// Dotted paths of manifest values that are placeholders.
    pub fn value_placeholders(&self) -> Vec<String> {
        let mut out = Vec::new();
        walk(&self.values, String::new(), &mut |path, v| {
            if let Value::String(s) = v
                && s.contains(PLACEHOLDER)
            {
                out.push(path.to_owned());
            }
        });
        out
    }

    /// The value at a dotted path, e.g. `meta.student.name`.
    pub fn value(&self, path: &str) -> Option<&Value> {
        let mut cur = &self.values;
        for p in path.split('.') {
            cur = match cur {
                Value::Table(t) => t.get(p)?,
                Value::Array(a) => a.get(p.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(cur)
    }
}

fn walk(v: &Value, path: String, f: &mut dyn FnMut(&str, &Value)) {
    match v {
        Value::Table(t) => {
            for (k, x) in t {
                let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                walk(x, p, f);
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                walk(x, format!("{path}.{i}"), f);
            }
        }
        other => f(&path, other),
    }
}

/// `*.md` files of the project, `content/` first, sorted by name.
fn discover(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for sub in ["content", ""] {
        let Ok(entries) = fs::read_dir(dir.join(sub)) else { continue };
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("md")))
            .filter_map(|e| e.file_name().to_str().map(str::to_owned))
            .filter(|n| {
                !n.starts_with('.')
                    && !n.eq_ignore_ascii_case("README.md")
                    && !n.eq_ignore_ascii_case("CHECKLIST.md")
            })
            .collect();
        names.sort();
        for n in names {
            out.push(if sub.is_empty() { n } else { format!("{sub}/{n}") });
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

/// Rewrites relative image and link targets of a file in a subdirectory so
/// that they resolve from the project root, where the assembled text lives.
fn rebase(text: &str, sub: &Path) -> String {
    if sub.as_os_str().is_empty() {
        return text.to_owned();
    }
    let prefix = sub.to_string_lossy().replace('\\', "/");
    let mut out = String::with_capacity(text.len() + 64);
    let mut rest = text;
    loop {
        let md = rest.find("](");
        let html = rest.find("src=\"");
        let (at, skip) = match (md, html) {
            (Some(a), Some(b)) if b < a => (b, 5),
            (Some(a), _) => (a, 2),
            (None, Some(b)) => (b, 5),
            (None, None) => break,
        };
        out.push_str(&rest[..at + skip]);
        rest = &rest[at + skip..];
        let target_end = rest.find([')', '"', ' ']).unwrap_or(rest.len());
        let target = &rest[..target_end];
        let relative = !target.is_empty()
            && !target.starts_with(['#', '/', '<'])
            && !target.contains("://")
            && !target.starts_with("data:")
            && !target.starts_with("mailto:")
            && !target.starts_with("mdpack:")
            && !(target.len() > 1 && target.as_bytes()[1] == b':');
        if relative {
            out.push_str(&prefix);
            out.push('/');
        }
        out.push_str(target);
        rest = &rest[target_end..];
    }
    out.push_str(rest);
    out
}

/// Writes a template's scaffold into `dir`, which must be empty or missing.
pub fn init(template_id: &str, dir: &Path, force: bool) -> Result<Vec<String>, Diagnostic> {
    let Some(b) = template::builtin(template_id) else {
        let known: Vec<&str> = template::BUILTINS.iter().map(|b| b.id).collect();
        return Err(Diagnostic::error(
            "init.unknown_template",
            format!("no built-in template {template_id}"),
        )
        .expected(known.join(", "))
        .repair("Pick one of the listed templates.", "project"));
    };
    if dir.exists() && fs::read_dir(dir).map(|mut d| d.next().is_some()).unwrap_or(false) && !force {
        return Err(Diagnostic::error("init.not_empty", format!("{} is not empty", dir.display())).repair(
            "Choose a new directory, or pass --force to add the files without overwriting existing ones.",
            "project",
        ));
    }
    let mut written = Vec::new();
    for (name, content) in b.scaffold {
        let path = dir.join(name);
        if path.exists() {
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| Diagnostic::error("init.write", format!("{}: {e}", parent.display())))?;
        }
        fs::write(&path, content)
            .map_err(|e| Diagnostic::error("init.write", format!("{}: {e}", path.display())))?;
        written.push((*name).to_owned());
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebase_points_into_the_subdirectory() {
        let t = rebase(
            "![a](fig/x.png) [w](https://e.com) <img src=\"y.svg\"> [s](#sec) ![b](/abs.png)",
            Path::new("content"),
        );
        assert_eq!(
            t,
            "![a](content/fig/x.png) [w](https://e.com) <img src=\"content/y.svg\"> [s](#sec) ![b](/abs.png)"
        );
    }

    #[test]
    fn scaffolds_load_and_map_lines() {
        for b in template::BUILTINS {
            let dir = tempfile::tempdir().unwrap();
            init(b.id, dir.path(), false).unwrap();
            let p = Project::load(dir.path()).unwrap_or_else(|e| panic!("{}: {e:?}", b.id));
            assert!(
                p.problems.iter().all(|d| d.severity != crate::agent::Severity::Error),
                "{}: {:?}",
                b.id,
                p.problems
            );
            assert!(!p.placeholders().is_empty());
            let second = &p.parts[1];
            assert_eq!(p.origin(second.start_line), Origin { file: second.file.clone(), line: 1 });
        }
    }
}
