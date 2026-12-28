//! Course and report checks that need no page geometry: the template's
//! section roles, reproducible text counts, paper evidence and the recording
//! plan. `check` runs them for any template with `[[sections]]` or `[checks]`;
//! `mdpack course` prints them alone, and checks a single video or cue plan.
//!
//! Nothing here decides eligibility, originality or quality. What mdpack can
//! measure is reported as measured; what needs a source a person holds is
//! `unverified`; what needs judgement is `review`.

pub mod count;
pub mod cues;
pub mod mp4;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use pulldown_cmark::{Event, Tag, TagEnd};
use serde_json::{Value, json};

use crate::agent::cli::{Args, Failure};
use crate::agent::{BBox, Diagnostic, Envelope, Severity, exit};
use crate::build::Prepared;
use crate::project::Mode;
use crate::template::{Section, Template};
use count::Tally;

/// Count scopes, in the order they are printed.
pub const SCOPES: &[(&str, &str)] = &[
    ("prose", "body paragraphs, lists, quotes and footnotes outside the abstract and excluded sections"),
    ("abstract", "paragraphs in the abstract section(s)"),
    ("abstract_and_prose", "abstract plus prose"),
    ("captions", "figure and table captions, numbers included"),
    ("table_cells", "text in table cells"),
    ("headings", "section headings"),
    (
        "visible",
        "all visible report text: headings, abstract, prose, captions and table cells; not the cover, running heads, footers, bibliography, math, code or diagram labels",
    ),
];

const DEFAULT_CUES: &str = "recording/cues.toml";

/// Everything the course checks found, and their diagnostics.
pub fn project_checks(prep: &Prepared) -> Option<(Value, Vec<Diagnostic>)> {
    project_checks_with(prep, None)
}

/// As [`project_checks`], with the PDF placement map when one exists, for the
/// camera rectangle check.
pub fn project_checks_with(prep: &Prepared, placement: Option<&Value>) -> Option<(Value, Vec<Diagnostic>)> {
    let tpl = prep.project.template.as_ref()?;
    let spec = &tpl.spec;
    let c = &spec.checks;
    if spec.sections.is_empty()
        && c.budget.is_none()
        && c.recording.is_none()
        && c.evidence.is_none()
        && c.min_references.is_none()
    {
        return None;
    }
    let mut d = Vec::new();
    let walk = walk(prep, &spec.sections);
    let mut data = json!({
        "template": tpl.info.id,
        "brief": c.brief,
        "structure": structure(prep, tpl, &walk, &mut d),
        "counts": counts(prep, tpl, &walk, &mut d),
    });
    if let Some(min) = c.min_references {
        let cited = prep.resolved.cited_keys().len();
        data["references"] = json!({"cited": cited, "minimum": min});
        if cited < min {
            d.push(
                Diagnostic::warning(
                    "course.references_few",
                    format!("{cited} reference(s) cited; the template asks for at least {min}"),
                )
                .rule("checks.min_references")
                .expected(min)
                .observed(cited)
                .repair(
                    "Cite the sources you discuss with [@key] and add them to the bibliography.",
                    "source",
                ),
            );
        }
    }
    if let Some(ev) = &c.evidence {
        data["evidence"] = evidence(prep, ev, &mut d);
    }
    if let Some(rec) = &c.recording {
        data["recording"] = recording(prep, rec, placement, &mut d);
    }
    for q in &c.review {
        d.push(Diagnostic::review("course.review", q.clone()).rule("checks.review"));
    }
    data["human_review"] =
        json!(d.iter().filter(|x| x.severity == Severity::Review).map(|x| &x.message).collect::<Vec<_>>());
    Some((data, d))
}

// ---------------------------------------------------------------------------
// Walking the resolved Markdown

#[derive(Debug, Default)]
struct Walk {
    /// role -> headings that fill it, with their assembled-source line.
    found: BTreeMap<String, Vec<(String, Option<usize>)>>,
    /// role -> counts of its body text (all kinds but headings).
    role_text: BTreeMap<String, Tally>,
    /// role -> placeholder markers in it.
    role_placeholders: BTreeMap<String, usize>,
    scopes: BTreeMap<&'static str, Tally>,
    placeholders: usize,
    math: usize,
    code_blocks: usize,
    images: usize,
    tables: usize,
    /// Top-level headings that matched no section role.
    unmatched: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Prose,
    Heading,
    Caption,
    Cell,
}

const CN_DIGITS: &str =
    "\u{96f6}\u{4e00}\u{4e8c}\u{4e09}\u{56db}\u{4e94}\u{516d}\u{4e03}\u{516b}\u{4e5d}\u{5341}";

/// Heading text compared without numbering, spaces, punctuation or case.
pub fn normalize(s: &str) -> String {
    let s = s.trim();
    // "1.2 ", "第一章 ", "一、" prefixes.
    let s = s.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c.is_whitespace());
    let s = match s.strip_prefix('\u{7b2c}') {
        Some(rest) => rest
            .trim_start_matches(|c: char| CN_DIGITS.contains(c) || c.is_ascii_digit())
            .trim_start_matches(['\u{7ae0}', '\u{8282}', '\u{90e8}']),
        None => s,
    };
    let s = match s.trim_start_matches(|c: char| CN_DIGITS.contains(c)).strip_prefix('\u{3001}') {
        Some(rest) => rest,
        None => s,
    };
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Section roles a heading fills: an exact alias, else every section whose
/// alias the heading contains ("研究背景与相关工作" fills two roles).
pub fn roles_of(text: &str, sections: &[Section]) -> Vec<String> {
    let n = normalize(text);
    if n.is_empty() {
        return Vec::new();
    }
    let exact: Vec<String> = sections
        .iter()
        .filter(|s| normalize(&s.role) == n || s.headings.iter().any(|h| normalize(h) == n))
        .map(|s| s.role.clone())
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    sections
        .iter()
        .filter(|s| s.headings.iter().map(|h| normalize(h)).any(|h| h.chars().count() >= 2 && n.contains(&h)))
        .map(|s| s.role.clone())
        .collect()
}

struct Walker<'a> {
    w: Walk,
    excluded: Vec<&'a str>,
}

impl Walker<'_> {
    fn flush(&mut self, buf: &mut String, kind: Kind, roles: &[String]) {
        if buf.trim().is_empty() {
            buf.clear();
            return;
        }
        let (clean, n) = count::strip_placeholders(buf);
        buf.clear();
        let w = &mut self.w;
        w.placeholders += n;
        let t = Tally::of(&clean);
        for r in roles {
            *w.role_placeholders.entry(r.clone()).or_default() += n;
            if kind != Kind::Heading {
                let e = w.role_text.entry(r.clone()).or_default();
                *e = e.plus(t);
            }
        }
        if roles.iter().any(|r| self.excluded.contains(&r.as_str())) {
            return;
        }
        let mut add = |k: &'static str| {
            let e = w.scopes.entry(k).or_default();
            *e = e.plus(t);
        };
        match kind {
            Kind::Prose if roles.iter().any(|r| r == "abstract") => add("abstract"),
            Kind::Prose => add("prose"),
            Kind::Heading => add("headings"),
            Kind::Caption => add("captions"),
            Kind::Cell => add("table_cells"),
        }
        add("visible");
    }
}

fn walk(prep: &Prepared, sections: &[Section]) -> Walk {
    let text = &prep.markdown;
    let line_starts: Vec<usize> =
        std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let line_of = |off: usize| line_starts.partition_point(|&s| s <= off).saturating_sub(1);
    let mut wk = Walker {
        w: Walk::default(),
        excluded: sections.iter().filter(|s| s.excluded_from_count).map(|s| s.role.as_str()).collect(),
    };

    // (level, roles) of open headings.
    let mut stack: Vec<(usize, Vec<String>)> = Vec::new();
    let mut in_table = false;
    let mut buf = String::new();
    let mut heading_level = 0;
    let mut heading_line = None;
    let mut skip = 0usize;
    let mut in_image = false;
    let mut para_start = false;
    let mut caption = false;
    let mut generated = false;

    for (ev, range) in crate::markdown::events(text) {
        let roles: Vec<String> = stack.last().map(|s| s.1.clone()).unwrap_or_default();
        match ev {
            Event::Start(Tag::Heading { level, .. }) => {
                let line = line_of(range.start);
                // Lines the bibliography generated have no source line.
                generated = prep.lines.get(line).is_some_and(Option::is_none);
                wk.flush(&mut buf, Kind::Prose, &roles);
                heading_level = level as usize;
                heading_line = prep.lines.get(line).copied().flatten();
            }
            Event::End(TagEnd::Heading(_)) => {
                let title = buf.trim().to_owned();
                buf.clear();
                while stack.last().is_some_and(|s| s.0 >= heading_level) {
                    stack.pop();
                }
                if generated {
                    stack.push((heading_level, vec!["references".into()]));
                    continue;
                }
                let mut found = roles_of(&title, sections);
                if found.is_empty() {
                    if stack.is_empty() {
                        wk.w.unmatched.push(title.clone());
                    }
                    found = stack.last().map(|s| s.1.clone()).unwrap_or_default();
                } else {
                    for r in &found {
                        wk.w.found.entry(r.clone()).or_default().push((title.clone(), heading_line));
                    }
                }
                let mut t = title;
                wk.flush(&mut t, Kind::Heading, &found);
                stack.push((heading_level, found));
            }
            Event::Start(Tag::Paragraph) => {
                generated = prep.lines.get(line_of(range.start)).is_some_and(Option::is_none);
                para_start = true;
                caption = false;
            }
            Event::End(TagEnd::Paragraph) => {
                let kind = if caption {
                    Kind::Caption
                } else if in_table {
                    Kind::Cell
                } else {
                    Kind::Prose
                };
                if generated {
                    buf.clear();
                } else {
                    wk.flush(&mut buf, kind, &roles);
                }
            }
            Event::Start(Tag::Table(_)) => {
                wk.flush(&mut buf, Kind::Prose, &roles);
                wk.w.tables += 1;
                in_table = true;
            }
            Event::End(TagEnd::Table) => in_table = false,
            Event::End(TagEnd::TableCell) => wk.flush(&mut buf, Kind::Cell, &roles),
            // Tight list items carry text without a paragraph.
            Event::Start(Tag::Item) | Event::End(TagEnd::Item) => {
                if !generated {
                    wk.flush(&mut buf, Kind::Prose, &roles);
                }
                buf.clear();
            }
            Event::Start(Tag::CodeBlock(_)) => {
                wk.w.code_blocks += 1;
                skip += 1;
            }
            Event::End(TagEnd::CodeBlock) => skip = skip.saturating_sub(1),
            Event::Start(Tag::HtmlBlock) => skip += 1,
            Event::End(TagEnd::HtmlBlock) => skip = skip.saturating_sub(1),
            Event::Start(Tag::Image { .. }) => {
                // The alt text is the figure caption.
                wk.w.images += 1;
                wk.flush(&mut buf, if in_table { Kind::Cell } else { Kind::Prose }, &roles);
                in_image = true;
            }
            Event::End(TagEnd::Image) => {
                wk.flush(&mut buf, Kind::Caption, &roles);
                in_image = false;
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                // Caption lines become "[图 1](mdpack:seq:...)　text".
                if para_start && dest_url.starts_with("mdpack:seq:") {
                    caption = true;
                }
                para_start = false;
            }
            Event::InlineMath(_) | Event::DisplayMath(_) => {
                wk.w.math += 1;
                para_start = false;
            }
            Event::Text(t) | Event::Code(t) if skip == 0 => {
                if !t.trim().is_empty() {
                    para_start = false;
                }
                buf.push_str(&t);
            }
            Event::SoftBreak | Event::HardBreak if skip == 0 => buf.push(' '),
            _ => {}
        }
        let _ = in_image;
    }
    let roles: Vec<String> = stack.last().map(|s| s.1.clone()).unwrap_or_default();
    wk.flush(&mut buf, Kind::Prose, &roles);
    let mut w = wk.w;
    let ap = w
        .scopes
        .get("abstract")
        .copied()
        .unwrap_or_default()
        .plus(w.scopes.get("prose").copied().unwrap_or_default());
    w.scopes.insert("abstract_and_prose", ap);
    w
}

// ---------------------------------------------------------------------------
// Structure

fn structure(prep: &Prepared, tpl: &Template, w: &Walk, d: &mut Vec<Diagnostic>) -> Value {
    let final_build = prep.mode == Mode::Final;
    let mut out = Vec::new();
    for s in &tpl.spec.sections {
        let found = w.found.get(&s.role);
        let text = w.role_text.get(&s.role).copied().unwrap_or_default();
        let holes = w.role_placeholders.get(&s.role).copied().unwrap_or(0);
        // The bibliography fills the references role by itself.
        let generated_refs = s.role == "references" && !prep.resolved.references.is_empty();
        let status = if generated_refs {
            "present"
        } else if found.is_none() {
            "missing"
        } else if text.word == 0 {
            "empty"
        } else if holes > 0 {
            "placeholder"
        } else {
            "present"
        };
        let first_line = found.and_then(|f| f.first()).and_then(|f| f.1);
        let at = |dg: Diagnostic| match first_line {
            Some(l) => {
                let o = prep.project.origin(l);
                dg.source(o.file, Some(o.line))
            }
            None => dg,
        };
        match status {
            "missing" if s.required => {
                let sev = if final_build { Severity::Error } else { Severity::Warning };
                let aliases = s.headings.iter().take(3).cloned().collect::<Vec<_>>().join(" / ");
                d.push(
                    Diagnostic::new(
                        "course.section_missing",
                        sev,
                        format!("no section fills the role {} ({})", s.role, s.label),
                    )
                    .rule(format!("sections.{}", s.role))
                    .expected(format!("a heading such as {aliases}"))
                    .observed("no matching heading")
                    .id(s.role.clone())
                    .repair(
                        format!(
                            "Add a heading such as \"# {}\", or rename an existing heading to an accepted title; a combined heading that contains one also counts.",
                            s.headings.first().cloned().unwrap_or_default()
                        ),
                        "source",
                    ),
                );
            }
            "empty" => d.push(at(Diagnostic::warning(
                "course.section_empty",
                format!("the {} section has no text yet", s.label),
            )
            .rule(format!("sections.{}", s.role))
            .id(s.role.clone())
            .repair("Write the section, or remove the heading if another section covers it.", "source"))),
            _ => {}
        }
        if let Some(q) = &s.review
            && status != "missing"
        {
            d.push(at(Diagnostic::review("course.section_review", q.clone())
                .rule(format!("sections.{}", s.role))
                .id(s.role.clone())));
        }
        out.push(json!({
            "role": s.role,
            "label": s.label,
            "required": s.required,
            "status": status,
            "headings": found.map(|f| f.iter().map(|(t, _)| t.clone()).collect::<Vec<_>>()).unwrap_or_default(),
            "words": text.word,
            "placeholders": holes,
        }));
    }
    json!({
        "sections": out,
        "other_headings": w.unmatched,
        "figures": w.images,
        "tables": w.tables,
        "math": w.math,
        "code_blocks": w.code_blocks,
        "note": "Roles are matched by heading text, combined headings included. Figures, tables and mind maps are encouraged, not required.",
    })
}

// ---------------------------------------------------------------------------
// Counts

fn counts(prep: &Prepared, tpl: &Template, w: &Walk, d: &mut Vec<Diagnostic>) -> Value {
    let mut scopes = serde_json::Map::new();
    for (name, about) in SCOPES {
        let t = w.scopes.get(name).copied().unwrap_or_default();
        let mut v = serde_json::to_value(t).unwrap_or(Value::Null);
        v["scope"] = json!(about);
        scopes.insert((*name).into(), v);
    }
    let mut out = json!({
        "policy": {
            "word": "han + other_cjk + cjk_punctuation + latin_words + numbers, like Word's East Asian word count",
            "han": "CJK unified ideographs",
            "latin_words": "runs of letters, digits glued to letters included",
            "numbers": "runs of digits with inner . or ,",
            "punctuation": "full-width punctuation counts in word; half-width punctuation never does",
            "excluded": "Markdown markup, labels, link targets, math, code and diagram source, HTML, [[TODO]] markers, the generated bibliography, the cover and running heads",
        },
        "scopes": scopes,
        "placeholders": w.placeholders,
    });
    let Some(b) = &tpl.spec.checks.budget else { return out };
    let scope = if b.scope.is_empty() { "prose" } else { b.scope.as_str() };
    let metric = if b.metric.is_empty() { "word" } else { b.metric.as_str() };
    if !SCOPES.iter().any(|s| s.0 == scope) || !["word", "han", "latin_words"].contains(&metric) {
        d.push(
            Diagnostic::error(
                "course.budget_scope",
                format!("checks.budget names scope {scope:?} and metric {metric:?}"),
            )
            .rule("checks.budget")
            .expected(json!({"scope": SCOPES.iter().map(|s| s.0).collect::<Vec<_>>(), "metric": ["word", "han", "latin_words"]}))
            .repair("Use one of the listed scopes and metrics in the template.", "template"),
        );
        return out;
    }
    let t = w.scopes.get(scope).copied().unwrap_or_default();
    let value = t.metric(metric);
    let guidance = b.mode != "limit";
    out["budget"] = json!({
        "limit": b.limit,
        "scope": scope,
        "metric": metric,
        "value": value,
        "mode": if guidance { "guidance" } else { "limit" },
        "difference": value as i64 - b.limit as i64,
        "status": if value > b.limit { "over" } else { "within" },
        "partial": w.placeholders > 0,
    });
    if value > b.limit {
        let sev = if guidance { Severity::Warning } else { Severity::Error };
        let other = |s: &str| w.scopes.get(s).map(|t| t.metric(metric));
        d.push(
            Diagnostic::new(
                "course.budget_over",
                sev,
                format!(
                    "the {scope} count ({metric}) is {value}, {} over the {} of {}; mdpack never shortens your text",
                    value - b.limit,
                    if guidance { "guidance" } else { "limit" },
                    b.limit
                ),
            )
            .rule("checks.budget")
            .expected(format!(
                "{}{} ({metric} count of {scope})",
                if guidance { "about " } else { "at most " },
                b.limit
            ))
            .observed(json!({
                "scope": scope, "metric": metric, "value": value,
                "other_scopes": {"abstract_and_prose": other("abstract_and_prose"), "visible": other("visible")},
            }))
            .repair(
                if guidance {
                    "The course gives this figure as guidance; decide yourself whether to tighten the text."
                } else {
                    "Shorten the text to the limit; mdpack does not do it for you."
                },
                "source",
            ),
        );
    } else if w.placeholders > 0 && prep.mode == Mode::Draft {
        d.push(
            Diagnostic::info(
                "course.budget_partial",
                format!(
                    "{value} of about {} so far ({metric}, scope {scope}); placeholders are not counted",
                    b.limit
                ),
            )
            .rule("checks.budget"),
        );
    }
    out
}

// ---------------------------------------------------------------------------
// Evidence

const EVIDENCE_FIELDS: &[&str] = &[
    "accepted_year",
    "acceptance_source",
    "edition",
    "paper_type",
    "track",
    "ccf_category",
    "ccf_list_version",
    "ccf_list_source",
    "relevance",
];

fn filled(v: Option<&Value>) -> bool {
    match v {
        Some(Value::String(s)) => !s.trim().is_empty() && !s.contains(crate::project::PLACEHOLDER),
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::Bool(_)) => true,
        _ => false,
    }
}

fn evidence(prep: &Prepared, rule: &crate::template::Evidence, d: &mut Vec<Diagnostic>) -> Value {
    let values = serde_json::to_value(&prep.project.values).unwrap_or(Value::Null);
    let papers = values.get("papers").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out = Vec::new();
    let mut complete = 0;
    for (i, p) in papers.iter().enumerate() {
        let key = p.get("key").and_then(Value::as_str).map_or_else(|| format!("papers[{i}]"), str::to_owned);
        let ev = p.get("evidence").cloned().unwrap_or(Value::Null);
        let missing: Vec<&str> = EVIDENCE_FIELDS.iter().copied().filter(|k| !filled(ev.get(*k))).collect();
        let mut conflicts = Vec::new();
        let mut uncertain = Vec::new();
        let s = |k: &str| ev.get(k).and_then(Value::as_str).unwrap_or("").trim().to_owned();
        if let Some(y) = ev.get("accepted_year").and_then(Value::as_u64)
            && y != 0
            && rule.year != 0
            && y != u64::from(rule.year)
        {
            conflicts.push(format!("accepted_year is {y}, the course asks for {}", rule.year));
        }
        let cat = s("ccf_category");
        if !cat.is_empty() && !rule.ccf.is_empty() {
            let clean = cat.trim_start_matches("CCF").trim().trim_start_matches(['-', ' ']).trim();
            let is_letter = clean.chars().count() == 1 && clean.chars().all(|c| c.is_ascii_alphabetic());
            if is_letter && !clean.eq_ignore_ascii_case(&rule.ccf) {
                conflicts.push(format!("ccf_category is {cat}, the course asks for {}", rule.ccf));
            } else if !is_letter {
                uncertain.push(format!("ccf_category {cat:?} is not a single category letter"));
            }
        }
        for (field, allowed) in [("paper_type", &rule.paper_types), ("track", &rule.tracks)] {
            let v = s(field);
            if v.is_empty() || allowed.is_empty() || allowed.iter().any(|a| a.eq_ignore_ascii_case(&v)) {
                continue;
            }
            let lower = v.to_lowercase();
            if ["?", "unsure", "unknown", "maybe", "tbd", "\u{5f85}\u{5b9a}", "\u{4e0d}\u{786e}\u{5b9a}"]
                .iter()
                .any(|w| lower.contains(w))
            {
                uncertain.push(format!("{field} {v:?} is uncertain"));
            } else {
                conflicts.push(format!("{field} is {v}, the course accepts {}", allowed.join(" or ")));
            }
        }
        let status = if missing.len() == EVIDENCE_FIELDS.len() {
            "missing"
        } else if !conflicts.is_empty() {
            "conflicting"
        } else if !missing.is_empty() || !uncertain.is_empty() {
            "incomplete"
        } else {
            complete += 1;
            "recorded"
        };
        let id = format!("papers.{key}.evidence");
        d.push(match status {
            "missing" => Diagnostic::unverified(
                "course.evidence_missing",
                format!("no eligibility evidence is recorded for paper {key}"),
            )
            .rule("checks.evidence")
            .id(id)
            .expected(json!(EVIDENCE_FIELDS))
            .repair(
                "Fill [papers.evidence] in mdpack.toml from the official proceedings and the CCF list you used; mdpack never infers acceptance, rank or approval.",
                "project",
            ),
            "conflicting" => Diagnostic::warning(
                "course.evidence_conflict",
                format!("the evidence recorded for paper {key} does not meet the course rule: {}", conflicts.join("; ")),
            )
            .rule("checks.evidence")
            .id(id)
            .observed(json!(conflicts))
            .repair("Check the recorded values against the sources, or choose an eligible core paper.", "project"),
            "incomplete" => {
                let mut why: Vec<String> = missing.iter().map(|m| format!("{m} is empty")).collect();
                why.extend(uncertain.iter().cloned());
                Diagnostic::unverified(
                    "course.evidence_incomplete",
                    format!("evidence for paper {key} is incomplete: {}", why.join("; ")),
                )
                .rule("checks.evidence")
                .id(id)
                .observed(json!(why))
                .repair("Fill the missing fields from the official sources; mark nothing you have not seen.", "project")
            }
            _ => Diagnostic::review(
                "course.evidence_review",
                format!(
                    "confirm the recorded acceptance, paper type, track and CCF category of paper {key} against the cited sources"
                ),
            )
            .rule("checks.evidence")
            .id(id),
        });
        out.push(json!({
            "paper": key,
            "status": status,
            "missing": missing,
            "conflicts": conflicts,
            "uncertain": uncertain,
            "recorded": ev,
            "verified_by_mdpack": false,
        }));
    }
    if rule.required && complete == 0 {
        d.push(
            Diagnostic::unverified(
                "course.no_eligible_paper",
                format!(
                    "no core paper has complete evidence of a {} {} paper at a CCF {} venue",
                    rule.year,
                    rule.paper_types.join(" or "),
                    rule.ccf
                ),
            )
            .rule("checks.evidence")
            .repair(
                "Record the evidence for at least one eligible core paper; a person must confirm it.",
                "project",
            ),
        );
    }
    json!({
        "rule": rule,
        "papers": out,
        "note": "Evidence is what you recorded. mdpack checks it for completeness and consistency only; it never infers acceptance from an arXiv date, rank from an acronym, or approval from rank.",
    })
}

// ---------------------------------------------------------------------------
// Recording

fn recording(
    prep: &Prepared,
    rule: &crate::template::Recording,
    placement: Option<&Value>,
    d: &mut Vec<Diagnostic>,
) -> Value {
    let dir = &prep.project.dir;
    let rel = prep.project.settings.recording.clone().unwrap_or_else(|| DEFAULT_CUES.into());
    let path = dir.join(&rel);
    let limit_ms = (rule.max_seconds * 1000.0).round() as u64;
    let mut out = json!({
        "limit_seconds": cues::seconds(limit_ms),
        "plan_file": rel,
        "deadline": rule.deadline,
        "human_checks": [
            "continuous, real presenter visibility",
            "intelligible audio",
            "legible figures",
            "no camera obstruction throughout the recording",
        ],
    });
    let mut plan = cues::Plan::default();
    if path.is_file() {
        match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| toml::from_str::<cues::Plan>(&t).map_err(|e| e.to_string()))
        {
            Ok(p) => plan = p,
            Err(e) => d.push(
                Diagnostic::error("course.cues_invalid", format!("cannot read the recording plan: {e}"))
                    .source(rel.clone(), None)
                    .repair("Fix the TOML: [[cue]] tables with start, end and title; optional video and [camera].", "project"),
            ),
        }
    } else if prep.project.settings.recording.is_some() {
        d.push(
            Diagnostic::error("course.cues_missing", format!("the recording plan {rel} does not exist"))
                .source(rel.clone(), None),
        );
    } else {
        d.push(
            Diagnostic::unverified(
                "course.recording_unplanned",
                "no recording plan; the planned video length is not checked",
            )
            .rule("checks.recording")
            .repair(
                format!("Write the planned segments to {DEFAULT_CUES} ([[cue]] start, end, title)."),
                "project",
            ),
        );
    }
    out["plan"] = plan_report(&plan, limit_ms, &rel, d);
    match &plan.video {
        Some(v) => out["video"] = video_report(&dir.join(v), v, rule, limit_ms, d),
        None => {
            out["video"] = json!({"kind": "measured", "status": "not_measured"});
            d.push(
                Diagnostic::unverified(
                    "course.recording_unmeasured",
                    "no recording is attached: its length and resolution are not measured, and presenter visibility is unverified",
                )
                .rule("checks.recording")
                .repair("Set video = \"recording/<file>.mp4\" in the recording plan once it is recorded.", "project"),
            );
        }
    }
    if let Some(cam) = &plan.camera {
        out["camera"] = camera_report(cam, &plan, placement, d);
    }
    out
}

/// The cue timeline as JSON, with its diagnostics.
pub fn plan_report(plan: &cues::Plan, limit_ms: u64, file: &str, d: &mut Vec<Diagnostic>) -> Value {
    if plan.cues.is_empty() {
        return json!({"kind": "estimated", "status": "no_cues"});
    }
    let mut list = Vec::new();
    let mut bad = false;
    for (i, c) in plan.cues.iter().enumerate() {
        let idx = i + 1;
        match (cues::parse_time(&c.start), cues::parse_time(&c.end)) {
            (Ok(a), Ok(b)) if b > a => {
                list.push(cues::Cue {
                    index: idx,
                    title: c.title.clone(),
                    start_ms: a,
                    end_ms: b,
                    pages: c.pages.clone(),
                });
            }
            (Ok(a), Ok(b)) => {
                bad = true;
                d.push(
                    Diagnostic::error(
                        "course.cue_order",
                        format!("cue {idx} ends at {} but starts at {}", cues::clock(b), cues::clock(a)),
                    )
                    .source(file.to_owned(), None)
                    .id(format!("cue.{idx}"))
                    .repair("Make each cue end after it starts.", "project"),
                );
            }
            (Err(e), _) | (_, Err(e)) => {
                bad = true;
                d.push(
                    Diagnostic::error("course.cue_time", format!("cue {idx}: {e}"))
                        .source(file.to_owned(), None)
                        .id(format!("cue.{idx}")),
                );
            }
        }
    }
    let t = cues::timeline(list);
    for (a, b) in &t.gaps {
        d.push(
            Diagnostic::warning(
                "course.cue_gap",
                format!("nothing is planned from {} to {}", cues::clock(*a), cues::clock(*b)),
            )
            .source(file.to_owned(), None)
            .observed(json!({"from": cues::seconds(*a), "to": cues::seconds(*b)}))
            .repair("Extend a neighbouring cue or add one for the gap.", "project"),
        );
    }
    for (a, b, ms) in &t.overlaps {
        d.push(
            Diagnostic::warning(
                "course.cue_overlap",
                format!("cues {a} and {b} overlap by {} s", cues::seconds(*ms)),
            )
            .source(file.to_owned(), None)
            .id(format!("cue.{b}"))
            .repair("Start the later cue when the earlier one ends.", "project"),
        );
    }
    let over = t.final_ms > limit_ms;
    if over {
        d.push(
            Diagnostic::error(
                "course.plan_over",
                format!(
                    "the plan ends at {} ({} s), {} s past the {} s limit",
                    cues::clock(t.final_ms),
                    cues::seconds(t.final_ms),
                    cues::seconds(t.final_ms - limit_ms),
                    cues::seconds(limit_ms)
                ),
            )
            .rule("checks.recording.max_seconds")
            .expected(format!("at most {} s", cues::seconds(limit_ms)))
            .observed(cues::seconds(t.final_ms))
            .source(file.to_owned(), None)
            .repair("Shorten or drop a cue; the limit is not rounded.", "project"),
        );
    }
    let margin = if over {
        json!(-(cues::seconds(t.final_ms - limit_ms).as_f64().unwrap_or(0.0)))
    } else {
        cues::seconds(limit_ms - t.final_ms)
    };
    json!({
        "kind": "estimated",
        "status": if bad { "invalid" } else if over { "over" } else { "within" },
        "cues": t.cues.iter().map(|c| json!({
            "index": c.index,
            "title": c.title,
            "start": cues::clock(c.start_ms),
            "end": cues::clock(c.end_ms),
            "seconds": cues::seconds(c.end_ms - c.start_ms),
            "pages": c.pages,
        })).collect::<Vec<_>>(),
        "spoken_seconds": cues::seconds(t.spoken_ms),
        "final_time": cues::clock(t.final_ms),
        "final_seconds": cues::seconds(t.final_ms),
        "margin_seconds": margin,
        "gaps": t.gaps.iter().map(|(a, b)| json!({"from": cues::seconds(*a), "to": cues::seconds(*b)})).collect::<Vec<_>>(),
        "overlaps": t.overlaps.iter().map(|(a, b, ms)| json!({"cues": [a, b], "seconds": cues::seconds(*ms)})).collect::<Vec<_>>(),
    })
}

/// Measured facts about a video file, with its diagnostics.
pub fn video_report(
    path: &Path,
    shown: &str,
    rule: &crate::template::Recording,
    limit_ms: u64,
    d: &mut Vec<Diagnostic>,
) -> Value {
    let info = std::fs::File::open(path).map_err(mp4::Error::Io).and_then(|mut f| mp4::read(&mut f));
    let info = match info {
        Ok(i) => i,
        Err(mp4::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            d.push(
                Diagnostic::unverified(
                    "course.video_missing",
                    format!("{shown} does not exist: the recording is not measured, and presenter visibility is unverified"),
                )
                .source(shown.to_owned(), None)
                .repair("Put the recording at that path or fix the video setting.", "project"),
            );
            return json!({"kind": "measured", "status": "missing", "file": shown});
        }
        Err(e) => {
            d.push(
                Diagnostic::unverified("course.video_unreadable", format!("{shown}: {e}; duration unknown"))
                    .source(shown.to_owned(), None)
                    .repair("Export the recording as an MP4 (H.264 and AAC) and check again.", "project"),
            );
            return json!({"kind": "measured", "status": "unknown", "file": shown, "reason": e.to_string()});
        }
    };
    let mut status = "within";
    let container = if info.is_quicktime() { "quicktime" } else { "mp4" };
    if !rule.container.is_empty() && rule.container != container {
        status = "wrong_container";
        d.push(
            Diagnostic::error(
                "course.video_container",
                format!("{shown} is a {container} file; the course asks for {}", rule.container),
            )
            .rule("checks.recording.container")
            .expected(rule.container.clone())
            .observed(container)
            .repair("Export or remux the recording to MP4.", "project"),
        );
    }
    match info.exceeds(limit_ms) {
        Some(true) => {
            status = "over";
            d.push(
                Diagnostic::error(
                    "course.video_over",
                    format!(
                        "{shown} runs {}, over the {} s limit",
                        info.display().unwrap_or_default(),
                        cues::seconds(limit_ms)
                    ),
                )
                .rule("checks.recording.max_seconds")
                .expected(format!("at most {} s", cues::seconds(limit_ms)))
                .observed(info.display().unwrap_or_default())
                .repair("Trim the recording; the limit is compared exactly, without rounding.", "project"),
            );
        }
        Some(false) => {}
        None => {
            status = "unknown";
            d.push(
                Diagnostic::unverified(
                    "course.video_duration_unknown",
                    format!(
                        "{shown} does not state its duration{}",
                        if info.fragmented { " (fragmented MP4)" } else { "" }
                    ),
                )
                .repair("Export a regular, non-fragmented MP4 so the duration is in its header.", "project"),
            );
        }
    }
    let video = info.video().cloned();
    match &video {
        Some(v) => {
            let short = v.width.min(v.height);
            if !rule.heights.is_empty() && !rule.heights.contains(&short) {
                d.push(
                    Diagnostic::warning(
                        "course.video_resolution",
                        format!(
                            "{shown} is {}x{}; the course asks for {}",
                            v.width,
                            v.height,
                            rule.heights.iter().map(|h| format!("{h}p")).collect::<Vec<_>>().join(" or ")
                        ),
                    )
                    .rule("checks.recording.heights")
                    .observed(format!("{}x{}", v.width, v.height))
                    .repair("Export at 1280x720 or 1920x1080.", "project"),
                );
            }
        }
        None => d.push(Diagnostic::warning("course.video_no_picture", format!("{shown} has no video track"))),
    }
    if !info.has_audio() {
        d.push(Diagnostic::warning("course.video_no_audio", format!("{shown} has no audio track")));
    }
    d.push(
        Diagnostic::review(
            "course.presenter_visibility",
            "watch the whole recording: the presenter is visible throughout, the audio is intelligible, figures are legible and the camera hides nothing important",
        )
        .rule("checks.recording"),
    );
    json!({
        "kind": "measured",
        "status": status,
        "file": shown,
        "container": container,
        "brand": info.major_brand,
        "duration": info.display(),
        "seconds": info.seconds(),
        "timescale": info.timescale,
        "duration_units": info.duration,
        "width": video.as_ref().map(|v| v.width),
        "height": video.as_ref().map(|v| v.height),
        "rotated": video.as_ref().map(|v| v.rotated),
        "audio": info.has_audio(),
        "fragmented": info.fragmented,
    })
}

fn camera_report(
    cam: &cues::Camera,
    plan: &cues::Plan,
    placement: Option<&Value>,
    d: &mut Vec<Diagnostic>,
) -> Value {
    if let Some(p) = cam.problems() {
        d.push(Diagnostic::error("course.camera_invalid", p).repair(
            "Give x, y, width and height as fractions of the page, or set unit = \"pt\".",
            "project",
        ));
        return json!({"status": "invalid"});
    }
    let Some(pl) = placement else {
        d.push(
            Diagnostic::unverified(
                "course.camera_unchecked",
                "the camera rectangle was not checked: no page geometry",
            )
            .repair("Run check or build with PDF output so page geometry exists.", "project"),
        );
        return json!({"status": "unverified", "rectangle": cam});
    };
    let engine = pl["engine"].as_str().unwrap_or("placement map").to_owned();
    let sizes: BTreeMap<usize, (f64, f64)> = pl["pages"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    Some((p["index"].as_u64()? as usize, (p["width"].as_f64()?, p["height"].as_f64()?)))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut pages: Vec<usize> = plan.cues.iter().flat_map(|c| c.pages.iter().copied()).collect();
    pages.sort_unstable();
    pages.dedup();
    if pages.is_empty() {
        pages = sizes.keys().copied().collect();
    }
    let mut hits = Vec::new();
    for e in pl["elements"].as_array().into_iter().flatten() {
        for p in e["placed"].as_array().into_iter().flatten() {
            let Some(page) = p["page"].as_u64().map(|x| x as usize) else { continue };
            let Some(&(w, h)) = sizes.get(&page) else { continue };
            if !pages.contains(&page) {
                continue;
            }
            let r = cam.on_page(w, h);
            let b: Vec<f64> = p["bbox"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_f64).collect())
                .unwrap_or_default();
            if b.len() != 4 || !(b[0] < r[2] && b[2] > r[0] && b[1] < r[3] && b[3] > r[1]) {
                continue;
            }
            let id = e["id"].as_str().or_else(|| e["label"].as_str()).unwrap_or("").to_owned();
            let kind = e["kind"].as_str().unwrap_or("element");
            let file = e["file"].as_str();
            let line = e["line"].as_u64().map(|l| l as usize);
            let what = match (file, line) {
                (Some(f), Some(l)) => format!("the {kind} at {f}:{l}"),
                _ => format!("the {kind} {id}"),
            };
            let mut dg = Diagnostic::warning(
                "course.camera_overlap",
                format!("{what} sits under the camera rectangle on page {page}"),
            );
            if let Some(f) = file {
                dg = dg.source(f.to_owned(), line);
            }
            d.push(
                dg
                .id(id.clone())
                .placed(page, BBox { x: b[0], y: b[1], w: b[2] - b[0], h: b[3] - b[1] }, &engine)
                .observed(json!({"bbox": b, "camera": r}))
                .repair(
                    "Move the camera to an empty corner while this page is shown, or keep that area of the page empty.",
                    "project",
                ),
            );
            hits.push(json!({"id": id, "page": page, "bbox": b}));
        }
    }
    json!({
        "status": if hits.is_empty() { "clear" } else { "overlap" },
        "rectangle": cam,
        "pages": pages,
        "overlaps": hits,
    })
}

// ---------------------------------------------------------------------------
// The `course` command

/// `mdpack course [check] [DIR] [--out-dir OUT] --json`: the course report alone.
/// `mdpack course --video FILE [--max-seconds 180] --json`: one recording.
/// `mdpack course --cues FILE [--max-seconds 180] --json`: one cue plan.
pub fn run(a: &Args) -> Result<Envelope, Failure> {
    a.known(&["video", "cues", "max-seconds", "out-dir", "mode", "final", "draft"])
        .map_err(Failure::Usage)?;
    // `course check DIR` and `course DIR` are the same command.
    let positional: &[String] = match a.positional.split_first() {
        Some((first, rest)) if first == "check" => rest,
        _ => &a.positional,
    };
    let max = match a.get("max-seconds") {
        Some(v) => v
            .parse::<f64>()
            .ok()
            .filter(|x| *x > 0.0 && x.is_finite())
            .ok_or_else(|| Failure::Usage(format!("--max-seconds {v:?} is not a positive number")))?,
        None => 180.0,
    };
    let limit_ms = (max * 1000.0).round() as u64;
    if a.get("video").is_some() || a.get("cues").is_some() {
        if !positional.is_empty() {
            return Err(Failure::Usage("give a project directory or --video/--cues, not both".into()));
        }
        let mut d = Vec::new();
        let mut data = json!({"limit_seconds": cues::seconds(limit_ms)});
        if let Some(c) = a.get("cues") {
            let text = std::fs::read_to_string(c).map_err(|e| {
                Failure::Diag(Diagnostic::error("course.cues_missing", format!("{c}: {e}")), exit::FAILED)
            })?;
            let plan: cues::Plan = toml::from_str(&text).map_err(|e| {
                Failure::Diag(Diagnostic::error("course.cues_invalid", format!("{c}: {e}")), exit::FAILED)
            })?;
            data["plan"] = plan_report(&plan, limit_ms, c, &mut d);
        }
        if let Some(v) = a.get("video") {
            let rule = crate::template::Recording {
                max_seconds: max,
                container: "mp4".into(),
                heights: vec![720, 1080],
                deadline: None,
            };
            data["video"] = video_report(Path::new(v), v, &rule, limit_ms, &mut d);
        }
        let e = Envelope::new("course", data, d);
        return Ok(if e.tally.errors > 0 { e.with_exit(exit::FAILED) } else { e });
    }
    if positional.len() > 1 {
        return Err(Failure::Usage("expected one project directory".into()));
    }
    let dir = PathBuf::from(positional.first().map_or(".", String::as_str));
    let mode = match (a.flag("final"), a.flag("draft"), a.get("mode")) {
        (true, _, _) | (_, _, Some("final")) => Some(Mode::Final),
        (_, true, _) | (_, _, Some("draft")) => Some(Mode::Draft),
        (_, _, Some(m)) => return Err(Failure::Usage(format!("--mode {m:?} is not draft or final"))),
        _ => None,
    };
    let prep = crate::build::prepare(&dir, mode).map_err(|d| Failure::Diag(d, exit::FAILED))?;
    let out_dir = a.get("out-dir").map_or_else(|| dir.join("out"), PathBuf::from);
    let placement = placement_from(&prep, &out_dir);
    let Some((data, d)) = project_checks_with(&prep, placement.as_ref()) else {
        return Ok(Envelope::new(
            "course",
            json!({"template": prep.project.template.as_ref().map(|t| t.info.id.clone()), "checks": "none"}),
            vec![Diagnostic::info("course.none", "this project's template defines no course checks")],
        ));
    };
    let e = Envelope::new("course", data, d);
    Ok(if prep.mode == Mode::Final && e.tally.errors > 0 { e.with_exit(exit::FAILED) } else { e })
}

/// The placement map a previous build wrote next to its outputs.
fn placement_from(prep: &Prepared, out_dir: &Path) -> Option<Value> {
    let name = prep.project.settings.output.clone().unwrap_or_else(|| "report".into());
    let p = out_dir.join(".mdpack").join(format!("{name}.placement.json"));
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}
