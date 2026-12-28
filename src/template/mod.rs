//! Declarative document templates (template language version 1).
//!
//! A template is TOML. It declares typed fields, named paragraph styles with
//! typed lengths, reusable components built from paragraphs (with variables,
//! bounded iteration, conditionals and slots), style overrides for the body,
//! numbering rules, the semantic sections it expects and the checks it runs.
//! Templates may extend another template; tables are merged key by key and the
//! chain is limited to [`MAX_EXTENDS`] links without cycles.
//!
//! Nothing in a template can run a program, read a file outside the project or
//! reach the network: values are data, expressions are a fixed small grammar,
//! and iteration is capped.

pub mod expand;
pub mod length;
pub mod word;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use toml::{Table, Value};

pub use length::Length;

/// The template language version this build reads.
pub const LANGUAGE_VERSION: u32 = 1;
/// Longest `extends` chain.
pub const MAX_EXTENDS: usize = 8;

/// Built-in templates: id, template.toml, scaffold files (relative path, contents).
#[derive(Debug)]
pub struct Builtin {
    pub id: &'static str,
    pub toml: &'static str,
    pub scaffold: &'static [(&'static str, &'static str)],
}

pub const BUILTINS: &[Builtin] = &[
    Builtin {
        id: "report",
        toml: include_str!("../../templates/report/template.toml"),
        scaffold: &[
            ("mdpack.toml", include_str!("../../templates/report/scaffold/mdpack.toml")),
            (
                "content/01-introduction.md",
                include_str!("../../templates/report/scaffold/content/01-introduction.md"),
            ),
            ("content/02-design.md", include_str!("../../templates/report/scaffold/content/02-design.md")),
            ("refs.bib", include_str!("../../templates/report/scaffold/refs.bib")),
        ],
    },
    Builtin {
        id: "xidian-cyber-survey",
        toml: include_str!("../../templates/xidian-cyber-survey/template.toml"),
        scaffold: &[
            ("mdpack.toml", include_str!("../../templates/xidian-cyber-survey/scaffold/mdpack.toml")),
            (
                "content/00-abstract.md",
                include_str!("../../templates/xidian-cyber-survey/scaffold/content/00-abstract.md"),
            ),
            (
                "content/01-background.md",
                include_str!("../../templates/xidian-cyber-survey/scaffold/content/01-background.md"),
            ),
            (
                "content/02-related-work.md",
                include_str!("../../templates/xidian-cyber-survey/scaffold/content/02-related-work.md"),
            ),
            (
                "content/03-contributions.md",
                include_str!("../../templates/xidian-cyber-survey/scaffold/content/03-contributions.md"),
            ),
            (
                "content/04-assessment.md",
                include_str!("../../templates/xidian-cyber-survey/scaffold/content/04-assessment.md"),
            ),
            (
                "content/05-directions.md",
                include_str!("../../templates/xidian-cyber-survey/scaffold/content/05-directions.md"),
            ),
            (
                "content/06-conclusion.md",
                include_str!("../../templates/xidian-cyber-survey/scaffold/content/06-conclusion.md"),
            ),
            ("refs.bib", include_str!("../../templates/xidian-cyber-survey/scaffold/refs.bib")),
            (
                "recording/cues.toml",
                include_str!("../../templates/xidian-cyber-survey/scaffold/recording/cues.toml"),
            ),
            ("CHECKLIST.md", include_str!("../../templates/xidian-cyber-survey/scaffold/CHECKLIST.md")),
        ],
    },
    Builtin {
        id: "xidian-graduate",
        toml: include_str!("../../templates/xidian-graduate/template.toml"),
        scaffold: &[
            ("mdpack.toml", include_str!("../../templates/xidian-graduate/scaffold/mdpack.toml")),
            (
                "content/00-abstract.md",
                include_str!("../../templates/xidian-graduate/scaffold/content/00-abstract.md"),
            ),
            (
                "content/00-contents.md",
                include_str!("../../templates/xidian-graduate/scaffold/content/00-contents.md"),
            ),
            (
                "content/01-introduction.md",
                include_str!("../../templates/xidian-graduate/scaffold/content/01-introduction.md"),
            ),
            (
                "content/02-method.md",
                include_str!("../../templates/xidian-graduate/scaffold/content/02-method.md"),
            ),
            (
                "content/09-acknowledgements.md",
                include_str!("../../templates/xidian-graduate/scaffold/content/09-acknowledgements.md"),
            ),
            ("refs.bib", include_str!("../../templates/xidian-graduate/scaffold/refs.bib")),
            (
                "figures/system.svg",
                include_str!("../../templates/xidian-graduate/scaffold/figures/system.svg"),
            ),
        ],
    },
];

pub fn builtin(id: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| b.id == id)
}

/// One loaded template with its whole `extends` chain merged.
#[derive(Debug, Clone, Serialize)]
pub struct Template {
    pub info: Info,
    /// Ids or paths from the most derived to the root.
    pub chain: Vec<String>,
    pub spec: Spec,
    /// The merged `[config]` table, applied over mdpack's defaults.
    #[serde(skip)]
    pub config: Table,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Info {
    pub id: String,
    pub version: String,
    /// Template language version; must equal [`LANGUAGE_VERSION`].
    pub language: u32,
    pub extends: Option<String>,
    pub title: String,
    pub description: String,
    /// `report`, `survey` or `thesis`.
    pub kind: String,
    /// Where the rules come from and how far they were verified.
    pub provenance: Vec<String>,
    /// Rules that could not be checked against an official source.
    pub unverified: Vec<String>,
}

/// Everything below `[template]`, after merging.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Spec {
    pub variables: BTreeMap<String, String>,
    pub fields: BTreeMap<String, Field>,
    pub styles: BTreeMap<String, Style>,
    pub components: BTreeMap<String, Component>,
    /// Order of the front matter: component names, `toc`, then the body.
    pub front: Vec<String>,
    pub numbering: Numbering,
    pub sections: Vec<Section>,
    pub checks: Checks,
    pub bibliography: Bibliography,
    pub labels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Field {
    /// `text`, `integer`, `list`, `records`, `path` or `date`.
    #[serde(rename = "type")]
    pub kind: String,
    pub required: bool,
    pub label: String,
    /// Personal data: never printed in logs or debug output.
    pub personal: bool,
    pub example: Option<String>,
    pub min: Option<usize>,
    pub max: Option<usize>,
    /// Required keys of every record of a `records` field.
    pub record_keys: Vec<String>,
    pub help: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

/// A paragraph style. Unset values inherit from `based_on`, then from the body.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    pub based_on: Option<String>,
    /// Word style name; the id is derived from the template style name.
    pub name: Option<String>,
    /// `body`, `heading`, `emphasis`, `latin`, `mono` or a literal family.
    pub font: Option<String>,
    pub latin_font: Option<String>,
    pub size: Option<Length>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub align: Option<Align>,
    pub before: Option<Length>,
    pub after: Option<Length>,
    /// `exact 20pt`, `at-least 20pt` or `multiple 1.5`.
    pub line: Option<String>,
    pub first_indent: Option<Length>,
    pub left_indent: Option<Length>,
    pub keep_with_next: Option<bool>,
    pub keep_lines: Option<bool>,
    pub page_break_before: Option<bool>,
}

/// Leading of a paragraph, the three rules Word knows.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "rule", content = "value", rename_all = "kebab-case")]
pub enum LineRule {
    /// Every line is exactly this high; taller content is clipped.
    Exact(f64),
    /// Lines grow for taller content.
    AtLeast(f64),
    /// Multiple of the font's natural line height.
    Multiple(f64),
}

impl LineRule {
    pub fn parse(text: &str) -> Result<Self, String> {
        let t = text.trim();
        let (rule, value) = t.split_once(char::is_whitespace).ok_or_else(|| {
            format!("line {t:?}: write \"exact 20pt\", \"at-least 20pt\" or \"multiple 1.5\"")
        })?;
        let value = value.trim();
        match rule {
            "exact" | "at-least" => {
                let pt = Length::parse(value)?.pt(12.0);
                if !(4.0..=144.0).contains(&pt) {
                    return Err(format!("line height {value} is outside 4 to 144 pt"));
                }
                Ok(if rule == "exact" { Self::Exact(pt) } else { Self::AtLeast(pt) })
            }
            "multiple" => {
                let m: f64 = value.parse().map_err(|_| format!("{value:?} is not a number"))?;
                if (0.5..=5.0).contains(&m) {
                    Ok(Self::Multiple(m))
                } else {
                    Err(format!("multiple {m} is outside 0.5 to 5"))
                }
            }
            other => Err(format!("unknown line rule {other:?}; use exact, at-least or multiple")),
        }
    }
}

/// A reusable block of paragraphs: a cover, a declaration, a title block.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Component {
    pub description: String,
    /// Starts and ends on a page of its own.
    pub own_page: bool,
    /// Layout constraint checked on the rendered PDF.
    pub max_pages: Option<usize>,
    /// `top` (default) or `center`: a page of its own centred vertically,
    /// as Word's section vertical alignment does.
    pub vertical: Option<String>,
    /// Style overrides tried, in order, when the component overflows
    /// `max_pages`. Only properties listed in `adjustable` may change.
    pub fit: Vec<FitStep>,
    /// Style properties a repair may adjust: `size`, `before`, `after`, `line`.
    pub adjustable: Vec<String>,
    pub when: Option<String>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FitStep {
    pub style: String,
    pub size: Option<Length>,
    pub before: Option<Length>,
    pub after: Option<Length>,
    pub line: Option<String>,
}

/// One entry of a component.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Item {
    /// `para`, `fields`, `each`, `slot`, `spacer`, `use` (another component).
    pub kind: String,
    pub role: Option<String>,
    pub style: Option<String>,
    /// Text with `{path}` variables, `**bold**`, `*italic*` and `^{sup}`.
    pub text: Option<String>,
    /// `fields`: rows of (label, value template).
    pub rows: Vec<[String; 2]>,
    /// Shown only when the expression is true.
    pub when: Option<String>,
    /// `each`: the list to iterate and the loop variable.
    pub over: Option<String>,
    #[serde(rename = "as")]
    pub var: Option<String>,
    pub max: Option<usize>,
    pub items: Vec<Item>,
    /// `slot` and `use`: the slot or component name.
    pub name: Option<String>,
    /// `spacer`: height.
    pub height: Option<Length>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Numbering {
    /// `none`, `decimal`, `chinese` or `chapter`.
    pub headings: String,
    /// `global` (1, 2, 3) or `chapter` (2-1, 2-2).
    pub figures: String,
    pub tables: String,
    pub equations: String,
    /// Between chapter and number in `chapter` mode.
    pub separator: String,
    /// Number display equations without a label too.
    pub all_equations: bool,
}

impl Default for Numbering {
    fn default() -> Self {
        Self {
            headings: "none".into(),
            figures: "global".into(),
            tables: "global".into(),
            equations: "global".into(),
            separator: ".".into(),
            all_equations: false,
        }
    }
}

/// A semantic section the template expects in the body.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Section {
    pub role: String,
    pub label: String,
    pub required: bool,
    /// Heading texts that fill the role, compared without numbers and spaces.
    pub headings: Vec<String>,
    /// Combined sections may fill several roles at once.
    pub combinable: bool,
    /// Excluded from word counts (references, appendices).
    pub excluded_from_count: bool,
    /// Ask a person to confirm the quality of this section.
    pub review: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Checks {
    pub budget: Option<Budget>,
    pub recording: Option<Recording>,
    pub evidence: Option<Evidence>,
    /// Plain-language checklist lines copied verbatim from the governing brief.
    pub brief: Vec<String>,
    pub min_references: Option<usize>,
    /// Questions only a person can answer (originality, quality of argument).
    pub review: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Budget {
    pub limit: usize,
    /// Which count the limit applies to: prose, abstract_and_prose, captions,
    /// table_cells, headings or visible (see `course::count`).
    pub scope: String,
    /// Which figure of that count: `word` (default), `han` or `latin_words`.
    pub metric: String,
    /// `guidance` warns; `limit` fails.
    pub mode: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recording {
    pub max_seconds: f64,
    pub container: String,
    /// Accepted display heights, e.g. 720 and 1080.
    pub heights: Vec<u32>,
    pub deadline: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Evidence {
    pub required: bool,
    pub year: u32,
    pub ccf: String,
    pub paper_types: Vec<String>,
    pub tracks: Vec<String>,
    pub areas: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Bibliography {
    /// `gbt7714-2015-numeric` or `plain-numeric`.
    pub style: String,
    pub policy_version: String,
    pub heading: String,
}

impl Default for Bibliography {
    fn default() -> Self {
        Self {
            style: "gbt7714-2015-numeric".into(), policy_version: "1".into(), heading: "参考文献".into()
        }
    }
}

/// Loads a template by built-in id or by path (a directory with template.toml
/// or the file itself). `base` resolves relative paths in `extends`.
pub fn load(name: &str, base: &Path) -> Result<Template, String> {
    let mut chain = Vec::new();
    let mut tables = Vec::new();
    let mut next = Some((name.to_owned(), base.to_owned()));
    while let Some((name, base)) = next.take() {
        if chain.contains(&name) {
            return Err(format!("template inheritance cycle: {} -> {name}", chain.join(" -> ")));
        }
        if chain.len() >= MAX_EXTENDS {
            return Err(format!("template chain longer than {MAX_EXTENDS}: {}", chain.join(" -> ")));
        }
        let (text, dir) = source(&name, &base)?;
        let table: Table = toml::from_str(&text).map_err(|e| format!("template {name}: {e}"))?;
        let extends =
            table.get("template").and_then(|t| t.get("extends")).and_then(Value::as_str).map(str::to_owned);
        chain.push(name);
        tables.push(table);
        next = extends.map(|e| (e, dir));
    }
    // Merge from the root down, so the derived template wins.
    let mut merged = Table::new();
    for t in tables.iter().rev() {
        merge(&mut merged, t.clone());
    }
    let info_value = merged.remove("template").unwrap_or(Value::Table(Table::new()));
    let mut info: Info = info_value.try_into().map_err(|e| format!("[template]: {e}"))?;
    // `extends` of the most derived template is what the user wrote.
    info.extends =
        tables[0].get("template").and_then(|t| t.get("extends")).and_then(Value::as_str).map(str::to_owned);
    if info.language != LANGUAGE_VERSION {
        return Err(format!(
            "template {} is written for template language {}, this mdpack reads {LANGUAGE_VERSION}",
            info.id, info.language
        ));
    }
    let config = match merged.remove("config") {
        Some(Value::Table(t)) => t,
        None => Table::new(),
        Some(_) => return Err("[config] must be a table".into()),
    };
    let spec: Spec = Value::Table(merged).try_into().map_err(|e| format!("template {}: {e}", chain[0]))?;
    let template = Template { info, chain, spec, config };
    template.validate()?;
    Ok(template)
}

fn source(name: &str, base: &Path) -> Result<(String, PathBuf), String> {
    if let Some(b) = builtin(name) {
        return Ok((b.toml.to_owned(), base.to_owned()));
    }
    let path = base.join(name);
    let file = if path.is_dir() { path.join("template.toml") } else { path };
    let text = std::fs::read_to_string(&file).map_err(|e| {
        format!("template {name:?} is neither built in nor readable at {}: {e}", file.display())
    })?;
    if text.len() > 1 << 20 {
        return Err(format!("template {} is larger than 1 MiB", file.display()));
    }
    let dir = file.parent().map_or_else(|| base.to_owned(), Path::to_path_buf);
    Ok((text, dir))
}

/// Deep merge: tables merge key by key, anything else is replaced.
pub fn merge(into: &mut Table, from: Table) {
    for (k, v) in from {
        match (into.get_mut(&k), v) {
            (Some(Value::Table(a)), Value::Table(b)) => merge(a, b),
            (_, v) => {
                into.insert(k, v);
            }
        }
    }
}

impl Template {
    fn validate(&self) -> Result<(), String> {
        let spec = &self.spec;
        for (name, style) in &spec.styles {
            if let Some(line) = &style.line {
                LineRule::parse(line).map_err(|e| format!("styles.{name}: {e}"))?;
            }
            let mut seen = vec![name.as_str()];
            let mut base = style.based_on.as_deref();
            while let Some(b) = base {
                if seen.contains(&b) {
                    return Err(format!("styles.{name}: based_on cycle through {b}"));
                }
                seen.push(b);
                base = spec
                    .styles
                    .get(b)
                    .ok_or_else(|| format!("styles.{name}: unknown base style {b}"))?
                    .based_on
                    .as_deref();
            }
        }
        for (name, c) in &spec.components {
            let mut depth = 0;
            check_items(&c.items, spec, &format!("components.{name}"), &mut depth)?;
            if let Some(v) = &c.vertical
                && !matches!(v.as_str(), "top" | "center")
            {
                return Err(format!("components.{name}.vertical: {v:?}; use top or center"));
            }
            for step in &c.fit {
                if !spec.styles.contains_key(&step.style) {
                    return Err(format!("components.{name}.fit: unknown style {}", step.style));
                }
            }
        }
        for f in &spec.front {
            if f != "toc" && f != "body" && !spec.components.contains_key(f) {
                return Err(format!("front: unknown component {f}"));
            }
        }
        for (k, f) in &spec.fields {
            if !["text", "integer", "list", "records", "path", "date"].contains(&f.kind.as_str()) {
                return Err(format!("fields.{k}: unknown type {:?}", f.kind));
            }
        }
        for (what, mode) in [
            ("figures", &spec.numbering.figures),
            ("tables", &spec.numbering.tables),
            ("equations", &spec.numbering.equations),
        ] {
            if !["global", "chapter"].contains(&mode.as_str()) {
                return Err(format!("numbering.{what} must be global or chapter"));
            }
        }
        Ok(())
    }

    /// The effective style after `based_on` is resolved, with the chain that
    /// produced each value (for `explain`).
    pub fn resolved_style(&self, name: &str) -> Option<(Style, Vec<String>)> {
        let mut chain = vec![];
        let mut cur = Some(name);
        while let Some(n) = cur {
            let s = self.spec.styles.get(n)?;
            chain.push((n.to_owned(), s.clone()));
            cur = s.based_on.as_deref();
        }
        let mut out = Style::default();
        let mut from = Vec::new();
        for (n, s) in chain.iter().rev() {
            macro_rules! take {
                ($($f:ident),*) => {$(
                    if s.$f.is_some() { out.$f = s.$f.clone(); from.push(format!("{}: {n}", stringify!($f))); }
                )*};
            }
            take!(
                name,
                font,
                latin_font,
                size,
                bold,
                italic,
                align,
                before,
                after,
                line,
                first_indent,
                left_indent,
                keep_with_next,
                keep_lines,
                page_break_before
            );
        }
        Some((out, from))
    }
}

fn check_items(items: &[Item], spec: &Spec, at: &str, depth: &mut usize) -> Result<(), String> {
    *depth += 1;
    if *depth > 6 {
        return Err(format!("{at}: components nest deeper than 6 levels"));
    }
    for (i, item) in items.iter().enumerate() {
        let here = format!("{at}.items[{i}]");
        if let Some(s) = &item.style
            && !spec.styles.contains_key(s)
        {
            return Err(format!("{here}: unknown style {s}"));
        }
        if let Some(w) = &item.when {
            expand::Condition::parse(w).map_err(|e| format!("{here}.when: {e}"))?;
        }
        match item.kind.as_str() {
            "para" if item.text.is_none() => return Err(format!("{here}: para needs text")),
            "para" | "spacer" | "slot" | "fields" => {}
            "each" => {
                if item.over.is_none() || item.var.is_none() {
                    return Err(format!("{here}: each needs over and as"));
                }
                if item.max.is_none_or(|m| m > 64) {
                    return Err(format!("{here}: each needs max (at most 64)"));
                }
                check_items(&item.items, spec, &here, depth)?;
            }
            "use" => {
                let name = item.name.as_deref().ok_or_else(|| format!("{here}: use needs name"))?;
                let c =
                    spec.components.get(name).ok_or_else(|| format!("{here}: unknown component {name}"))?;
                check_items(&c.items, spec, &format!("{here}->{name}"), depth)?;
            }
            other => return Err(format!("{here}: unknown kind {other:?}")),
        }
    }
    *depth -= 1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_templates_load() {
        for b in BUILTINS {
            let t = load(b.id, Path::new(".")).unwrap_or_else(|e| panic!("{}: {e}", b.id));
            assert_eq!(t.info.id, b.id);
            for (name, _) in b.scaffold {
                assert!(!name.contains(".."));
            }
        }
        let survey = load("xidian-cyber-survey", Path::new(".")).unwrap();
        assert_eq!(survey.chain, ["xidian-cyber-survey", "report"]);
        assert!(survey.spec.components.contains_key("cover"));
    }

    #[test]
    fn cycles_and_bad_lines_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.toml"), "[template]\nid='a'\nlanguage=1\nextends='b.toml'\n")
            .unwrap();
        std::fs::write(dir.path().join("b.toml"), "[template]\nid='b'\nlanguage=1\nextends='a.toml'\n")
            .unwrap();
        assert!(load("a.toml", dir.path()).unwrap_err().contains("cycle"));
        assert!(LineRule::parse("exact 20pt").is_ok());
        assert_eq!(LineRule::parse("at-least 20pt").unwrap(), LineRule::AtLeast(20.0));
        assert!(LineRule::parse("loose 3").is_err());
    }
}
