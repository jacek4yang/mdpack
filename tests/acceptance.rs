//! Acceptance cases of the agent-first workflow, run on the built executable
//! with an empty PATH and a fresh HOME, in directories whose names have spaces
//! and non-ASCII letters. `cargo test --release --locked --test acceptance`
//! replays all of them against the release binary.
//!
//! Each case follows only what the CLI itself prints: an agent that knows
//! nothing but `mdpack capabilities --json` can do the same.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

// ---------------------------------------------------------------- helpers

/// A scratch directory: a space, CJK letters and the case name.
struct Scratch {
    root: PathBuf,
    home: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let root = std::env::temp_dir()
            .join(format!("mdpack acceptance \u{9a8c}\u{6536} {tag} {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        Self { root, home }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// Runs mdpack with `--json` in `root`, with no helpers on PATH.
    fn run(&self, args: &[&str], stdin: Option<&str>) -> (i32, Value) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_mdpack"));
        cmd.args(args)
            .arg("--json")
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", "")
            .env("HOME", &self.home)
            .env("LANG", "C.UTF-8")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A clean runner may have no CJK fonts in its system image.
        if let Some(fonts) = std::env::var_os("MDPACK_TEST_FONTS") {
            cmd.env("MDPACK_FONT_DIR", fonts);
        }
        let mut child = cmd.spawn().unwrap();
        if let Some(s) = stdin {
            child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
        }
        drop(child.stdin.take());
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let v: Value = serde_json::from_str(&text)
            .unwrap_or_else(|e| panic!("mdpack {args:?}: stdout is not one JSON value ({e}):\n{text}"));
        assert_eq!(v["schema"], "mdpack.result/1", "{v:#}");
        let code = out.status.code().unwrap();
        assert_eq!(v["exit_code"], code, "exit code and envelope disagree: {v:#}");
        (code, v)
    }

    /// Like `run`, but the command must succeed.
    fn ok(&self, args: &[&str]) -> Value {
        let (code, v) = self.run(args, None);
        assert_eq!(code, 0, "mdpack {args:?} failed:\n{v:#}");
        v
    }

    fn copy_fixture(&self, name: &str, to: &str) -> PathBuf {
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/projects").join(name);
        let dest = self.path(to);
        copy_dir(&from, &dest);
        dest
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(e.file_name()));
        } else {
            std::fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

fn codes(v: &Value) -> Vec<String> {
    v["diagnostics"].as_array().unwrap().iter().map(|d| d["code"].as_str().unwrap().to_owned()).collect()
}

fn errors(v: &Value) -> Vec<&Value> {
    v["diagnostics"].as_array().unwrap().iter().filter(|d| d["severity"] == "error").collect()
}

fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn entries(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut f = zip.by_index(i).unwrap();
            let mut data = Vec::new();
            f.read_to_end(&mut data).unwrap();
            (f.name().unwrap().into_owned(), data)
        })
        .collect()
}

fn part(bytes: &[u8], name: &str) -> String {
    String::from_utf8(entries(bytes).remove(name).unwrap_or_else(|| panic!("no part {name}"))).unwrap()
}

fn output<'a>(build: &'a Value, format: &str) -> &'a Value {
    build["data"]["outputs"].as_array().unwrap().iter().find(|o| o["format"] == format).unwrap()
}

/// The text a cross-reference target renders as, from the build sidecar.
fn targets(project: &Path) -> BTreeMap<String, String> {
    let side: Value =
        serde_json::from_slice(&std::fs::read(project.join("out/.mdpack/build.json")).unwrap()).unwrap();
    side["targets"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v["text"].as_str().unwrap().to_owned()))
        .collect()
}

fn citations(project: &Path) -> Vec<(String, u64)> {
    let side: Value =
        serde_json::from_slice(&std::fs::read(project.join("out/.mdpack/build.json")).unwrap()).unwrap();
    side["citations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["key"].as_str().unwrap().to_owned(), c["number"].as_u64().unwrap()))
        .collect()
}

fn edit(file: &Path, from: &str, to: &str) {
    let text = std::fs::read_to_string(file).unwrap();
    assert!(text.contains(from), "{from:?} not in {}", file.display());
    std::fs::write(file, text.replacen(from, to, 1)).unwrap();
}

/// The text of the main document part, paragraphs joined by newlines.
fn docx_text(bytes: &[u8]) -> String {
    let xml = part(bytes, "word/document.xml");
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    doc.descendants()
        .filter(|n| n.has_tag_name((w, "p")))
        .map(|p| {
            p.descendants().filter(|n| n.has_tag_name((w, "t"))).filter_map(|t| t.text()).collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
        // References keep their number with a no-break space.
        .replace('\u{a0}', " ")
}

// ---------------------------------------------------------------- cases

/// An agent starts from nothing: it reads capabilities, starts a project from
/// every built-in template, checks it, builds both outputs, validates the DOCX
/// and renders a preview. Builds are byte-for-byte reproducible, and a final
/// build refuses placeholders without touching the draft outputs.
#[test]
fn clean_start_from_every_template() {
    let t = Scratch::new("clean start");
    let caps = t.ok(&["capabilities"]);
    assert_eq!(caps["data"]["features"]["network"], false);
    assert_eq!(caps["data"]["features"]["helper_executables"], false);
    let templates: Vec<String> = caps["data"]["templates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(templates, ["report", "xidian-cyber-survey", "xidian-graduate"]);

    for id in &templates {
        let dir = t.path(&format!("project {id} \u{8349}\u{7a3f}"));
        let init = t.ok(&["init", "--template", id, s(&dir)]);
        assert!(codes(&init).contains(&"init.placeholders".to_owned()), "{init:#}");
        // A second init into the same directory refuses to overwrite.
        let (code, again) = t.run(&["init", "--template", id, s(&dir)], None);
        assert_ne!(code, 0, "{again:#}");

        let check = t.ok(&["check", s(&dir)]);
        assert!(errors(&check).is_empty(), "{id}: {check:#}");
        assert!(
            codes(&check).contains(&"project.placeholder".to_owned()),
            "{id}: placeholders are not warned"
        );

        let build = t.ok(&["build", s(&dir), "--emit", "docx,pdf"]);
        assert!(errors(&build).is_empty(), "{id}: {build:#}");
        let docx = output(&build, "docx");
        let pdf = output(&build, "pdf");
        let docx_path = t.path(docx["path"].as_str().unwrap());
        let pdf_path = t.path(pdf["path"].as_str().unwrap());
        let docx_bytes = std::fs::read(&docx_path).unwrap();
        assert_eq!(docx["sha256"], sha(&docx_bytes));
        assert!(std::fs::read(&pdf_path).unwrap().starts_with(b"%PDF-"));
        assert!(pdf["pages"].as_u64().unwrap() >= 1);
        // Proofs and sidecars stay out of the submission set.
        let set = build["data"]["submission_set"].as_array().unwrap();
        assert_eq!(set.len(), 2, "{id}: {set:?}");
        assert!(set.iter().all(|p| !p.as_str().unwrap().contains(".mdpack")));

        let valid = t.ok(&["validate", s(&docx_path)]);
        assert!(errors(&valid).is_empty(), "{id}: {valid:#}");
        // The 1.x inspect contract still reads the new output.
        let legacy = Command::new(env!("CARGO_BIN_EXE_mdpack"))
            .args(["inspect", "--json", s(&docx_path)])
            .env_clear()
            .env("HOME", &t.home)
            .output()
            .unwrap();
        assert!(legacy.status.success());
        let legacy: Value = serde_json::from_slice(&legacy.stdout).unwrap();
        assert!(legacy.get("package").is_some(), "{legacy:#}");

        let pv = t.path(&format!("preview {id}"));
        let preview = t.ok(&["preview", s(&dir), "--pages", "1", "--out-dir", s(&pv)]);
        let image = preview["data"]["images"][0]["path"].as_str().unwrap();
        assert!(std::fs::read(t.path(image)).unwrap().starts_with(b"\x89PNG"));
        assert!(pv.join("placement.json").is_file());

        // Reproducible: the same project builds to the same bytes.
        let again = t.ok(&["build", s(&dir), "--emit", "docx,pdf"]);
        assert_eq!(output(&again, "docx")["sha256"], docx["sha256"], "{id}: DOCX differs between builds");
        assert_eq!(output(&again, "pdf")["sha256"], pdf["sha256"], "{id}: PDF differs between builds");

        // A final build turns placeholders into errors and publishes nothing.
        let (code, fin) = t.run(&["build", s(&dir), "--final"], None);
        assert_eq!(code, 1, "{id}: {fin:#}");
        assert!(errors(&fin).iter().all(|d| d["code"] == "project.placeholder"), "{id}: {fin:#}");
        assert_eq!(std::fs::read(&docx_path).unwrap(), docx_bytes, "{id}: a refused build replaced the DOCX");
    }
}

/// A generic English design report builds in final mode with every kind of
/// numbered object, and the PDF is the same wherever the project lives.
#[test]
fn design_report_builds_final_anywhere() {
    let t = Scratch::new("design report");
    let a = t.copy_fixture("design-report", "design report");
    let b = t.copy_fixture("design-report", "\u{53e6}\u{4e00}\u{4efd} copy/nested dir");
    let one = t.ok(&["build", s(&a)]);
    assert!(errors(&one).is_empty(), "{one:#}");
    assert_eq!(one["data"]["mode"], "final");
    assert_eq!(one["data"]["counts"], json!({"citations": 2, "equations": 2, "figures": 2, "tables": 2}));
    let two = t.ok(&["build", s(&b)]);
    for f in ["docx", "pdf"] {
        assert_eq!(output(&one, f)["sha256"], output(&two, f)["sha256"], "{f} depends on the project path");
    }
    let docx = std::fs::read(a.join("out/design.docx")).unwrap();
    let text = docx_text(&docx);
    assert!(text.contains("References"), "an English report gets an English bibliography heading");
    assert!(text.contains("Figure 1-1 shows the stages"), "{text}");
    assert!(text.contains("The cost model is Eq. (2-1)"), "{text}");
}

/// Insert, reorder and delete a figure, a table, an equation and a citation:
/// every number and every reference follows, in the DOCX and the sidecar. A
/// reference to a missing label fails with its file and line, and the outputs
/// already built stay as they were.
#[test]
fn academic_updates_renumber_everything() {
    let t = Scratch::new("academic updates");
    let p = t.copy_fixture("design-report", "report \u{4fee}\u{8ba2}");
    let overview = p.join("content/01-overview.md");
    let design = p.join("content/02-design.md");
    let evaluation = p.join("content/03-evaluation.md");
    t.ok(&["build", s(&p)]);
    let before = targets(&p);
    assert_eq!(before["fig:pipeline"], "Figure 1-1");
    assert_eq!(before["tbl:stages"], "Table 2-1");
    assert_eq!(before["eq:cost"], "Eq. (2-1)");
    assert_eq!(citations(&p), [("lee2024".to_owned(), 1), ("kim2023".to_owned(), 2)]);

    // Insert a figure before the first one.
    edit(
        &overview,
        "The pipeline reads",
        "@fig:context places the pipeline in its setting.\n\n```mermaid\nflowchart LR\n  U[User] --> P[Pipeline]\n```\n\nFigure: Context {#fig:context}\n\nThe pipeline reads",
    );
    // Swap the two tables.
    let text = std::fs::read_to_string(&design).unwrap();
    let stages = &text[text.find("Table: Stages").unwrap()..text.find("Table: Formats").unwrap()];
    let formats_end = text.find("$$").unwrap();
    let formats = &text[text.find("Table: Formats").unwrap()..formats_end];
    let swapped = text.replacen(&format!("{stages}{formats}"), &format!("{formats}{stages}"), 1);
    std::fs::write(&design, swapped).unwrap();
    // Delete the first equation and the sentence that cites it.
    edit(&design, " The cost model is @eq:cost.", "");
    edit(&design, "$$\nC = \\sum_{i=1}^{n} c_i \\label{eq:cost}\n$$\n\n", "");
    // Delete the first citation everywhere.
    edit(&overview, " [@lee2024]", "");
    edit(&evaluation, "[@lee2024; @kim2023]", "[@kim2023]");

    let build = t.ok(&["build", s(&p)]);
    assert!(errors(&build).is_empty(), "{build:#}");
    let after = targets(&p);
    assert_eq!(after["fig:context"], "Figure 1-1");
    assert_eq!(after["fig:pipeline"], "Figure 1-2");
    assert_eq!(after["tbl:formats"], "Table 2-1");
    assert_eq!(after["tbl:stages"], "Table 2-2");
    assert_eq!(after["eq:memory"], "Eq. (2-1)");
    assert!(!after.contains_key("eq:cost"));
    assert_eq!(citations(&p), [("kim2023".to_owned(), 1)]);
    assert_eq!(build["data"]["counts"], json!({"citations": 1, "equations": 1, "figures": 3, "tables": 2}));

    let docx = std::fs::read(p.join("out/design.docx")).unwrap();
    let text = docx_text(&docx);
    for want in [
        "Figure 1-1 places the pipeline",
        "Figure 1-2 shows the stages",
        "Table 2-2 lists the stages and Table 2-1 the formats",
        "The memory bound is Eq. (2-1)",
        "Figure 2-1 and Table 2-1 were checked",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }
    assert!(!text.contains("Lee"), "a deleted citation left its reference behind");

    // A broken reference names its file and line and replaces nothing.
    let built = std::fs::read(p.join("out/design.docx")).unwrap();
    std::fs::write(
        &evaluation,
        format!("{}\nSee @fig:missing.\n", std::fs::read_to_string(&evaluation).unwrap()),
    )
    .unwrap();
    let (code, broken) = t.run(&["build", s(&p)], None);
    assert_eq!(code, 1, "{broken:#}");
    let e = errors(&broken);
    assert_eq!(e.len(), 1, "{broken:#}");
    assert_eq!(e[0]["code"], "xref.missing_label");
    assert_eq!(e[0]["source"], json!({"file": "content/03-evaluation.md", "line": 5}));
    assert_eq!(std::fs::read(p.join("out/design.docx")).unwrap(), built);
}

/// The course cover with five authors, four affiliations, a long title, venue,
/// pages and DOI stays on one balanced page, loses nothing, and keeps the
/// venue and DOI with the paper.
#[test]
fn cover_regression_on_the_stress_fixture() {
    let t = Scratch::new("cover");
    let p = t.copy_fixture("survey-stress", "survey \u{7efc}\u{8ff0}");
    let build = t.ok(&["build", s(&p), "--emit", "docx,pdf"]);
    assert!(errors(&build).is_empty(), "{build:#}");
    assert!(!codes(&build).iter().any(|c| c.starts_with("layout.")), "{build:#}");

    let docx = t.path(output(&build, "docx")["path"].as_str().unwrap());
    let q = t.ok(&["query", s(&docx), "--selector", "role=cover.core_paper.*"]);
    let text: BTreeMap<String, String> = q["data"]["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                m["paragraph"]["semantic_id"].as_str().unwrap().to_owned(),
                m["paragraph"]["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    for name in ["Alex Example", "Bai Sample", "Casey Fixture", "Dana Mock", "Eli Stub"] {
        assert!(text["cover.core_paper.authors"].contains(name), "{name} missing: {text:?}");
    }
    let affiliations = &text["cover.core_paper.affiliations"];
    for n in 1..=4 {
        assert!(affiliations.contains(&format!("{n}")), "affiliation {n} missing: {affiliations}");
    }
    assert!(text["cover.core_paper.venue"].contains("1201-1218"));
    assert!(text["cover.core_paper.doi"].contains("10.0000/essp.2026.00042"));

    // Every cover element is on page 1; the component spans one page.
    let map: Value =
        serde_json::from_slice(&std::fs::read(p.join("out/.mdpack/survey.placement.json")).unwrap()).unwrap();
    let cover: Vec<&Value> = map["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["id"].as_str().is_some_and(|i| i == "cover" || i.starts_with("cover.")))
        .collect();
    assert!(cover.len() >= 10);
    for e in &cover {
        let pages: Vec<u64> =
            e["placed"].as_array().unwrap().iter().map(|p| p["page"].as_u64().unwrap()).collect();
        assert_eq!(pages, [1], "{} is not only on page 1", e["id"]);
    }
    // Balanced: the block sits in the middle third of the page.
    let whole = cover.iter().find(|e| e["id"] == "cover").unwrap();
    let b = &whole["placed"][0]["bbox"];
    let (top, bottom) = (b[1].as_f64().unwrap(), b[3].as_f64().unwrap());
    let height = map["pages"][0]["height"].as_f64().unwrap();
    let (above, below) = (top, height - bottom);
    assert!(
        (above - below).abs() < height * 0.15,
        "cover is not centred: {above:.0} above, {below:.0} below"
    );

    // The DOCX centres the cover section the same way.
    let xml = part(&std::fs::read(&docx).unwrap(), "word/document.xml");
    let first = &xml[..xml.find("</w:sectPr>").unwrap()];
    assert!(first.contains("<w:vAlign w:val=\"center\"/>"));
}

/// A second agent fixes one value in the Word file alone: a dry run shows the
/// change, the patch writes a new file atomically, the diff proves one
/// paragraph in one part changed and every other part is byte-identical, and
/// a stale plan is refused without output.
#[test]
fn word_only_repair_with_the_example_plan() {
    let t = Scratch::new("word repair");
    let p = t.copy_fixture("survey-stress", "survey");
    t.ok(&["build", s(&p), "--emit", "docx"]);
    let docx = p.join("out/survey.docx");
    let before = std::fs::read(&docx).unwrap();
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/plans/tighten-cover-title.json");
    let mut plan: Value = serde_json::from_slice(&std::fs::read(example).unwrap()).unwrap();

    // The placeholder base is refused, and the refusal names the real one.
    let (code, stale) = t.run(&["patch", s(&docx), "--plan", "-", "--dry-run"], Some(&plan.to_string()));
    assert_eq!(code, 4, "{stale:#}");
    assert_eq!(codes(&stale), ["plan.stale_base"]);
    let base = stale["diagnostics"][0]["observed"].as_str().unwrap().to_owned();
    assert_eq!(base, sha(&before));
    plan["base_sha256"] = json!(base);

    let (code, dry) = t.run(&["patch", s(&docx), "--plan", "-", "--dry-run"], Some(&plan.to_string()));
    assert_eq!(code, 0, "{dry:#}");
    assert_eq!(dry["data"]["written"], false);
    assert_eq!(dry["data"]["changes"]["modified"], json!(["word/document.xml"]));

    let fixed = t.path("fixed \u{4fee}\u{590d}.docx");
    let (code, done) = t.run(&["patch", s(&docx), "--plan", "-", "-o", s(&fixed)], Some(&plan.to_string()));
    assert_eq!(code, 0, "{done:#}");
    assert_eq!(done["data"]["edits"][0]["status"], "applied");
    assert_eq!(done["data"]["artifacts"]["pdf_updated"], false, "the PDF is reported as not updated");
    assert_eq!(std::fs::read(&docx).unwrap(), before, "the input changed");

    let diff = t.ok(&["diff", s(&docx), s(&fixed)]);
    let sum = &diff["data"]["summary"];
    assert_eq!(sum["parts_modified"], 1);
    assert_eq!(sum["paragraphs_changed"], 1);
    assert_eq!(sum["parts_added"], 0);
    assert_eq!(sum["parts_removed"], 0);
    let after = std::fs::read(&fixed).unwrap();
    let (a, b) = (entries(&before), entries(&after));
    for (name, data) in &a {
        if name != "word/document.xml" {
            assert_eq!(Some(data), b.get(name), "{name} changed");
        }
    }

    // The new value is what Word reads: 6 pt = 120 twentieths, nothing else.
    let q = t.ok(&["query", s(&fixed), "--selector", "role=cover.core_paper.title", "--xml"]);
    let xml = q["data"]["matches"][0]["xml"].as_str().unwrap();
    assert!(xml.contains("w:after=\"120\""), "{xml}");
    assert!(!xml.contains("afterLines") && !xml.contains("afterAutospacing"), "{xml}");
    assert!(errors(&t.ok(&["validate", s(&fixed)])).is_empty());

    // The same plan on the fixed file is recognised as applied: nothing to write.
    let again = t.path("again.docx");
    let (code, v) = t.run(&["patch", s(&fixed), "--plan", "-", "-o", s(&again)], Some(&plan.to_string()));
    assert_eq!(code, 0, "{v:#}");
    assert_eq!(codes(&v), ["plan.already_applied"]);
    assert!(!again.exists());
    // A plan for another file is refused without output.
    plan["base_sha256"] = json!("0".repeat(64));
    let (code, v) = t.run(&["patch", s(&docx), "--plan", "-", "-o", s(&again)], Some(&plan.to_string()));
    assert_eq!(code, 4, "{v:#}");
    assert!(!again.exists());
}

/// Low-level edits by structural path, from the checked-in raw XML plan.
#[test]
fn raw_xml_plan_on_a_built_table() {
    let t = Scratch::new("raw xml");
    let p = t.copy_fixture("design-report", "design");
    t.ok(&["build", s(&p), "--emit", "docx"]);
    let docx = p.join("out/design.docx");
    let before = std::fs::read(&docx).unwrap();
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/plans/raw-xml.json");
    let mut plan: Value = serde_json::from_slice(&std::fs::read(example).unwrap()).unwrap();
    plan["base_sha256"] = json!(sha(&before));
    let out = t.path("raw.docx");
    let (code, v) = t.run(&["patch", s(&docx), "--plan", "-", "-o", s(&out)], Some(&plan.to_string()));
    assert_eq!(code, 0, "{v:#}");
    let xml = part(&std::fs::read(&out).unwrap(), "word/document.xml");
    let table = &xml[xml.find("<w:tbl>").unwrap()..];
    let table = &table[..table.find("</w:tblPr>").unwrap()];
    assert!(table.contains("<w:left w:w=\"120\""), "{table}");
    assert!(table.contains("<w:tblCaption w:val=\"Comparison of surveyed methods\"/>"), "{table}");
    assert!(errors(&t.ok(&["validate", s(&out)])).is_empty());
}

/// A plan that fails any check publishes nothing: wrong match count, a
/// verify that does not hold, a part outside the allowed list, an existing
/// output without --force.
#[test]
fn rejected_plans_are_atomic() {
    let t = Scratch::new("atomic");
    let p = t.copy_fixture("design-report", "design");
    t.ok(&["build", s(&p), "--emit", "docx"]);
    let docx = p.join("out/design.docx");
    let base = sha(&std::fs::read(&docx).unwrap());
    let plans = [
        // One heading was expected; there are three.
        json!({"edits": [{"id": "count", "select": {"role": "heading"}, "expect_count": 1,
            "op": "set", "property": "paragraph.space_after_pt", "value": 3}]}),
        // The first edit is fine; the second one's verify fails.
        json!({"edits": [
            {"id": "ok", "select": {"text^": "Design of a Small"}, "op": "set", "property": "paragraph.space_after_pt", "value": 3},
            {"id": "bad", "select": {"text^": "Example Author"}, "op": "set", "property": "paragraph.space_after_pt", "value": 3,
             "verify": [{"xpath": "w:pPr/w:spacing/@w:after", "equals": "999"}]}]}),
        // Styles are not in the allowed parts.
        json!({"allowed_parts": ["word/document.xml"], "edits": [{"id": "style", "select": {"part": "word/styles.xml",
            "xpath": "/w:styles/w:docDefaults"}, "op": "remove"}]}),
    ];
    for (i, mut plan) in plans.into_iter().enumerate() {
        plan["schema"] = json!("mdpack.patch/1");
        plan["base_sha256"] = json!(base);
        let out = t.path(&format!("out {i}.docx"));
        let (code, v) = t.run(&["patch", s(&docx), "--plan", "-", "-o", s(&out)], Some(&plan.to_string()));
        assert_eq!(code, 4, "plan {i}: {v:#}");
        assert_eq!(v["data"]["written"], false, "plan {i}");
        assert!(!out.exists(), "plan {i} wrote output");
    }
    let leftovers: Vec<_> = std::fs::read_dir(&t.root)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(".mdpack"))
        .collect();
    assert!(leftovers.is_empty(), "temporary files left: {leftovers:?}");

    // An existing output is never replaced without --force.
    let taken = t.path("taken.docx");
    std::fs::write(&taken, b"keep me").unwrap();
    let plan = json!({"schema": "mdpack.patch/1", "base_sha256": base, "edits": []});
    let (code, v) = t.run(&["patch", s(&docx), "--plan", "-", "-o", s(&taken)], Some(&plan.to_string()));
    assert_ne!(code, 0, "{v:#}");
    assert_eq!(std::fs::read(&taken).unwrap(), b"keep me");
}

/// Leading and spacing reach Word as the template says: exact 20 pt in the
/// thesis body, the survey body's rule, and roman front matter ending at the
/// contents in both outputs.
#[test]
fn typography_reaches_both_outputs() {
    let t = Scratch::new("typography");
    let thesis = t.path("thesis \u{8bba}\u{6587}");
    t.ok(&["init", "--template", "xidian-graduate", s(&thesis)]);
    let build = t.ok(&["build", s(&thesis)]);
    let docx = std::fs::read(t.path(output(&build, "docx")["path"].as_str().unwrap())).unwrap();
    let styles = part(&docx, "word/styles.xml");
    let normal = &styles[styles.find("w:styleId=\"Normal\"").expect("Normal style")..];
    let normal = &normal[..normal.find("</w:style>").unwrap()];
    assert!(normal.contains("w:line=\"400\"") && normal.contains("w:lineRule=\"exact\""), "{normal}");
    let xml = part(&docx, "word/document.xml");
    assert_eq!(xml.matches("w:fmt=\"lowerRoman\"").count(), 1);
    assert!(xml.find("lowerRoman") < xml.find("w:fmt=\"decimal\""));
    // Bold Chinese stays bold in the PDF when the family has no bold face.
    let typ = std::fs::read_to_string(thesis.join("out/.mdpack/thesis.typ")).unwrap();
    let synthetic = codes(&build).iter().any(|c| c == "font.synthetic_bold");
    assert_eq!(synthetic, typ.contains("text(stroke: 0.028em + text.fill, it)"), "{:?}", codes(&build));

    let pv = t.path("pv");
    let preview = t.ok(&["preview", s(&thesis), "--pages", "1-9", "--out-dir", s(&pv)]);
    let map: Value = serde_json::from_slice(&std::fs::read(pv.join("placement.json")).unwrap()).unwrap();
    let labels: Vec<Value> = map["pages"].as_array().unwrap().iter().map(|p| p["label"].clone()).collect();
    assert_eq!(labels, json!([null, "i", "ii", "iii", "iv", "1", "2", "3", "4"]).as_array().unwrap().clone());
    assert!(preview["data"]["images"].as_array().unwrap().len() == 9);
}

/// Recovery: a built DOCX comes back as Markdown, and the 1.x portable round
/// trip still works on a single file.
#[test]
fn recovery_from_built_and_portable_documents() {
    let t = Scratch::new("recovery");
    let p = t.copy_fixture("design-report", "design");
    t.ok(&["build", s(&p), "--emit", "docx"]);
    let back = t.path("recovered \u{6062}\u{590d}");
    let out = Command::new(env!("CARGO_BIN_EXE_mdpack"))
        .args(["unpack", s(&p.join("out/design.docx")), "-o", s(&back)])
        .env_clear()
        .env("HOME", &t.home)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let md = std::fs::read_to_string(back.join("design.md")).unwrap();
    for want in ["Overview", "Design", "| Stage", "Layout Without Surprises"] {
        assert!(md.contains(want), "missing {want:?} in:\n{md}");
    }

    let note = t.path("note \u{7b14}\u{8bb0}.md");
    std::fs::write(&note, "# Title\n\nText with **bold** and $x^2$.\n").unwrap();
    let docx = t.path("note.docx");
    let made = Command::new(env!("CARGO_BIN_EXE_mdpack"))
        .args(["docx", "--portable", s(&note), "-o", s(&docx)])
        .env_clear()
        .env("HOME", &t.home)
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    let back = t.path("note back");
    let un = Command::new(env!("CARGO_BIN_EXE_mdpack"))
        .args(["unpack", s(&docx), "-o", s(&back)])
        .env_clear()
        .env("HOME", &t.home)
        .output()
        .unwrap();
    assert!(un.status.success(), "{}", String::from_utf8_lossy(&un.stderr));
    let found: Vec<_> = std::fs::read_dir(&back)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "md"))
        .collect();
    assert_eq!(found.len(), 1);
    assert_eq!(std::fs::read_to_string(found[0].path()).unwrap(), std::fs::read_to_string(&note).unwrap());
}

/// The agent loop, replayed: start a survey, let `check` say what is missing,
/// act only on the diagnostics' own file, rule and repair fields, and stop
/// when the course checks have nothing left but the human reviews.
#[test]
fn agent_autonomy_replay() {
    let t = Scratch::new("agent replay");
    let dir = t.path("survey \u{4f5c}\u{4e1a}");
    t.ok(&["init", "--template", "xidian-cyber-survey", s(&dir)]);
    let first = t.ok(&["check", s(&dir)]);
    let empty: Vec<&Value> = first["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["code"] == "course.section_empty")
        .collect();
    assert!(!empty.is_empty(), "{first:#}");

    // Fill every empty section the diagnostics point at, in its own file.
    let mut filled = 0;
    for d in &empty {
        assert!(d["repair"]["description"].as_str().is_some_and(|r| !r.is_empty()), "{d:#}");
        let Some(file) = d["source"]["file"].as_str() else { continue };
        let path = dir.join(file);
        let text = std::fs::read_to_string(&path).unwrap();
        let body = "\u{8fd9}\u{91cc}\u{662f}\u{4e00}\u{6bb5}\u{5408}\u{6210}\u{7684}\u{6b63}\u{6587}\u{3002}";
        let new: String = text
            .lines()
            .map(|l| if l.contains("[[TODO") && !l.starts_with('#') { body.to_owned() } else { l.to_owned() })
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&path, format!("{new}\n{body}\n")).unwrap();
        filled += 1;
    }
    assert!(filled > 0);
    let second = t.ok(&["check", s(&dir)]);
    let left = codes(&second).iter().filter(|c| *c == "course.section_empty").count();
    assert_eq!(left, 0, "{second:#}");
    // What stays is for people: originality and evidence are never certified.
    assert!(codes(&second).iter().any(|c| c == "course.review"));
    assert!(errors(&second).is_empty(), "{second:#}");
    let course = t.ok(&["course", "check", s(&dir)]);
    assert_ne!(course["data"]["certified"], true);
}

/// examples/agent/README.md, step by step: the checked-in example cannot drift
/// from what the binary says.
#[test]
fn checked_in_repair_example_replays() {
    let t = Scratch::new("repair example");
    let dir = t.path("repair \u{4fee}\u{590d}");
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/agent/repair"), &dir);

    let (code, first) = t.run(&["check", s(&dir), "--severity", "error"], None);
    assert_eq!(code, 1, "{first:#}");
    let errs = errors(&first);
    assert_eq!(errs.len(), 2, "{first:#}");
    let xref = errs.iter().find(|d| d["code"] == "xref.missing_label").expect("missing label");
    assert_eq!(xref["expected"], "eq:memory");
    assert_eq!(xref["observed"], "eq:memroy");
    assert_eq!(xref["source"]["file"], "content/03-evaluation.md");
    assert_eq!(xref["source"]["line"], 5);
    assert_eq!(xref["repair"]["scope"], "source");
    let todo = errs.iter().find(|d| d["code"] == "project.placeholder").expect("placeholder");
    assert_eq!(todo["source"]["line"], 7);

    // The repair an agent derives from those two diagnostics alone.
    let file = dir.join(xref["source"]["file"].as_str().unwrap());
    let fixed = std::fs::read_to_string(&file).unwrap();
    let mut lines: Vec<String> = fixed.lines().map(str::to_owned).collect();
    let wrong = format!("@{}", xref["observed"].as_str().unwrap());
    let right = format!("@{}", xref["expected"].as_str().unwrap());
    lines[4] = lines[4].replace(&wrong, &right);
    lines[6] = "Both stages ran in well under a second on every synthetic input.".into();
    std::fs::write(&file, lines.join("\n") + "\n").unwrap();

    let second = t.ok(&["check", s(&dir)]);
    assert!(errors(&second).is_empty(), "{second:#}");
    let build = t.ok(&["build", s(&dir), "--emit", "docx,pdf"]);
    let set = build["data"]["submission_set"].as_array().unwrap();
    assert_eq!(set.len(), 2);
    assert!(set.iter().all(|p| !p.as_str().unwrap().contains(".mdpack")));
    assert_eq!(targets(&dir)["eq:memory"], "Eq. (2-2)");
    let docx = dir.join("out/design.docx");
    let q = t.ok(&["query", s(&docx), "--selector", "text~=bounded by"]);
    let text = q["data"]["matches"][0]["paragraph"]["text"].as_str().unwrap().replace('\u{a0}', " ");
    assert_eq!(text, "The worst case is bounded by Eq. (2-2).");
    t.ok(&["validate", s(&docx)]);
    let before = sha(&std::fs::read(&docx).unwrap());
    t.ok(&["build", s(&dir), "--emit", "docx,pdf"]);
    assert_eq!(sha(&std::fs::read(&docx).unwrap()), before);
}

/// Typora task items and repeated footnotes, in the PDF: the box and the note
/// number run into their text, and a note cited twice keeps one number.
#[test]
fn task_items_and_repeated_notes_in_the_pdf() {
    let t = Scratch::new("notes");
    let dir = t.path("notes");
    std::fs::create_dir_all(dir.join("content")).unwrap();
    std::fs::write(
        dir.join("mdpack.toml"),
        "[project]\ntemplate = \"report\"\nfiles = [\"content/a.md\"]\noutput = \"n\"\n\n[meta]\ntitle = \"Notes\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("content/a.md"),
        "# Notes\n\n- [ ] open task\n- [x] done task\n\nOne[^a], two[^b], one again[^a].\n\n[^a]: First note.\n[^b]: Second note.\n",
    )
    .unwrap();
    t.ok(&["build", s(&dir), "--emit", "pdf"]);
    let typ = std::fs::read_to_string(dir.join("out/.mdpack/n.typ")).unwrap();
    assert!(typ.contains("#\"\u{2610} \"#\"open task\""), "{typ}");
    assert!(!typ.contains("\u{2610} \"#par["), "{typ}");
    assert_eq!(typ.matches("#footnote[").count(), 2, "{typ}");
    assert!(typ.contains("#footnote[#\"First note.\"]<mdp-fn1>"), "{typ}");
    assert!(typ.contains("#footnote(<mdp-fn1>)"), "{typ}");
}

/// The Typora syntax sample as a project: both outputs, nothing silently lost.
#[test]
fn typora_syntax_sample_builds_both_outputs() {
    let t = Scratch::new("typora");
    let dir = t.path("typora \u{8bed}\u{6cd5}");
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(examples.join("typora-syntax.md"), dir.join("typora-syntax.md")).unwrap();
    copy_dir(&examples.join("images"), &dir.join("images"));
    std::fs::write(
        dir.join("mdpack.toml"),
        "[project]\ntemplate = \"report\"\nfiles = [\"typora-syntax.md\"]\noutput = \"typora\"\n\n[meta]\ntitle = \"Typora\"\n",
    )
    .unwrap();
    let build = t.ok(&["build", s(&dir), "--emit", "docx,pdf"]);
    assert!(errors(&build).is_empty(), "{build:#}");
    let c = codes(&build);
    // What cannot be shown is reported once, by line, for both writers.
    for (code, n) in [("docx.note", 2), ("diagram.raw", 1)] {
        assert_eq!(c.iter().filter(|x| *x == code).count(), n, "{code}: {c:?}");
    }
    assert!(!c.iter().any(|x| x == "markdown.parse" || x == "asset.missing"), "{c:?}");
    let pdf = output(&build, "pdf");
    assert!(pdf["pages"].as_u64().unwrap() >= 10, "{pdf}");
    let typ = std::fs::read_to_string(dir.join("out/.mdpack/typora.typ")).unwrap();
    for label in ["\u{6ce8}", "\u{63d0}\u{793a}", "\u{91cd}\u{8981}", "\u{8b66}\u{544a}", "\u{6ce8}\u{610f}"]
    {
        assert!(typ.contains(&format!("#strong[#\"{label}\"]")), "callout {label}");
    }
}
