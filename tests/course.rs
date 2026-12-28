//! Course boundary cases on the built binary: counts by scope, the 159 s cue
//! plan, exact video limits, evidence that stays unverified, and section roles.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use mdpack::course::mp4;
use serde_json::Value;

fn mdpack(args: &[&str], dir: &Path) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_mdpack")).args(args).current_dir(dir).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    assert_eq!(v["exit_code"].as_u64(), out.status.code().map(|c| c as u64), "{text}");
    v
}

/// A scratch directory whose path has a space and non-ASCII letters.
fn scratch(name: &str) -> PathBuf {
    let d =
        std::env::temp_dir().join(format!("mdpack course \u{6d4b}\u{8bd5} {name} {}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            fs::copy(e.path(), t).unwrap();
        }
    }
}

fn stress(name: &str) -> (PathBuf, PathBuf) {
    let root = scratch(name);
    let p = root.join("survey stress");
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/projects/survey-stress"), &p);
    (root, p)
}

fn codes(v: &Value) -> Vec<(String, String)> {
    v["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["code"].as_str().unwrap().to_owned(), d["severity"].as_str().unwrap().to_owned()))
        .collect()
}

fn has(v: &Value, code: &str, severity: &str) -> bool {
    codes(v).iter().any(|(c, s)| c == code && s == severity)
}

#[test]
fn seven_cues_ending_at_159_seconds_leave_21() {
    let (root, p) = stress("cues");
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    let plan = &v["data"]["recording"]["plan"];
    assert_eq!(plan["kind"], "estimated");
    assert_eq!(plan["cues"].as_array().unwrap().len(), 7);
    assert_eq!(plan["final_time"], "2:39");
    assert_eq!(plan["final_seconds"], 159);
    assert_eq!(plan["margin_seconds"], 21);
    assert_eq!(plan["gaps"].as_array().unwrap().len(), 0);
    assert_eq!(plan["status"], "within");
    // No footage: the plan is an estimate and visibility is unverified.
    assert!(has(&v, "course.recording_unmeasured", "unverified"));
    assert!(!has(&v, "course.presenter_visibility", "review"));
    // The same plan file alone.
    let w = mdpack(&["course", "--cues", "survey stress/recording/cues.toml", "--json"], &root);
    assert_eq!(w["data"]["plan"]["margin_seconds"], 21);
    // A gap and an overlap.
    let cues = p.join("recording/cues.toml");
    let t = fs::read_to_string(&cues)
        .unwrap()
        .replace("start = \"0:40\"", "start = \"0:45\"")
        .replace("start = \"2:05\"", "start = \"2:00\"");
    fs::write(&cues, t).unwrap();
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    let plan = &v["data"]["recording"]["plan"];
    assert_eq!(plan["gaps"][0]["from"], 40);
    assert_eq!(plan["overlaps"][0]["seconds"], 5);
    assert!(has(&v, "course.cue_gap", "warning") && has(&v, "course.cue_overlap", "warning"));
    // Past the limit.
    let t = fs::read_to_string(&cues).unwrap().replace("end = \"2:39\"", "end = \"3:00.001\"");
    fs::write(&cues, t).unwrap();
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    assert!(has(&v, "course.plan_over", "error"), "{v}");
    assert_eq!(v["data"]["recording"]["plan"]["margin_seconds"], -0.001);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn video_limit_is_exact() {
    let root = scratch("video");
    let at = root.join("at limit.mp4");
    let over = root.join("just over.mp4");
    let small = root.join("small.mp4");
    fs::write(&at, mp4::synthetic(30_000, 180 * 30_000, 1920, 1080, true)).unwrap();
    fs::write(&over, mp4::synthetic(30_000, 180 * 30_000 + 1, 1280, 720, true)).unwrap();
    fs::write(&small, mp4::synthetic(1000, 60_000, 640, 360, false)).unwrap();
    let v = mdpack(&["course", "--video", "at limit.mp4", "--json"], &root);
    assert_eq!(v["exit_code"], 0, "{v}");
    assert_eq!(v["data"]["video"]["status"], "within");
    assert_eq!(v["data"]["video"]["kind"], "measured");
    assert_eq!(v["data"]["video"]["height"], 1080);
    assert!(has(&v, "course.presenter_visibility", "review"));
    let v = mdpack(&["course", "--video", "just over.mp4", "--json"], &root);
    assert_eq!(v["exit_code"], 1);
    assert!(has(&v, "course.video_over", "error"));
    assert_eq!(v["data"]["video"]["duration"], "just over 180.001 s (5400001/30000)");
    let v = mdpack(&["course", "--video", "small.mp4", "--json"], &root);
    assert!(has(&v, "course.video_resolution", "warning") && has(&v, "course.video_no_audio", "warning"));
    fs::write(root.join("not.mp4"), b"plain text, not a video").unwrap();
    let v = mdpack(&["course", "--video", "not.mp4", "--json"], &root);
    assert!(has(&v, "course.video_unreadable", "unverified"));
    assert_eq!(v["data"]["video"]["status"], "unknown");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn project_video_and_missing_footage() {
    let (root, p) = stress("footage");
    let cues = p.join("recording/cues.toml");
    let t = fs::read_to_string(&cues).unwrap();
    fs::write(&cues, format!("video = \"recording/\u{5f55}\u{50cf} final.mp4\"\n{t}")).unwrap();
    // Named but absent: unverified, no review item.
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    assert!(has(&v, "course.video_missing", "unverified"));
    assert!(!has(&v, "course.presenter_visibility", "review"));
    fs::write(
        p.join("recording/\u{5f55}\u{50cf} final.mp4"),
        mp4::synthetic(600, 159 * 600, 1280, 720, true),
    )
    .unwrap();
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    assert_eq!(v["data"]["recording"]["video"]["seconds"], 159.0);
    assert!(has(&v, "course.presenter_visibility", "review"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn counts_by_scope_and_an_over_budget_warning() {
    let (root, p) = stress("budget");
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    let c = &v["data"]["counts"];
    let s = &c["scopes"];
    for k in ["prose", "abstract", "abstract_and_prose", "captions", "table_cells", "headings", "visible"] {
        assert!(s[k]["word"].as_u64().unwrap() > 0, "{k}: {s}");
    }
    let n = |k: &str| s[k]["word"].as_u64().unwrap();
    assert_eq!(n("abstract_and_prose"), n("abstract") + n("prose"));
    assert_eq!(n("visible"), n("abstract_and_prose") + n("captions") + n("table_cells") + n("headings"));
    assert_eq!(c["budget"]["status"], "within");
    // Same counts on a second run.
    let again = mdpack(&["course", "survey stress", "--json"], &root);
    assert_eq!(again["data"]["counts"], v["data"]["counts"]);

    // Make the prose long: the warning names its scope and nothing is trimmed.
    let f = p.join("content/04-assessment.md");
    let mut t = fs::read_to_string(&f).unwrap();
    let para = "\n\n\u{9694}\u{79bb}\u{6267}\u{884c}\u{7684}\u{5f00}\u{9500}\u{503c}\u{5f97}\u{8fdb}\u{4e00}\u{6b65}\u{5206}\u{6790}\u{3002}".repeat(250);
    t.push_str(&para);
    fs::write(&f, &t).unwrap();
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    let d = v["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "course.budget_over")
        .expect("budget_over");
    assert_eq!(d["severity"], "warning");
    assert_eq!(d["observed"]["scope"], "prose");
    assert!(d["observed"]["value"].as_u64().unwrap() > 3000);
    assert_eq!(v["data"]["counts"]["budget"]["mode"], "guidance");
    assert_eq!(fs::read_to_string(&f).unwrap(), t, "the source must not change");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn evidence_is_never_inferred() {
    let (root, p) = stress("evidence");
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    assert!(has(&v, "course.evidence_missing", "unverified"));
    assert!(has(&v, "course.no_eligible_paper", "unverified"));
    assert_eq!(v["data"]["evidence"]["papers"][0]["verified_by_mdpack"], false);

    let m = p.join("mdpack.toml");
    let base = fs::read_to_string(&m).unwrap();
    let fill = |year: u32, ccf: &str, kind: &str| {
        base.replace("accepted_year = 0", &format!("accepted_year = {year}"))
            .replace(
                "acceptance_source = \"\"",
                "acceptance_source = \"proceedings table of contents (offline copy)\"",
            )
            .replace("edition = \"\"", "edition = \"47th\"")
            .replace("paper_type = \"\"", &format!("paper_type = \"{kind}\""))
            .replace("track = \"\"", "track = \"main\"")
            .replace("ccf_category = \"\"", &format!("ccf_category = \"{ccf}\""))
            .replace("ccf_list_version = \"\"", "ccf_list_version = \"example edition\"")
            .replace("ccf_list_source = \"\"", "ccf_list_source = \"printed list (offline copy)\"")
            .replace("relevance = \"\"", "relevance = \"agent security\"")
    };
    fs::write(&m, fill(2026, "A", "full")).unwrap();
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    assert!(has(&v, "course.evidence_review", "review"), "{:?}", codes(&v));
    assert!(!has(&v, "course.no_eligible_paper", "unverified"));
    assert_eq!(v["data"]["evidence"]["papers"][0]["status"], "recorded");

    fs::write(&m, fill(2025, "B", "short")).unwrap();
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    assert!(has(&v, "course.evidence_conflict", "warning"));
    assert_eq!(v["data"]["evidence"]["papers"][0]["conflicts"].as_array().unwrap().len(), 3);

    fs::write(&m, fill(2026, "A?", "full")).unwrap();
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    assert!(has(&v, "course.evidence_incomplete", "unverified"));
    assert_eq!(v["data"]["evidence"]["papers"][0]["status"], "incomplete");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn section_roles_accept_combined_headings() {
    let (root, p) = stress("roles");
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    let st = v["data"]["structure"]["sections"].as_array().unwrap().clone();
    assert!(st.iter().all(|s| s["status"] == "present"), "{st:?}");
    // Merge background and related work under one heading.
    let a = fs::read_to_string(p.join("content/01-background.md")).unwrap();
    fs::write(
        p.join("content/01-background.md"),
        a.replace(
            "# \u{7814}\u{7a76}\u{80cc}\u{666f}\u{4e0e}\u{610f}\u{4e49}",
            "# \u{7814}\u{7a76}\u{80cc}\u{666f}\u{4e0e}\u{76f8}\u{5173}\u{5de5}\u{4f5c}",
        ),
    )
    .unwrap();
    let b = fs::read_to_string(p.join("content/02-related-work.md")).unwrap();
    fs::write(p.join("content/02-related-work.md"), b.replace("# \u{76f8}\u{5173}\u{5de5}\u{4f5c}", "##"))
        .unwrap();
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    let st = v["data"]["structure"]["sections"].as_array().unwrap();
    let role = |r: &str| st.iter().find(|s| s["role"] == r).unwrap()["status"].clone();
    assert_eq!(role("background"), "present");
    assert_eq!(role("related_work"), "present");
    // Drop the conclusion heading: a draft warns, a final build fails.
    let c = fs::read_to_string(p.join("content/06-conclusion.md")).unwrap();
    fs::write(p.join("content/06-conclusion.md"), c.replace("# \u{7ed3}\u{8bba}\n", "")).unwrap();
    let v = mdpack(&["course", "survey stress", "--json"], &root);
    assert!(has(&v, "course.section_missing", "warning"));
    let v = mdpack(&["course", "survey stress", "--final", "--json"], &root);
    assert!(has(&v, "course.section_missing", "error"));
    assert_eq!(v["exit_code"], 1);
    let _ = fs::remove_dir_all(root);
}
