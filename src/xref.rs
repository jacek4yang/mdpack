//! One numbering and reference model for a project build.
//!
//! The resolver reads the assembled Markdown, numbers headings, figures,
//! tables, equations and citations, and rewrites labels and references into
//! links with the reserved `mdpack:` scheme. Both writers understand them:
//! the DOCX writer turns them into bookmarks, `SEQ` and `REF` fields with
//! cached results, the PDF writer into labels and internal links. Numbers are
//! therefore resolved before either output is written, and forward references
//! work.
//!
//! Syntax (Pandoc-compatible where Pandoc has one):
//!
//! * `# Heading {#sec:intro}`, references `@sec:intro`;
//! * `![Caption](a.png){#fig:arch}` or a `Figure: Caption {#fig:arch}` line
//!   right after an image or diagram, references `@fig:arch`;
//! * `Table: Caption {#tbl:cost}` right before or after a table, `@tbl:cost`;
//! * `\label{eq:loss}` inside display math, `@eq:loss`;
//! * citations `[@key]`, `[@a; @b]`, resolved against the bibliography.
//!
//! Code blocks, inline code and math are never rewritten.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use serde::Serialize;

use crate::agent::Diagnostic;

/// How figures, tables and equations count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scheme {
    /// Count per chapter (`2-1`) rather than through the document (`5`).
    pub chapter_figures: bool,
    pub chapter_tables: bool,
    pub chapter_equations: bool,
    pub separator: String,
    /// Number display equations without a label too.
    pub all_equations: bool,
    pub zh: bool,
    /// Citation numbers as superscript.
    pub superscript_citations: bool,
}

impl Default for Scheme {
    fn default() -> Self {
        Self {
            chapter_figures: false,
            chapter_tables: false,
            chapter_equations: false,
            separator: "-".into(),
            all_equations: false,
            zh: true,
            superscript_citations: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Section,
    Figure,
    Table,
    Equation,
    Citation,
}

impl Kind {
    fn from_prefix(p: &str) -> Option<Self> {
        Some(match p {
            "sec" => Kind::Section,
            "fig" => Kind::Figure,
            "tbl" => Kind::Table,
            "eq" => Kind::Equation,
            _ => return None,
        })
    }
}

/// A numbered thing that can be referred to.
#[derive(Debug, Clone, Serialize)]
pub struct Target {
    pub kind: Kind,
    /// The label as written, `fig:arch`.
    pub label: String,
    /// The number, `2-1`.
    pub number: String,
    /// What a reference prints, `图 2-1`.
    pub text: String,
    /// Word bookmark name.
    pub bookmark: String,
    /// Line in the assembled source (0-based).
    pub line: usize,
    pub caption: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Citation {
    pub key: String,
    pub number: usize,
    pub uses: usize,
    pub first_line: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Reference {
    pub label: String,
    pub line: usize,
    pub resolved: bool,
}

/// The rewritten source and everything that was numbered.
#[derive(Debug, Default)]
pub struct Resolved {
    pub markdown: String,
    /// Assembled-source line of every output line.
    pub lines: Vec<usize>,
    pub targets: BTreeMap<String, Target>,
    pub citations: Vec<Citation>,
    pub references: Vec<Reference>,
    /// Problems with the assembled-source line they belong to.
    pub problems: Vec<(usize, Diagnostic)>,
}

impl Resolved {
    pub fn cited_keys(&self) -> Vec<&str> {
        let mut v: Vec<&Citation> = self.citations.iter().collect();
        v.sort_by_key(|c| c.number);
        v.into_iter().map(|c| c.key.as_str()).collect()
    }
}

/// Word bookmark names are at most 40 characters of letters, digits and `_`.
pub fn bookmark(kind: &str, label: &str) -> String {
    let clean: String = label.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let name = format!("_mdp_{kind}_{clean}");
    if name.len() <= 40 && label.is_ascii() {
        name
    } else {
        format!("_mdp_{kind}_{:016x}", fnv(label.as_bytes()))
    }
}

pub fn equation_bookmark(label: &str) -> String {
    bookmark("eq", label.strip_prefix("eq:").unwrap_or(label))
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Escapes text for use inside Markdown link text or a paragraph.
pub fn escape_md(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '$' | '|' | '~' | '^' | '@') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[derive(Default)]
struct Counters {
    chapter: usize,
    appendix: Option<char>,
    figure: (usize, usize),
    table: (usize, usize),
    equation: (usize, usize),
}

impl Counters {
    fn chapter_text(&self) -> Option<String> {
        if let Some(a) = self.appendix {
            return Some(a.to_string());
        }
        (self.chapter > 0).then(|| self.chapter.to_string())
    }

    fn next(&mut self, kind: Kind, scheme: &Scheme) -> String {
        let (chapter_mode, slot) = match kind {
            Kind::Figure => (scheme.chapter_figures, &mut self.figure),
            Kind::Table => (scheme.chapter_tables, &mut self.table),
            _ => (scheme.chapter_equations, &mut self.equation),
        };
        slot.0 += 1;
        slot.1 += 1;
        let chapter = self
            .appendix
            .map(|a| a.to_string())
            .or_else(|| (self.chapter > 0).then(|| self.chapter.to_string()));
        match chapter {
            Some(c) if chapter_mode => format!("{c}{}{}", scheme.separator, slot.1),
            _ => slot.0.to_string(),
        }
    }

    fn new_chapter(&mut self, appendix: bool) {
        if appendix {
            self.appendix = Some(match self.appendix {
                None => 'A',
                Some(c) => char::from_u32(c as u32 + 1).unwrap_or('Z'),
            });
        } else {
            self.chapter += 1;
        }
        self.figure.1 = 0;
        self.table.1 = 0;
        self.equation.1 = 0;
    }
}

/// Lines of the source with the parts that must not be rewritten marked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    Text,
    Fence,
    Math,
}

fn classify(lines: &[&str]) -> Vec<LineKind> {
    let mut out = Vec::with_capacity(lines.len());
    let mut fence: Option<(char, usize)> = None;
    let mut math = false;
    for line in lines {
        let t = line.trim_start();
        if let Some((c, n)) = fence {
            out.push(LineKind::Fence);
            let run = t.chars().take_while(|x| *x == c).count();
            if run >= n && t[run * c.len_utf8()..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if math {
            out.push(LineKind::Math);
            if t.trim_end().ends_with("$$") {
                math = false;
            }
            continue;
        }
        let c = t.chars().next().unwrap_or(' ');
        if c == '`' || c == '~' {
            let run = t.chars().take_while(|x| *x == c).count();
            if run >= 3 {
                fence = Some((c, run));
                out.push(LineKind::Fence);
                continue;
            }
        }
        if let Some(rest) = t.strip_prefix("$$") {
            math = !rest.trim_end().ends_with("$$") || rest.trim().is_empty();
            out.push(LineKind::Math);
            continue;
        }
        out.push(LineKind::Text);
    }
    out
}

/// A heading line: level and text.
fn heading(line: &str) -> Option<(usize, &str)> {
    let t = line.trim_start();
    if line.len() - t.len() > 3 {
        return None;
    }
    let level = t.chars().take_while(|c| *c == '#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &t[level..];
    if !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return None;
    }
    Some((level, rest.trim().trim_end_matches('#').trim_end()))
}

/// `text {#kind:id}` at the end: returns text and label.
fn trailing_label(text: &str) -> Option<(&str, &str)> {
    let t = text.trim_end();
    let body = t.strip_suffix('}')?;
    let open = body.rfind("{#")?;
    let label = &body[open + 2..];
    if label.is_empty() || !label.chars().all(|c| c.is_alphanumeric() || matches!(c, ':' | '-' | '_' | '.')) {
        return None;
    }
    Some((t[..open].trim_end(), label))
}

/// `Table: caption`, `表：caption`, `Figure: caption`, `图：caption`.
fn caption_line(line: &str) -> Option<(Kind, &str)> {
    let t = line.trim();
    for (prefix, kind) in [
        ("Table:", Kind::Table),
        ("表:", Kind::Table),
        ("表：", Kind::Table),
        ("Figure:", Kind::Figure),
        ("图:", Kind::Figure),
        ("图：", Kind::Figure),
    ] {
        if let Some(rest) = t.strip_prefix(prefix) {
            return Some((kind, rest.trim()));
        }
    }
    None
}

fn is_image_line(line: &str) -> bool {
    let t = line.trim();
    (t.starts_with("![") && (t.ends_with(')') || t.ends_with('}')))
        || (t.starts_with("<img") && t.ends_with('>'))
}

fn is_table_line(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|') || (t.contains('|') && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')))
}

fn unnumbered(text: &str) -> bool {
    crate::docx::numbering::unnumbered_section(text)
}

fn appendix(text: &str) -> bool {
    let t = text.trim().to_lowercase();
    t.starts_with("附录") || t.starts_with("appendix")
}

/// Resolves labels and references. `bib_keys` are the keys of the
/// bibliography; citations of other keys are errors.
/// The defined label of the same kind closest to a mistyped one, when it is
/// close enough to be a typo (at most two edits, and fewer than half the name).
fn nearest_label<T>(label: &str, targets: &BTreeMap<String, T>) -> Option<String> {
    let prefix = label.split_once(':').map(|(p, _)| p)?;
    targets
        .keys()
        .filter(|k| k.split_once(':').is_some_and(|(p, _)| p == prefix))
        .map(|k| (edits(label, k), k))
        .filter(|(d, k)| *d <= 2 && *d * 2 < k.chars().count().saturating_sub(prefix.len() + 1).max(1))
        .min()
        .map(|(_, k)| k.clone())
}

/// Levenshtein distance by characters, with an adjacent swap counted as one edit.
fn edits(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    d[a.len()][b.len()]
}

pub fn resolve(source: &str, scheme: &Scheme, bib_keys: &[String]) -> Resolved {
    let lines: Vec<&str> = source.split('\n').collect();
    let kinds = classify(&lines);
    let mut res = Resolved::default();
    let mut counters = Counters::default();
    let names = Names::new(scheme.zh);

    // Pass 1: number everything and remember the rewritten definition lines.
    let mut rewrites: HashMap<usize, String> = HashMap::new();
    let mut inserts_after: HashMap<usize, String> = HashMap::new();
    let mut targets: BTreeMap<String, Target> = BTreeMap::new();
    let mut prev_nonblank: Option<usize> = None;
    let mut pending_figure: Option<usize> = None; // line of an image or diagram end
    let mut in_diagram_fence = false;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        match kinds[i] {
            LineKind::Fence => {
                let t = line.trim_start();
                if !in_diagram_fence && (t.starts_with("```") || t.starts_with("~~~")) {
                    let lang = t.trim_start_matches(['`', '~']).trim().to_lowercase();
                    in_diagram_fence =
                        crate::diagram::is_diagram(lang.split_whitespace().next().unwrap_or(""));
                    if !in_diagram_fence {
                        in_diagram_fence = false;
                    }
                } else if in_diagram_fence && (i + 1 == lines.len() || kinds[i + 1] != LineKind::Fence) {
                    pending_figure = Some(i);
                    in_diagram_fence = false;
                }
                if !in_diagram_fence && !matches!(pending_figure, Some(p) if p == i) {
                    pending_figure = None;
                }
                prev_nonblank = Some(i);
                i += 1;
                continue;
            }
            LineKind::Math => {
                let start = i;
                let mut end = i;
                while end + 1 < lines.len()
                    && kinds[end + 1] == LineKind::Math
                    && !closes_math(&lines[start..=end])
                {
                    end += 1;
                }
                let block = lines[start..=end].join("\n");
                if let Some((text, target)) = equation(&block, start, &mut counters, scheme, &names, &mut res)
                {
                    for (k, l) in text.split('\n').enumerate() {
                        rewrites.insert(start + k, l.to_owned());
                    }
                    if let Some(t) = target
                        && targets.insert(t.label.clone(), t.clone()).is_some()
                    {
                        res.problems.push((start, duplicate(&t.label)));
                    }
                }
                pending_figure = None;
                prev_nonblank = Some(end);
                i = end + 1;
                continue;
            }
            LineKind::Text => {}
        }
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        if let Some((level, text)) = heading(line) {
            pending_figure = None;
            let (title, label) = match trailing_label(text) {
                Some((t, l)) => (t, Some(l)),
                None => (text, None),
            };
            if level == 1 && !unnumbered(title) {
                counters.new_chapter(false);
            } else if level == 1 && appendix(title) {
                counters.new_chapter(true);
            }
            if let Some(label) = label {
                let kind_ok = label.starts_with("sec:");
                if !kind_ok {
                    res.problems.push((i, bad_label(label, "sec:")));
                }
                let name = bookmark("sec", label.strip_prefix("sec:").unwrap_or(label));
                let hashes = "#".repeat(level);
                rewrites.insert(i, format!("{hashes} [{}](mdpack:mark:{name})", title));
                let number = section_number(level, &counters, title);
                let target = Target {
                    kind: Kind::Section,
                    label: label.to_owned(),
                    text: names.section(level, &number, title),
                    number,
                    bookmark: name,
                    line: i,
                    caption: title.to_owned(),
                };
                if targets.insert(label.to_owned(), target).is_some() {
                    res.problems.push((i, duplicate(label)));
                }
            }
            prev_nonblank = Some(i);
            i += 1;
            continue;
        }
        // Figure with its label on the image: ![Caption](a.png){#fig:x}
        if is_image_line(line) {
            if let Some((img, label)) = trailing_label(line)
                && label.starts_with("fig:")
            {
                let caption = image_alt(img).unwrap_or_default();
                let number = counters.next(Kind::Figure, scheme);
                let name = bookmark("fig", &label[4..]);
                let cap = format!(
                    "[{} {number}](mdpack:seq:{}:{name})\u{3000}{}",
                    names.figure, names.figure, caption
                );
                rewrites.insert(i, img.to_owned());
                inserts_after.insert(i, cap);
                let t = Target {
                    kind: Kind::Figure,
                    label: label.to_owned(),
                    text: format!("{} {number}", names.figure),
                    number,
                    bookmark: name,
                    line: i,
                    caption: caption.to_owned(),
                };
                if targets.insert(label.to_owned(), t).is_some() {
                    res.problems.push((i, duplicate(label)));
                }
                pending_figure = None;
                prev_nonblank = Some(i);
                i += 1;
                continue;
            }
            pending_figure = Some(i);
            prev_nonblank = Some(i);
            i += 1;
            continue;
        }
        if let Some((kind, rest)) = caption_line(line) {
            let (caption, label) = match trailing_label(rest) {
                Some((c, l)) => (c, Some(l)),
                None => (rest, None),
            };
            let near_table = |j: Option<usize>| j.is_some_and(|j| is_table_line(lines[j]));
            let next_nonblank = (i + 1..lines.len()).find(|&j| !lines[j].trim().is_empty());
            let fits = match kind {
                Kind::Figure => pending_figure.is_some(),
                _ => near_table(prev_nonblank) || near_table(next_nonblank),
            };
            if !fits {
                let what = if kind == Kind::Figure { "an image or diagram" } else { "a table" };
                res.problems.push((
                    i,
                    Diagnostic::warning(
                        "xref.caption_detached",
                        format!("caption is not next to {what}; kept as text"),
                    )
                    .repair(
                        "Put the caption line directly after the image or directly before the table.",
                        "source",
                    ),
                ));
            } else {
                let number = counters.next(kind, scheme);
                let (word, pre) =
                    if kind == Kind::Figure { (names.figure, "fig") } else { (names.table, "tbl") };
                let lbl = label.map(str::to_owned).unwrap_or_else(|| format!("{pre}:auto-{number}"));
                if let Some(l) = label
                    && !l.starts_with(&format!("{pre}:"))
                {
                    res.problems.push((i, bad_label(l, &format!("{pre}:"))));
                }
                let name = bookmark(pre, lbl.split_once(':').map_or(lbl.as_str(), |x| x.1));
                rewrites.insert(i, format!("[{word} {number}](mdpack:seq:{word}:{name})\u{3000}{caption}"));
                let t = Target {
                    kind,
                    label: lbl.clone(),
                    text: format!("{word} {number}"),
                    number,
                    bookmark: name,
                    line: i,
                    caption: caption.to_owned(),
                };
                if targets.insert(lbl.clone(), t).is_some() {
                    res.problems.push((i, duplicate(&lbl)));
                }
            }
            pending_figure = None;
            prev_nonblank = Some(i);
            i += 1;
            continue;
        }
        pending_figure = None;
        prev_nonblank = Some(i);
        i += 1;
    }

    // Pass 2: references and citations in text lines.
    let mut cite_numbers: HashMap<String, usize> = HashMap::new();
    let mut cite_uses: Vec<Citation> = Vec::new();
    let known: std::collections::HashSet<&str> = bib_keys.iter().map(String::as_str).collect();
    let mut out = String::with_capacity(source.len() + 1024);
    for (n, line) in lines.iter().enumerate() {
        let base = rewrites.get(&n).map_or(*line, String::as_str);
        let text = if kinds[n] == LineKind::Text && !rewrites.contains_key(&n) || heading(line).is_some() {
            references(base, n, &targets, &mut res, &mut cite_numbers, &mut cite_uses, &known, scheme, &names)
        } else if kinds[n] == LineKind::Text && rewrites.contains_key(&n) {
            // Captions may contain references and citations too.
            references(base, n, &targets, &mut res, &mut cite_numbers, &mut cite_uses, &known, scheme, &names)
        } else {
            base.to_owned()
        };
        out.push_str(&text);
        res.lines.push(n);
        if let Some(extra) = inserts_after.get(&n) {
            out.push_str("\n\n");
            res.lines.push(n);
            let extra = references(
                extra,
                n,
                &targets,
                &mut res,
                &mut cite_numbers,
                &mut cite_uses,
                &known,
                scheme,
                &names,
            );
            out.push_str(&extra);
            res.lines.push(n);
        }
        if n + 1 < lines.len() {
            out.push('\n');
        }
    }
    res.markdown = out;
    res.targets = targets;
    res.citations = cite_uses;
    res
}

fn closes_math(block: &[&str]) -> bool {
    let joined = block.join("\n");
    let t = joined.trim();
    t.len() >= 4 && t.starts_with("$$") && t.ends_with("$$")
}

fn duplicate(label: &str) -> Diagnostic {
    Diagnostic::error("xref.duplicate_label", format!("label {label} is defined more than once"))
        .id(label)
        .repair("Rename one of the labels; every label must be unique in the project.", "source")
}

fn bad_label(label: &str, want: &str) -> Diagnostic {
    Diagnostic::warning("xref.label_prefix", format!("label {label} should start with {want}"))
        .expected(want)
        .observed(label)
        .repair(
            format!("Rename the label to {want}{}.", label.split_once(':').map_or(label, |x| x.1)),
            "source",
        )
}

fn image_alt(img: &str) -> Option<&str> {
    let t = img.trim();
    let start = t.find("![")? + 2;
    let end = t[start..].find("](")? + start;
    Some(&t[start..end])
}

fn section_number(level: usize, c: &Counters, title: &str) -> String {
    if unnumbered(title) {
        return String::new();
    }
    if level == 1 { c.chapter_text().unwrap_or_default() } else { String::new() }
}

struct Names {
    zh: bool,
    figure: &'static str,
    table: &'static str,
}

impl Names {
    fn new(zh: bool) -> Self {
        if zh {
            Self { zh, figure: "图", table: "表" }
        } else {
            Self { zh, figure: "Figure", table: "Table" }
        }
    }

    fn section(&self, level: usize, number: &str, title: &str) -> String {
        match (self.zh, level, number.is_empty()) {
            (true, 1, false) => format!("第{number}章"),
            (false, 1, false) => format!("Chapter {number}"),
            (true, _, _) => format!("“{title}”"),
            (false, _, _) => format!("\u{201C}{title}\u{201D}"),
        }
    }

    fn equation(&self) -> &'static str {
        if self.zh { "式" } else { "Eq. " }
    }
}

/// Numbers a display equation; returns the rewritten block and its target.
fn equation(
    block: &str,
    line: usize,
    counters: &mut Counters,
    scheme: &Scheme,
    names: &Names,
    res: &mut Resolved,
) -> Option<(String, Option<Target>)> {
    let labels = macro_args(block, "label");
    let tags = macro_args(block, "tag");
    let suppressed = block.contains("\\nonumber") || block.contains("\\notag") || block.contains("*}");
    if labels.len() > 1 {
        res.problems.push((
            line,
            Diagnostic::warning(
                "math.row_labels",
                "a display block with several labels gets one number in Word and PDF",
            )
            .observed(labels.join(", "))
            .repair(
                "Split the block into one display equation per numbered line, or keep one label.",
                "source",
            ),
        ));
    }
    let label = labels.first().cloned();
    if label.is_none() && !scheme.all_equations {
        return None;
    }
    if suppressed && tags.is_empty() {
        return None;
    }
    let number = match tags.first() {
        Some(t) => t.clone(),
        None => counters.next(Kind::Equation, scheme),
    };
    let text = if tags.is_empty() {
        // Before the closing $$, so the tag belongs to the last line of a derivation.
        let close = block.rfind("$$").unwrap_or(block.len());
        let mut s = String::with_capacity(block.len() + 16);
        s.push_str(&block[..close]);
        let _ = write!(s, " \\tag{{{number}}}");
        s.push_str(&block[close..]);
        s
    } else {
        block.to_owned()
    };
    let target = label.map(|l| Target {
        kind: Kind::Equation,
        bookmark: equation_bookmark(&l),
        text: format!("{}({number})", names.equation()),
        number: number.clone(),
        label: l,
        line,
        caption: String::new(),
    });
    Some((text, target))
}

fn macro_args(text: &str, name: &str) -> Vec<String> {
    let needle = format!("\\{name}{{");
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(&needle) {
        let after = &rest[i + needle.len()..];
        let Some(end) = after.find('}') else { break };
        out.push(after[..end].trim().to_owned());
        rest = &after[end..];
    }
    out
}

/// Rewrites `@kind:label` references and `[@key]` citations in one line,
/// leaving code spans and inline math alone.
#[allow(clippy::too_many_arguments)]
fn references(
    line: &str,
    n: usize,
    targets: &BTreeMap<String, Target>,
    res: &mut Resolved,
    cite_numbers: &mut HashMap<String, usize>,
    cite_uses: &mut Vec<Citation>,
    known: &std::collections::HashSet<&str>,
    scheme: &Scheme,
    names: &Names,
) -> String {
    if !line.contains('@') {
        return line.to_owned();
    }
    let mut out = String::with_capacity(line.len() + 64);
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut prev: char = ' ';
    while i < line.len() {
        let c = line[i..].chars().next().unwrap_or(' ');
        // Code spans.
        if c == '`' {
            let run = line[i..].chars().take_while(|x| *x == '`').count();
            let fence = &line[i..i + run];
            if let Some(end) = line[i + run..].find(fence) {
                let stop = i + run + end + run;
                out.push_str(&line[i..stop]);
                i = stop;
                prev = '`';
                continue;
            }
        }
        // Inline math.
        if c == '$'
            && prev != '\\'
            && let Some(end) = line[i + 1..].find('$')
        {
            let stop = i + 1 + end + 1;
            out.push_str(&line[i..stop]);
            i = stop;
            prev = '$';
            continue;
        }
        if c == '\\' && i + 1 < line.len() {
            let next = line[i + 1..].chars().next().unwrap_or(' ');
            out.push(c);
            out.push(next);
            i += 1 + next.len_utf8();
            prev = next;
            continue;
        }
        // Citation group: [@a; @b]
        if c == '['
            && line[i..].starts_with("[@")
            && let Some(end) = line[i..].find(']')
        {
            let inner = &line[i + 1..i + end];
            let keys: Vec<&str> =
                inner.split([';', ',']).map(str::trim).filter_map(|k| k.strip_prefix('@')).collect();
            let looks = !keys.is_empty()
                && keys
                    .iter()
                    .all(|k| !k.is_empty() && k.chars().all(|c| c.is_alphanumeric() || "_-:.".contains(c)))
                && !line[i + end + 1..].starts_with('(');
            if looks && keys.iter().all(|k| !k.contains(':') || !targets.contains_key(*k)) {
                out.push_str(&citation(&keys, n, res, cite_numbers, cite_uses, known, scheme));
                i += end + 1;
                prev = ']';
                continue;
            }
        }
        // Cross-reference: @fig:x
        if c == '@' && !(prev.is_ascii_alphanumeric() || prev == '_' || prev == '.') {
            let rest = &line[i + 1..];
            let len = rest
                .char_indices()
                .find(|(_, c)| !(c.is_alphanumeric() || matches!(c, ':' | '-' | '_' | '.')))
                .map_or(rest.len(), |(j, _)| j);
            let mut label = &rest[..len];
            label = label.trim_end_matches(['.', ':', '-']);
            if let Some((prefix, _)) = label.split_once(':')
                && let Some(kind) = Kind::from_prefix(prefix)
            {
                match targets.get(label) {
                    Some(t) => {
                        out.push_str(&reference_link(t, names));
                        res.references.push(Reference { label: label.to_owned(), line: n, resolved: true });
                    }
                    None => {
                        let _ = kind;
                        let near = nearest_label(label, targets);
                        let mut d = Diagnostic::error(
                            "xref.missing_label",
                            format!("reference to undefined label {label}"),
                        )
                        .id(label)
                        .observed(label);
                        d = match &near {
                            Some(near) => d.expected(near.as_str()).repair(
                                format!("Did you mean {near}? Change the reference to @{near}, or define {label}."),
                                "source",
                            ),
                            None => d.repair(
                                format!("Define {label} or correct the reference; nothing is numbered until it exists."),
                                "source",
                            ),
                        };
                        res.problems.push((n, d));
                        res.references.push(Reference { label: label.to_owned(), line: n, resolved: false });
                        let _ = write!(out, "**??{}**", escape_md(label));
                    }
                }
                i += 1 + label.len();
                prev = 'x';
                continue;
            }
        }
        out.push(c);
        prev = c;
        i += c.len_utf8();
        let _ = bytes;
    }
    out
}

fn reference_link(t: &Target, names: &Names) -> String {
    match t.kind {
        Kind::Figure | Kind::Table => {
            let word = if t.kind == Kind::Figure { names.figure } else { names.table };
            format!("{word}\u{A0}[{}](mdpack:ref:{})", t.number, t.bookmark)
        }
        Kind::Equation => format!("{}[({})](mdpack:ref:{})", names.equation(), t.number, t.bookmark),
        Kind::Section => format!("[{}](mdpack:link:{})", escape_md(&t.text), t.bookmark),
        Kind::Citation => t.text.clone(),
    }
}

fn citation(
    keys: &[&str],
    n: usize,
    res: &mut Resolved,
    numbers: &mut HashMap<String, usize>,
    uses: &mut Vec<Citation>,
    known: &std::collections::HashSet<&str>,
    scheme: &Scheme,
) -> String {
    let mut nums: Vec<(usize, String)> = Vec::new();
    for key in keys {
        if !known.contains(key) {
            res.problems.push((
                n,
                Diagnostic::error("cite.unknown_key", format!("citation key {key} is not in the bibliography"))
                    .id(*key)
                    .repair("Add the entry to the bibliography file or correct the key. mdpack never invents metadata.", "source"),
            ));
            nums.push((usize::MAX, (*key).to_owned()));
            continue;
        }
        let next = numbers.len() + 1;
        let num = *numbers.entry((*key).to_owned()).or_insert(next);
        if num == next {
            uses.push(Citation { key: (*key).to_owned(), number: num, uses: 0, first_line: n });
        }
        if let Some(c) = uses.iter_mut().find(|c| c.key == *key) {
            c.uses += 1;
        }
        nums.push((num, bookmark("ref", key)));
    }
    nums.sort_by_key(|x| x.0);
    nums.dedup_by_key(|x| x.0);
    // Compress runs of three or more: 1-3.
    let mut parts: Vec<String> = Vec::new();
    let mut j = 0;
    while j < nums.len() {
        let (a, ref name) = nums[j];
        if a == usize::MAX {
            parts.push(format!("**?{}**", escape_md(name)));
            j += 1;
            continue;
        }
        let mut k = j;
        while k + 1 < nums.len() && nums[k + 1].0 == nums[k].0 + 1 {
            k += 1;
        }
        let link = |x: usize, name: &str| format!("[{x}](mdpack:ref:{name})");
        if k >= j + 2 {
            parts.push(format!("{}-{}", link(a, name), link(nums[k].0, &nums[k].1)));
        } else {
            for (x, name) in &nums[j..=k] {
                parts.push(link(*x, name));
            }
        }
        j = k + 1;
    }
    let inner = format!("\\[{}\\]", parts.join(", "));
    if scheme.superscript_citations { format!("<sup>{inner}</sup>") } else { inner }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mistyped_label_suggests_the_near_one() {
        let mut t = BTreeMap::new();
        for l in ["eq:memory", "eq:cost", "fig:memory"] {
            t.insert(l.to_owned(), ());
        }
        assert_eq!(nearest_label("eq:memroy", &t).as_deref(), Some("eq:memory"));
        assert_eq!(nearest_label("eq:cots", &t).as_deref(), Some("eq:cost"));
        assert_eq!(nearest_label("eq:missing", &t), None);
        assert_eq!(nearest_label("tbl:memory", &t), None);
        assert_eq!(nearest_label("eq:co", &t), None);
    }

    #[test]
    fn numbers_and_references_resolve_forward() {
        let src = "See @fig:a and @tbl:t and @eq:e [@k1; @k2].\n\n# 绪论\n\n![Arch](a.png){#fig:a}\n\nTable: Costs {#tbl:t}\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n$$\nx = 1 \\label{eq:e}\n$$\n\n`@fig:a` stays\n";
        let scheme = Scheme {
            chapter_figures: true,
            chapter_tables: true,
            chapter_equations: true,
            ..Scheme::default()
        };
        let r = resolve(src, &scheme, &["k1".into(), "k2".into()]);
        assert!(r.problems.is_empty(), "{:?}", r.problems);
        assert_eq!(r.targets["fig:a"].number, "1-1");
        assert_eq!(r.targets["tbl:t"].number, "1-1");
        assert_eq!(r.targets["eq:e"].number, "1-1");
        assert!(r.markdown.contains("图\u{A0}[1-1](mdpack:ref:_mdp_fig_a)"));
        assert!(r.markdown.contains("[图 1-1](mdpack:seq:图:_mdp_fig_a)\u{3000}Arch"));
        assert!(r.markdown.contains("\\tag{1-1}"));
        assert!(
            r.markdown.contains("<sup>\\[[1](mdpack:ref:_mdp_ref_k1), [2](mdpack:ref:_mdp_ref_k2)\\]</sup>")
        );
        assert!(r.markdown.contains("`@fig:a` stays"));
        assert_eq!(r.cited_keys(), ["k1", "k2"]);
    }

    #[test]
    fn missing_and_duplicate_labels_are_reported() {
        let src = "@fig:x [@nope]\n\n![A](a.png){#fig:y}\n\n![B](b.png){#fig:y}\n";
        let r = resolve(src, &Scheme::default(), &[]);
        let codes: Vec<&str> = r.problems.iter().map(|(_, d)| d.code.as_str()).collect();
        assert!(codes.contains(&"xref.missing_label"));
        assert!(codes.contains(&"cite.unknown_key"));
        assert!(codes.contains(&"xref.duplicate_label"));
    }

    #[test]
    fn citation_ranges_compress() {
        let src = "[@a] [@b] [@c] [@a; @b; @c]\n";
        let r = resolve(
            src,
            &Scheme { superscript_citations: false, ..Scheme::default() },
            &["a".into(), "b".into(), "c".into()],
        );
        assert!(
            r.markdown.ends_with("\\[[1](mdpack:ref:_mdp_ref_a)-[3](mdpack:ref:_mdp_ref_c)\\]\n"),
            "{}",
            r.markdown
        );
    }
}
