//! In-process PDF output.
//!
//! The resolved project is written as Typst source (see [`writer`]), laid out
//! by the Typst compiler linked into mdpack, and exported with `typst-pdf`.
//! Nothing runs outside the process: the compiler's world serves the generated
//! source and the registered assets only, so it never reads other files,
//! downloads packages or fetches anything.
//!
//! After layout the frames are walked once to build the placement map that
//! agents use to find a block on a page, and to measure what can go wrong on
//! paper: a cover that spills, a caption parted from its figure, text past the
//! margin, a glyph the font lacks.

pub mod fonts;
pub mod writer;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde_json::{Value, json};
use typst::diag::{FileError, FileResult, SourceDiagnostic};
use typst::foundations::{Bytes, Datetime, Duration, Smart};
use typst::introspection::Tag;
use typst::layout::{Abs, Frame, FrameItem, Point, Transform};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};
use typst_layout::PagedDocument;

use crate::agent::{Diagnostic, Severity};
use crate::build::{FrontItem, Prepared};
use crate::config::{Config, LineRule};

pub use fonts::Profile;

/// Engine name for provenance and labels.
pub const ENGINE: &str = "typst 0.15.1 (in-process)";
pub const PLACEMENT_SCHEMA: &str = "mdpack.placement/1";

pub struct Rendered {
    pub bytes: Vec<u8>,
    pub placement: Value,
    pub diagnostics: Vec<Diagnostic>,
    pub pages: usize,
    /// The laid-out document, for previews.
    pub document: PagedDocument,
    /// The generated Typst source, for `--keep-source` and failure reports.
    pub source: String,
}

impl std::fmt::Debug for Rendered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rendered").field("bytes", &self.bytes.len()).field("pages", &self.pages).finish()
    }
}

struct Doc {
    library: LazyHash<Library>,
    store: fonts::Store,
    main: Source,
    files: HashMap<FileId, Bytes>,
}

fn file_id(path: &str) -> Option<FileId> {
    let v = VirtualPath::new(path.trim_start_matches('/')).ok()?;
    Some(RootedPath::new(VirtualRoot::Project, v).intern())
}

impl World for Doc {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }
    fn book(&self) -> &LazyHash<FontBook> {
        self.store.book()
    }
    fn main(&self) -> FileId {
        self.main.id()
    }
    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main.id() { Ok(self.main.clone()) } else { Err(FileError::AccessDenied) }
    }
    fn file(&self, id: FileId) -> FileResult<Bytes> {
        self.files.get(&id).cloned().ok_or(FileError::AccessDenied)
    }
    fn font(&self, index: usize) -> Option<Font> {
        self.store.font(index)
    }
    fn today(&self, _: Option<Duration>) -> Option<Datetime> {
        // A fixed date keeps builds reproducible; no document asks for today.
        Datetime::from_ymd(2000, 1, 1)
    }
}

/// Font profile and directories a project declares.
pub fn font_setup(prep: &Prepared) -> (Profile, Vec<Diagnostic>) {
    let mut diags = Vec::new();
    let s = &prep.project.settings;
    let profile = match s.font_profile.as_deref() {
        None => Profile::System,
        Some(p) => Profile::parse(p).unwrap_or_else(|| {
            diags.push(
                Diagnostic::error("font.profile", format!("unknown font profile {p:?}"))
                    .expected("system, portable or strict")
                    .source(crate::project::MANIFEST, None)
                    .repair("Set font_profile to system, portable or strict.", "project"),
            );
            Profile::System
        }),
    };
    for d in &s.fonts {
        let p = prep.project.dir.join(d);
        if !p.exists() {
            diags.push(
                Diagnostic::warning("font.dir_missing", format!("font directory {d} does not exist"))
                    .source(crate::project::MANIFEST, None)
                    .repair("Create the directory or remove it from fonts.", "project"),
            );
        }
    }
    (profile, diags)
}

/// Font choices for a configuration, as diagnostics.
pub fn font_diagnostics(families: &fonts::Families, profile: Profile, final_build: bool) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for family in &families.no_bold {
        out.push(
            Diagnostic::info(
                "font.synthetic_bold",
                format!("{family} has no bold face; bold Chinese text is drawn with a thicker outline, as Word does"),
            )
            .observed(family.clone())
            .repair("Install a family with a bold face, or accept the synthetic bold.", "environment")
            .provenance(ENGINE),
        );
    }
    for c in &families.choices {
        if c.used.is_empty() {
            out.push(
                Diagnostic::error(
                    "font.missing",
                    format!("no font for the {} role ({})", c.role, c.requested),
                )
                .rule(format!("font.{}", c.role))
                .expected(c.requested.clone())
                .observed(format!("tried {}", c.tried.join(", ")))
                .repair(
                    "Install the family or an open substitute, or add a font directory to mdpack.toml.",
                    "environment",
                )
                .provenance(ENGINE),
            );
        } else if !c.exact {
            let sev = if profile == Profile::Strict {
                Severity::Error
            } else if final_build {
                Severity::Warning
            } else {
                Severity::Info
            };
            out.push(
                Diagnostic::new(
                    "font.substituted",
                    sev,
                    format!("the PDF uses {} in place of {} ({} role)", c.used, c.requested, c.role),
                )
                .rule(format!("font.{}", c.role))
                .expected(c.requested.clone())
                .observed(format!("{} ({})", c.used, c.source))
                .repair(
                    format!(
                        "Install {} or put it in a project font directory; the DOCX still names {}.",
                        c.requested, c.requested
                    ),
                    "environment",
                )
                .provenance(ENGINE),
            );
        }
    }
    out
}

/// Lays out a prepared project and exports the PDF.
pub fn render(prep: &Prepared, cfg: &Config) -> Result<Rendered, Diagnostic> {
    let (profile, mut diagnostics) = font_setup(prep);
    let mut settings = cfg.font.clone();
    settings.paths.retain(|p| p.exists());
    let loaded = crate::fonts::local(&settings).map_err(|e| Diagnostic::error("font.load", e.to_string()))?;
    let store = fonts::Store::new(profile, loaded);
    let families = store.resolve(cfg);
    let final_build = prep.mode == crate::project::Mode::Final;
    diagnostics.extend(font_diagnostics(&families, profile, final_build));
    if families.choices.iter().any(|c| c.used.is_empty())
        || (profile == Profile::Strict && families.choices.iter().any(|c| !c.exact))
    {
        return Err(diagnostics
            .into_iter()
            .find(|d| d.severity == Severity::Error)
            .unwrap_or_else(|| Diagnostic::error("font.missing", "fonts are missing")));
    }

    let front: Vec<writer::FrontPart<'_>> = prep
        .front
        .iter()
        .map(|f| match f {
            FrontItem::Component(c) => writer::FrontPart::Component(c),
            FrontItem::Toc => writer::FrontPart::Toc,
            FrontItem::Body => writer::FrontPart::Body,
        })
        .collect();
    let title = prep.project.value("meta.title").and_then(toml::Value::as_str).map(str::to_owned);
    let authors: Vec<String> = match prep.project.value("meta.author") {
        Some(toml::Value::String(s)) => vec![s.clone()],
        Some(toml::Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    };
    let input = writer::Input {
        markdown: &prep.markdown,
        base_dir: &prep.project.dir,
        cfg,
        template: prep.project.template.as_ref(),
        front,
        fonts: &families,
        title,
        authors,
    };
    let written = writer::write(&input);
    let origin = |line: Option<usize>| -> (String, Option<usize>) {
        match line {
            Some(l) => prep.origin_of_line(l),
            None => (String::new(), None),
        }
    };
    let sev = if final_build { Severity::Error } else { Severity::Warning };
    for (line, message, code) in &written.problems {
        let (file, src) = origin(*line);
        let severity = match *code {
            "asset.missing" | "diagram.raw" | "math.unsupported" => sev,
            _ => Severity::Warning,
        };
        let mut d = Diagnostic::new(code, severity, message.clone()).provenance("pdf writer");
        if !file.is_empty() {
            d = d.source(file, src);
        }
        diagnostics.push(d);
    }

    let compiled = compile(&written, store)?;
    let (document, warnings) = compiled;
    for w in warnings {
        diagnostics.push(Diagnostic::info("pdf.engine_warning", w).provenance(ENGINE));
    }
    let pages = document.pages().len();

    // Export.
    let options = typst_pdf::PdfOptions {
        ident: Smart::Custom(format!("mdpack-{}", crate::ooxml::digest(written.source.as_bytes()))),
        timestamp: None,
        ..Default::default()
    };
    let bytes = typst_pdf::pdf(&document, &options).map_err(|errs| {
        Diagnostic::error("pdf.export", engine_message(&errs, None, &written.source))
            .provenance(ENGINE)
            .repair(
                "Check the fonts the PDF uses; a font that forbids embedding cannot be used.",
                "environment",
            )
    })?;

    let measured = measure(&document);
    let mut placement = placement(&written, &measured, &document, prep, &families);
    diagnostics.extend(checks(&written, &measured, &document, prep, cfg));
    // Reopen the final bytes: what an independent parser sees.
    match lopdf::Document::load_mem(&bytes) {
        Ok(d) => {
            let reopened = d.get_pages().len();
            if reopened != pages {
                diagnostics.push(
                    Diagnostic::error("pdf.reopen", "the written PDF has a different number of pages")
                        .expected(pages.to_string())
                        .observed(reopened.to_string()),
                );
            }
            placement["reopened"] = json!({"parser": "lopdf", "pages": reopened});
        }
        Err(e) => {
            diagnostics.push(Diagnostic::error("pdf.reopen", format!("the written PDF does not parse: {e}")))
        }
    }
    Ok(Rendered { bytes, placement, diagnostics, pages, document, source: written.source })
}

fn compile(
    written: &writer::Written,
    store: fonts::Store,
) -> Result<(PagedDocument, Vec<String>), Diagnostic> {
    let main = Source::new(file_id("main.typ").expect("valid path"), written.source.clone());
    let mut files = HashMap::new();
    for a in &written.assets {
        if let Some(id) = file_id(&a.path) {
            files.insert(id, Bytes::new(a.data.clone()));
        }
    }
    let world = Doc { library: LazyHash::new(Library::default()), store, main, files };
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| typst::compile::<PagedDocument>(&world)));
    let result = result.map_err(|_| {
        Diagnostic::error("pdf.engine_panic", "the layout engine stopped unexpectedly")
            .provenance(ENGINE)
            .repair("Build with --emit docx, and report the input that caused it.", "none")
    })?;
    let warnings = result.warnings.iter().map(|w| w.message.to_string()).collect();
    match result.output {
        Ok(doc) => Ok((doc, warnings)),
        Err(errs) => {
            Err(Diagnostic::error("pdf.layout", engine_message(&errs, Some(&world), &written.source))
                .provenance(ENGINE)
                .repair(
                    "This is an mdpack defect when the Markdown is valid; build the DOCX alone meanwhile.",
                    "none",
                ))
        }
    }
}

fn engine_message(errs: &[SourceDiagnostic], world: Option<&Doc>, source: &str) -> String {
    use typst::WorldExt as _;
    let mut out = Vec::new();
    for e in errs.iter().take(3) {
        let mut m = e.message.to_string();
        if let Some(range) = world.and_then(|w| w.range(e.span)) {
            let start = range.start.min(source.len());
            let line = source[..start].matches('\n').count() + 1;
            let text: String = source.lines().nth(line - 1).unwrap_or("").chars().take(160).collect();
            m.push_str(&format!(" (generated line {line}: {text})"));
        }
        out.push(m);
    }
    out.join("; ")
}

/// Geometry gathered in one walk over the pages.
#[derive(Debug, Default)]
pub struct Measured {
    /// label -> page -> bbox [x0, y0, x1, y1] in pt from the page's top left.
    pub boxes: BTreeMap<String, BTreeMap<usize, [f64; 4]>>,
    /// Per page: does anything visible sit on it (outside header/footer)?
    pub ink: Vec<bool>,
    /// (page, label, chars) where the font had no glyph.
    pub missing: Vec<(usize, Option<String>, String)>,
    /// (page, label, size) for text below the readable size.
    pub tiny: Vec<(usize, Option<String>, f64)>,
    /// (page, label, bbox) for items past the page edge.
    pub outside: Vec<(usize, Option<String>, [f64; 4])>,
    /// family -> (glyphs, embedding permission)
    pub fonts: BTreeMap<String, (usize, String)>,
    pub page_sizes: Vec<(f64, f64)>,
}

fn union(a: &mut [f64; 4], b: [f64; 4]) {
    a[0] = a[0].min(b[0]);
    a[1] = a[1].min(b[1]);
    a[2] = a[2].max(b[2]);
    a[3] = a[3].max(b[3]);
}

struct Walk<'m> {
    m: &'m mut Measured,
    page: usize,
    /// Open labelled elements, innermost last: (location hash, label).
    open: Vec<(typst::introspection::Location, String)>,
}

impl Walk<'_> {
    fn add(&mut self, rect: [f64; 4]) {
        if !(rect[0].is_finite() && rect[1].is_finite() && rect[2].is_finite() && rect[3].is_finite()) {
            return;
        }
        for (_, label) in &self.open {
            let e = self.m.boxes.entry(label.clone()).or_default();
            match e.get_mut(&self.page) {
                Some(r) => union(r, rect),
                None => {
                    e.insert(self.page, rect);
                }
            }
        }
        let (w, h) = self.m.page_sizes[self.page];
        if rect[0] < -1.0 || rect[2] > w + 1.0 || rect[1] < -1.0 || rect[3] > h + 1.0 {
            let label = self.innermost();
            self.m.outside.push((self.page, label, rect));
        }
    }

    fn innermost(&self) -> Option<String> {
        self.open.iter().rev().find(|(_, l)| l.starts_with("mdp-")).map(|(_, l)| l.clone())
    }

    fn frame(&mut self, frame: &Frame, ts: Transform) {
        for (pos, item) in frame.items() {
            let at = |p: Point| p.transform(ts);
            match item {
                FrameItem::Group(g) => {
                    let inner = ts.pre_concat(Transform::translate(pos.x, pos.y)).pre_concat(g.transform);
                    self.frame(&g.frame, inner);
                }
                FrameItem::Text(t) => {
                    let size = t.size.to_pt();
                    let m = t.font.metrics();
                    let top = *pos - Point::with_y(m.ascender.at(t.size));
                    let bottom = *pos - Point::with_y(m.descender.at(t.size)) + Point::with_x(t.width());
                    let (a, b) = (at(top), at(bottom));
                    self.add([a.x.to_pt(), a.y.to_pt(), b.x.to_pt(), b.y.to_pt()]);
                    let family = t.font.info().family.clone();
                    let entry = self.m.fonts.entry(family).or_insert_with(|| {
                        let perm = match t.font.ttf().permissions() {
                            Some(ttf_permissions::Restricted) => "restricted",
                            Some(ttf_permissions::PreviewAndPrint) => "preview-and-print",
                            Some(ttf_permissions::Editable) => "editable",
                            Some(ttf_permissions::Installable) | None => "installable",
                        };
                        (0, perm.to_owned())
                    });
                    entry.0 += t.glyphs.len();
                    if t.glyphs.iter().any(|g| g.id == 0) {
                        let chars: String = t
                            .glyphs
                            .iter()
                            .filter(|g| g.id == 0)
                            .filter_map(|g| t.text.get(g.range()).and_then(|s| s.chars().next()))
                            .filter(|c| !c.is_whitespace())
                            .collect();
                        if !chars.is_empty() {
                            let label = self.innermost();
                            self.m.missing.push((self.page, label, chars));
                        }
                    }
                    if size < 5.0 && !t.text.trim().is_empty() {
                        let label = self.innermost();
                        self.m.tiny.push((self.page, label, size));
                    }
                }
                FrameItem::Shape(s, _) => {
                    let r = s.bbox(true);
                    let (a, b) = (at(*pos + r.min), at(*pos + r.max));
                    self.add([
                        a.x.to_pt().min(b.x.to_pt()),
                        a.y.to_pt().min(b.y.to_pt()),
                        a.x.to_pt().max(b.x.to_pt()),
                        a.y.to_pt().max(b.y.to_pt()),
                    ]);
                }
                FrameItem::Image(_, size, _) => {
                    let (a, b) = (at(*pos), at(*pos + size.to_point()));
                    self.add([a.x.to_pt(), a.y.to_pt(), b.x.to_pt(), b.y.to_pt()]);
                }
                FrameItem::Link(..) => {}
                FrameItem::Tag(Tag::Start(content, _)) => {
                    if let (Some(label), Some(loc)) = (content.label(), content.location()) {
                        let name = label.resolve().to_string();
                        let p = at(*pos);
                        // An empty element (a mark) still has a position.
                        self.m.boxes.entry(name.clone()).or_default().entry(self.page).or_insert([
                            p.x.to_pt(),
                            p.y.to_pt(),
                            p.x.to_pt(),
                            p.y.to_pt(),
                        ]);
                        self.open.push((loc, name));
                    }
                }
                FrameItem::Tag(Tag::End(loc, ..)) => {
                    if let Some(i) = self.open.iter().rposition(|(l, _)| l == loc) {
                        self.open.remove(i);
                    }
                }
            }
        }
    }
}

mod ttf_permissions {
    pub use ttf_parser::Permissions::*;
}

pub fn measure(doc: &PagedDocument) -> Measured {
    let mut m = Measured {
        page_sizes: doc.pages().iter().map(|p| (p.frame.width().to_pt(), p.frame.height().to_pt())).collect(),
        ink: vec![false; doc.pages().len()],
        ..Measured::default()
    };
    let mut walk = Walk { m: &mut m, page: 0, open: Vec::new() };
    for (i, page) in doc.pages().iter().enumerate() {
        walk.page = i;
        walk.frame(&page.frame, Transform::identity());
    }
    // A page has ink when a labelled block of the document sits on it.
    for pages in m.boxes.values() {
        for (p, r) in pages {
            if (r[2] > r[0] || r[3] > r[1])
                && let Some(x) = m.ink.get_mut(*p)
            {
                *x = true;
            }
        }
    }
    let _ = Abs::zero();
    m
}

fn round(r: [f64; 4]) -> [f64; 4] {
    r.map(|v| (v * 100.0).round() / 100.0)
}

fn placement(
    written: &writer::Written,
    m: &Measured,
    doc: &PagedDocument,
    prep: &Prepared,
    families: &fonts::Families,
) -> Value {
    let pages: Vec<Value> = doc
        .pages()
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let label = p.numbering.as_ref().map(|n| match n {
                typst::model::Numbering::Pattern(pat) => {
                    pat.apply(None, &[p.number]).map(|s| s.to_string()).unwrap_or_default()
                }
                typst::model::Numbering::Func(_) => p.number.to_string(),
            });
            json!({
                "index": i + 1,
                "label": label,
                "width": round([m.page_sizes[i].0, 0.0, 0.0, 0.0])[0],
                "height": round([m.page_sizes[i].1, 0.0, 0.0, 0.0])[0],
            })
        })
        .collect();
    let elements: Vec<Value> = written
        .marked
        .iter()
        .map(|mk| {
            let (file, line) = match mk.line {
                Some(l) => prep.origin_of_line(l),
                None => (String::new(), None),
            };
            let places: Vec<Value> = m
                .boxes
                .get(&mk.label)
                .map(|b| b.iter().map(|(p, r)| json!({"page": p + 1, "bbox": round(*r)})).collect())
                .unwrap_or_default();
            json!({
                "id": mk.id,
                "kind": mk.kind,
                "label": mk.label,
                "file": if file.is_empty() { Value::Null } else { json!(file) },
                "line": line,
                "placed": places,
            })
        })
        .collect();
    json!({
        "schema": PLACEMENT_SCHEMA,
        "engine": ENGINE,
        "measured": "engine layout (not an independent rasterization)",
        "units": "pt",
        "origin": "top-left corner of each page, y downwards",
        "pages": pages,
        "elements": elements,
        "fonts": {
            "choices": families.choices,
            "used": m.fonts.iter().map(|(f, (g, p))| json!({"family": f, "glyphs": g, "embedding": p})).collect::<Vec<_>>(),
        },
    })
}

fn element_origin<'a>(written: &'a writer::Written, label: Option<&str>) -> Option<&'a writer::Marked> {
    let label = label?;
    written.marked.iter().find(|m| m.label == label)
}

fn bbox(r: [f64; 4]) -> crate::agent::BBox {
    crate::agent::BBox { x: r[0], y: r[1], w: r[2] - r[0], h: r[3] - r[1] }
}

/// Places a diagnostic on a page (0-based in), with a measured box if any.
fn on(d: Diagnostic, page: usize, r: Option<[f64; 4]>) -> Diagnostic {
    match r {
        Some(r) => d.placed(page + 1, bbox(r), ENGINE),
        None => d.page(page + 1),
    }
}

fn located(
    d: Diagnostic,
    mk: Option<&writer::Marked>,
    prep: &Prepared,
    page: usize,
    bbox: Option<[f64; 4]>,
) -> Diagnostic {
    let mut d = on(d, page, bbox);
    if let Some(mk) = mk {
        d = d.id(mk.id.clone());
        if let Some(l) = mk.line {
            let (file, line) = prep.origin_of_line(l);
            if !file.is_empty() {
                d = d.source(file, line);
            }
        }
    }
    d.provenance(ENGINE)
}

fn checks(
    written: &writer::Written,
    m: &Measured,
    doc: &PagedDocument,
    prep: &Prepared,
    cfg: &Config,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let final_build = prep.mode == crate::project::Mode::Final;
    let hard = if final_build { Severity::Error } else { Severity::Warning };
    let first_page = |label: &str| m.boxes.get(label).and_then(|b| b.keys().next().copied());
    let last_page = |label: &str| m.boxes.get(label).and_then(|b| b.keys().next_back().copied());

    // Cover and other components with a page budget.
    for c in prep.components() {
        let label = format!("mdp-c-{}", writer::label_name(&c.component));
        let (Some(first), Some(last)) = (first_page(&label), last_page(&label)) else { continue };
        let span = last - first + 1;
        if let Some(max) = c.max_pages
            && span > max
        {
            // Which nodes landed past the budget.
            let spilled: Vec<String> = written
                .marked
                .iter()
                .filter(|mk| mk.kind.starts_with("template.") && mk.kind != "template.component")
                .filter(|mk| {
                    mk.label.starts_with("mdp-n-")
                        && c.nodes.iter().any(
                            |n| matches!(n, crate::template::expand::Node::Para { id, .. } if *id == mk.id),
                        )
                })
                .filter(|mk| first_page(&mk.label).is_some_and(|p| p >= first + max))
                .map(|mk| mk.id.clone())
                .collect();
            let at = m.boxes.get(&label).and_then(|b| b.get(&last)).copied();
            out.push(on(
                    Diagnostic::new("layout.component_overflow", hard, format!("{} takes {span} pages; the template allows {max}", c.component))
                        .rule(format!("components.{}.max_pages", c.component))
                        .expected(format!("at most {max} page(s)"))
                        .observed(format!("{span} pages; spilled: {}", if spilled.is_empty() { "-".into() } else { spilled.join(", ") }))
                        .id(c.component.clone())
                        .repair(
                            format!("Shorten the {} fields, or set the project variable {}.layout = \"continued\" to let it run to a second page on purpose.", c.component, c.component),
                            "project",
                        )
                        .provenance(ENGINE),
                    last,
                    at,
                ));
        }
    }

    // Blank pages.
    for (i, ink) in m.ink.iter().enumerate() {
        if !ink && doc.pages().len() > 1 {
            out.push(
                Diagnostic::warning("layout.blank_page", format!("page {} has no content", i + 1))
                    .page(i + 1)
                    .repair("Remove the extra page break before this page.", "source")
                    .provenance(ENGINE),
            );
        }
    }

    // Figures and their captions, tables and theirs, headings and what follows.
    for (i, mk) in written.marked.iter().enumerate() {
        let next = written.marked[i + 1..].iter().find(|n| n.line.is_some());
        let Some(next) = next else { continue };
        if mk.line.is_none() {
            continue;
        }
        let (Some(a_last), Some(b_first)) = (last_page(&mk.label), first_page(&next.label)) else { continue };
        if a_last == b_first {
            continue;
        }
        let pair = match (mk.kind.as_str(), next.kind.as_str()) {
            ("figure" | "diagram", "caption") => {
                Some(("layout.orphan_caption", "the caption is on a different page from its figure"))
            }
            ("caption", "table") => {
                Some(("layout.orphan_caption", "the caption is on a different page from its table"))
            }
            ("heading", _) => Some((
                "layout.stranded_heading",
                "the heading is at the bottom of a page, apart from its text",
            )),
            _ => None,
        };
        if let Some((code, msg)) = pair {
            let bbox = m.boxes.get(&mk.label).and_then(|b| b.get(&a_last)).copied();
            out.push(
                located(Diagnostic::warning(code, msg), Some(mk), prep, a_last, bbox)
                    .repair("Shorten the material before it or insert a page break before it.", "source"),
            );
        }
    }

    // Glyphs no font had.
    let mut seen = std::collections::BTreeSet::new();
    for (page, label, chars) in &m.missing {
        if !seen.insert((label.clone(), chars.clone())) {
            continue;
        }
        let mk = element_origin(written, label.as_deref());
        let escaped: String = chars.chars().map(|c| format!("U+{:04X} ", c as u32)).collect();
        out.push(
            located(
                Diagnostic::new(
                    "font.missing_glyph",
                    hard,
                    format!("no installed font has a glyph for {}", escaped.trim()),
                ),
                mk,
                prep,
                *page,
                label.as_ref().and_then(|l| m.boxes.get(l)).and_then(|b| b.get(page)).copied(),
            )
            .observed(chars.clone())
            .repair("Install a font that covers these characters, or replace them.", "environment"),
        );
    }

    // Unreadably small text.
    for (page, label, size) in m.tiny.iter().take(10) {
        let mk = element_origin(written, label.as_deref());
        out.push(
            located(
                Diagnostic::warning("layout.tiny_text", format!("text set at {size:.1} pt")),
                mk,
                prep,
                *page,
                None,
            )
            .expected(">= 5 pt")
            .observed(format!("{size:.1} pt"))
            .repair("Enlarge the text or the figure that holds it.", "source"),
        );
    }

    // Anything past the paper edge.
    for (page, label, bbox) in m.outside.iter().take(10) {
        let mk = element_origin(written, label.as_deref());
        out.push(
            located(
                Diagnostic::new("layout.overflow", hard, "content runs past the edge of the page"),
                mk,
                prep,
                *page,
                Some(*bbox),
            )
            .repair("Narrow the table, image or code line.", "source"),
        );
    }

    // Past the right margin (tables and code that do not wrap).
    let right = |p: usize| m.page_sizes[p].0 - f64::from(cfg.page.margin_right) * 72.0 / 25.4;
    for mk in &written.marked {
        if !matches!(mk.kind.as_str(), "table" | "code" | "figure" | "diagram" | "math") {
            continue;
        }
        if let Some(b) = m.boxes.get(&mk.label) {
            for (p, r) in b {
                if r[2] > right(*p) + 2.0 {
                    out.push(
                        located(
                            Diagnostic::warning(
                                "layout.margin_overflow",
                                format!(
                                    "the {} extends {:.1} pt into the right margin",
                                    mk.kind,
                                    r[2] - right(*p)
                                ),
                            ),
                            Some(mk),
                            prep,
                            *p,
                            Some(*r),
                        )
                        .repair("Narrow the columns, shorten the line, or reduce the width.", "source"),
                    );
                }
            }
        }
    }

    // Exact leading and inline formulas taller than the line.
    if cfg.paragraph.line_rule == LineRule::Exact && cfg.paragraph.line_height > 0.0 {
        let pitch = f64::from(cfg.paragraph.line_height);
        let body = f64::from(cfg.size.body.0);
        for label in &written.inline_math {
            let Some(b) = m.boxes.get(label) else { continue };
            for (p, r) in b {
                let h = r[3] - r[1];
                // The line box above the baseline Word keeps for the text.
                if h > pitch - 0.2 * body + 0.5 {
                    let owner = written.marked.iter().find(|mk| {
                        mk.line.is_some()
                            && m.boxes
                                .get(&mk.label)
                                .and_then(|bb| bb.get(p))
                                .is_some_and(|o| o[1] <= r[1] + 0.1 && o[3] >= r[3] - 0.1)
                    });
                    out.push(
                        located(
                            Diagnostic::warning(
                                "typography.exact_clip",
                                format!("an inline formula is {h:.1} pt tall on a line fixed at exactly {pitch} pt; Word clips it"),
                            ),
                            owner,
                            prep,
                            *p,
                            Some(*r),
                        )
                        .rule("paragraph.line_rule = exact")
                        .expected(format!("<= {:.1} pt", pitch - 0.2 * body))
                        .observed(format!("{h:.1} pt"))
                        .repair("Make the formula a display equation, or rewrite it lower (e.g. a/b instead of \\frac).", "source")
                        .suggest(json!({"note": "The line rule stays exact; mdpack does not relax it."})),
                    );
                }
            }
        }
    }

    // Fonts the PDF may not embed.
    for (family, (_, perm)) in &m.fonts {
        if perm == "restricted" {
            out.push(
                Diagnostic::error("font.embedding_restricted", format!("{family} forbids embedding"))
                    .repair("Use another font for the PDF.", "environment")
                    .provenance(ENGINE),
            );
        }
    }
    out
}

/// Renders pages to PNG, labelled as engine previews.
pub fn previews(
    doc: &PagedDocument,
    pages: &[usize],
    scale: f32,
    dir: &Path,
    stem: &str,
) -> Result<Vec<Value>, Diagnostic> {
    std::fs::create_dir_all(dir)
        .map_err(|e| Diagnostic::error("preview.write", format!("{}: {e}", dir.display())))?;
    let mut out = Vec::new();
    let all: Vec<usize> = if pages.is_empty() { (1..=doc.pages().len()).collect() } else { pages.to_vec() };
    for p in all {
        let Some(page) = doc.pages().get(p.wrapping_sub(1)) else {
            return Err(Diagnostic::error(
                "preview.page",
                format!("page {p} does not exist; the PDF has {} pages", doc.pages().len()),
            ));
        };
        let pixmap = typst_render::render(
            page,
            &typst_render::RenderOptions { pixel_per_pt: f64::from(scale).into(), ..Default::default() },
        );
        let png = pixmap.encode_png().map_err(|e| Diagnostic::error("preview.encode", e.to_string()))?;
        let path = dir.join(format!("{stem}-p{p}.png"));
        std::fs::write(&path, &png)
            .map_err(|e| Diagnostic::error("preview.write", format!("{}: {e}", path.display())))?;
        out.push(json!({
            "page": p,
            "path": path.display().to_string(),
            "width_px": pixmap.width(),
            "height_px": pixmap.height(),
            "pixel_per_pt": scale,
            "sha256": crate::ooxml::digest(&png),
            "renderer": "engine preview (typst-render, same layout as the PDF; not an independent rasterization)",
        }));
    }
    Ok(out)
}
