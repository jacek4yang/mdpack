//! `mdpack diagram` on the built binary: drawing, measuring and asserting.
#![cfg(feature = "diagrams")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

fn run(args: &[&str], stdin: Option<&str>, dir: &Path) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_mdpack"))
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin.unwrap_or("").as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
    assert_eq!(v["exit_code"].as_u64(), out.status.code().map(|c| c as u64), "{text}");
    v
}

fn here() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn codes(v: &Value) -> Vec<String> {
    v["diagnostics"].as_array().unwrap().iter().map(|d| d["code"].as_str().unwrap().to_owned()).collect()
}

const FLOW: &str =
    "flowchart LR\n  A[\u{5f00}\u{59cb}] --> B{\u{68c0}\u{67e5}}\n  B -->|yes| C[Done]\n  B -->|no| A\n";

#[test]
fn flowchart_from_stdin_with_assertions() {
    let v = run(
        &[
            "diagram",
            "-",
            "--json",
            "--expect-label",
            "\u{5f00}\u{59cb}",
            "--expect-edge",
            "A->B",
            "--expect-edge",
            "\u{68c0}\u{67e5}->Done",
        ],
        Some(FLOW),
        &here(),
    );
    assert_eq!(v["exit_code"], 0, "{v}");
    let d = &v["data"];
    assert_eq!(d["counts"]["nodes"], 3);
    assert_eq!(d["counts"]["edges"], 3);
    assert_eq!(d["counts"]["clipped"], 0);
    assert_eq!(d["edges_named"], true);
    assert_eq!(d["units"], "px");
    for n in d["nodes"].as_array().unwrap() {
        let s = n["shape"].as_array().unwrap();
        assert!(s[2].as_f64().unwrap() > 0.0 && s[3].as_f64().unwrap() > 0.0, "{n}");
    }
    // A wrong direction and a missing label are reported.
    let v = run(
        &["diagram", "-", "--json", "--expect-edge", "C->A", "--expect-label", "Nowhere"],
        Some(FLOW),
        &here(),
    );
    assert_eq!(v["exit_code"], 1);
    assert_eq!(codes(&v), ["diagram.label_missing", "diagram.edge_missing"]);
}

#[test]
fn clipped_text_fails() {
    let v = run(&["diagram", "tests/fixtures/diagrams/clipped.svg", "--json"], None, &here());
    assert_eq!(v["exit_code"], 1, "{v}");
    let clipped: Vec<&Value> =
        v["diagnostics"].as_array().unwrap().iter().filter(|d| d["code"] == "diagram.text_clipped").collect();
    assert_eq!(clipped.len(), 1, "{v}");
    assert_eq!(clipped[0]["id"], "gateway");
    assert!(clipped[0]["repair"].is_object(), "{}", clipped[0]);
    assert_eq!(v["data"]["counts"]["clipped"], 1);
    assert!(
        run(
            &["diagram", "tests/fixtures/diagrams/clipped.svg", "--json", "--expect-edge", "gateway->store"],
            None,
            &here()
        )["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["code"] != "diagram.edge_missing")
    );
}

#[test]
fn bad_source_names_its_line() {
    let dir = std::env::temp_dir().join(format!("mdpack diagram \u{56fe} {}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("bad.mmd"), "flowchart LR\n  A --> B\n  B --> -->\n").unwrap();
    let v = run(&["diagram", "bad.mmd", "--json"], None, &dir);
    assert_eq!(v["exit_code"], 1);
    assert_eq!(codes(&v), ["diagram.invalid"]);
    assert_eq!(v["diagnostics"][0]["source"]["file"], "bad.mmd", "{v}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn writes_png_and_svg_without_clobbering() {
    let dir = std::env::temp_dir().join(format!("mdpack diagram \u{8f93}\u{51fa} {}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let v = run(&["diagram", "-", "-o", "\u{56fe} 1.png", "--json"], Some(FLOW), &dir);
    assert_eq!(v["data"]["output"]["format"], "png");
    let png = std::fs::read(dir.join("\u{56fe} 1.png")).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(v["data"]["output"]["bytes"], png.len());
    let v = run(&["diagram", "-", "-o", "\u{56fe} 1.png", "--json"], Some(FLOW), &dir);
    assert_eq!(v["exit_code"], 1, "an existing file is kept without --force");
    assert_eq!(std::fs::read(dir.join("\u{56fe} 1.png")).unwrap(), png);
    let v = run(&["diagram", "-", "-o", "flow.svg", "--json"], Some(FLOW), &dir);
    assert_eq!(v["data"]["output"]["text"], "outlines");
    let svg = std::fs::read_to_string(dir.join("flow.svg")).unwrap();
    assert!(svg.starts_with("<svg") && !svg.contains("<text"), "text is drawn as outlines");
    // Same input, same bytes.
    let again = run(&["diagram", "-", "-o", "flow2.svg", "--json"], Some(FLOW), &dir);
    assert_eq!(again["data"]["output"]["sha256"], v["data"]["output"]["sha256"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ten_families_draw_and_fit() {
    let cases = [
        ("flowchart", "flowchart.mmd", true),
        ("sequence", "sequence.mmd", true),
        ("class", "class.mmd", false),
        ("state", "state.mmd", false),
        ("er", "er.mmd", false),
        ("gantt", "gantt.mmd", false),
        ("pie", "pie.mmd", false),
        ("mindmap", "mindmap.mmd", false),
        ("timeline", "timeline.mmd", false),
        ("git", "git.mmd", false),
    ];
    for (name, file, named) in cases {
        let path = format!("tests/diagrams/{file}");
        let v = run(&["diagram", &path, "--json", "--expect-edge", "x->y"], None, &here());
        let c = &v["data"]["counts"];
        assert!(c["labels"].as_u64().unwrap() > 0, "{name}: {c}");
        assert_eq!(c["clipped"], 0, "{name}: {v}");
        assert_eq!(c["outside"], 0, "{name}: {v}");
        assert_eq!(v["data"]["edges_named"], named, "{name}");
        let want = if named { "diagram.edge_missing" } else { "diagram.edges_unmeasured" };
        assert!(codes(&v).iter().any(|c| c == want), "{name}: {:?}", codes(&v));
    }
}

#[test]
fn axis_labels_past_the_edge_grow_the_drawing() {
    // Merman puts the top tick of a chart axis half above the canvas; the
    // drawing grows instead of cutting the label.
    let v = run(&["diagram", "tests/diagrams/axis-edge.mmd", "--json"], None, &here());
    assert_eq!(v["exit_code"], 0, "{v}");
    assert_eq!(v["data"]["counts"]["outside"], 0, "{v}");
    assert!(v["data"]["canvas"]["height"].as_f64().unwrap() > 500.0, "{v}");
}
