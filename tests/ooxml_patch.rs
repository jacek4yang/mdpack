//! `query`, `patch`, `diff` and `validate` on an "imported" DOCX: nonstandard
//! namespace prefixes, a header shared by two sections, an extension part and
//! text split across runs. Every rejected plan must leave no output behind.

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
const META: &str = "urn:example:meta";

fn document() -> String {
    format!(
        concat!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
            "\n",
            r#"<ns0:document xmlns:ns0="{W}" xmlns:ns1="{R}" xmlns:mc="{MC}" xmlns:w14="{W14}" mc:Ignorable="w14">"#,
            "<ns0:body>",
            r#"<ns0:p><ns0:pPr><ns0:pStyle ns0:val="Title"/><ns0:spacing ns0:after="240" ns0:afterLines="100"/></ns0:pPr>"#,
            r#"<ns0:bookmarkStart ns0:id="0" ns0:name="doc_title"/><ns0:r><ns0:t xml:space="preserve">Imported </ns0:t></ns0:r>"#,
            r#"<ns0:r><ns0:rPr><ns0:b/></ns0:rPr><ns0:t>Report</ns0:t></ns0:r><ns0:bookmarkEnd ns0:id="0"/></ns0:p>"#,
            "\n  ",
            r#"<ns0:p w14:paraId="1A2B3C4D"><ns0:r><ns0:t xml:space="preserve">Results show </ns0:t></ns0:r>"#,
            r#"<ns0:r><ns0:t>a 12</ns0:t></ns0:r><ns0:r><ns0:t>% gain.</ns0:t></ns0:r></ns0:p>"#,
            r#"<ns0:p><ns0:pPr><ns0:sectPr><ns0:headerReference ns0:type="even" ns1:id="rId2"/><ns0:pgSz ns0:w="11906" ns0:h="16838"/></ns0:sectPr></ns0:pPr>"#,
            r#"<ns0:r><ns0:t>End of part one</ns0:t></ns0:r></ns0:p>"#,
            r#"<ns0:p><ns0:r><ns0:t>Part two</ns0:t></ns0:r></ns0:p>"#,
            r#"<ns0:sectPr><ns0:headerReference ns0:type="even" ns1:id="rId2"/><ns0:pgSz ns0:w="11906" ns0:h="16838"/></ns0:sectPr>"#,
            "</ns0:body></ns0:document>"
        ),
        W = W,
        R = R,
        MC = MC,
        W14 = W14
    )
}

fn parts() -> Vec<(&'static str, String)> {
    vec![
        (
            "[Content_Types].xml",
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
                r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
                r#"<Default Extension="xml" ContentType="application/xml"/>"#,
                r#"<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>"#,
                r#"<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>"#,
                r#"<Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/>"#,
                "</Types>"
            )
            .to_owned(),
        ),
        (
            "_rels/.rels",
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
                r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>"#,
                "</Relationships>"
            )
            .to_owned(),
        ),
        ("word/document.xml", document()),
        (
            "word/_rels/document.xml.rels",
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
                r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>"#,
                r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/header" Target="header1.xml"/>"#,
                r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml" Target="../customXml/item1.xml"/>"#,
                "</Relationships>"
            )
            .to_owned(),
        ),
        (
            "word/styles.xml",
            format!(
                concat!(
                    r#"<?xml version="1.0" encoding="UTF-8"?><s:styles xmlns:s="{W}">"#,
                    r#"<s:style s:type="paragraph" s:default="1" s:styleId="Normal"><s:name s:val="Normal"/><s:pPr><s:spacing s:after="160" s:line="259" s:lineRule="auto"/></s:pPr></s:style>"#,
                    r#"<s:style s:type="paragraph" s:styleId="Title"><s:name s:val="Title"/><s:basedOn s:val="Normal"/><s:pPr><s:spacing s:after="240"/><s:jc s:val="center"/></s:pPr></s:style>"#,
                    "</s:styles>"
                ),
                W = W
            ),
        ),
        (
            "word/header1.xml",
            format!(r#"<?xml version="1.0" encoding="UTF-8"?><h:hdr xmlns:h="{W}"><h:p><h:r><h:t>Even header</h:t></h:r></h:p></h:hdr>"#),
        ),
        (
            "customXml/item1.xml",
            format!(r#"<?xml version="1.0" encoding="UTF-8"?><x:meta xmlns:x="{META}"><x:status>draft</x:status></x:meta>"#),
        ),
    ]
}

fn docx(parts: &[(&str, String)]) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut out);
    let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (name, text) in parts {
        z.start_file(*name, opt).unwrap();
        z.write_all(text.as_bytes()).unwrap();
    }
    z.finish().unwrap();
    out.into_inner()
}

fn entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..z.len())
        .map(|i| {
            let mut f = z.by_index(i).unwrap();
            let mut b = Vec::new();
            f.read_to_end(&mut b).unwrap();
            (f.name().unwrap().to_string(), b)
        })
        .collect()
}

fn part(bytes: &[u8], name: &str) -> String {
    entries(bytes).into_iter().find(|(n, _)| n == name).map(|(_, b)| String::from_utf8(b).unwrap()).unwrap()
}

fn sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// A scratch directory whose path has a space and non-ASCII letters.
fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("mdpack ooxml \u{6d4b}\u{8bd5} {tag} {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(args: &[&str], stdin: Option<&str>) -> (i32, Value) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mdpack"));
    cmd.args(args).arg("--json");
    cmd.stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    if let Some(s) = stdin {
        child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
    }
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let v: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("stdout is not one JSON value ({e}):\n{text}"));
    assert_eq!(v["schema"], "mdpack.result/1");
    (out.status.code().unwrap(), v)
}

struct Case {
    dir: PathBuf,
    input: PathBuf,
    bytes: Vec<u8>,
}

impl Case {
    fn new(tag: &str) -> Self {
        let dir = scratch(tag);
        let bytes = docx(&parts());
        let input = dir.join("imported.docx");
        std::fs::write(&input, &bytes).unwrap();
        Self { dir, input, bytes }
    }

    fn plan(&self, mut plan: Value) -> PathBuf {
        if plan.get("base_sha256").is_none() {
            plan["base_sha256"] = json!(sha(&self.bytes));
        }
        plan["schema"] = json!("mdpack.patch/1");
        let p = self.dir.join("plan.json");
        std::fs::write(&p, serde_json::to_vec_pretty(&plan).unwrap()).unwrap();
        p
    }

    fn patch(&self, plan: Value) -> (i32, Value, Option<Vec<u8>>) {
        let p = self.plan(plan);
        let out = self.dir.join("revised.docx");
        let _ = std::fs::remove_file(&out);
        let (code, v) = run(&["patch", s(&self.input), "--plan", s(&p), "-o", s(&out)], None);
        // The input never changes.
        assert_eq!(std::fs::read(&self.input).unwrap(), self.bytes);
        (code, v, std::fs::read(&out).ok())
    }

    fn rejected(&self, plan: Value, code: &str) -> Value {
        let (exit, v, out) = self.patch(plan);
        assert_eq!(exit, 4, "{v:#}");
        assert!(out.is_none(), "a rejected plan wrote output");
        assert_eq!(v["data"]["written"], false);
        let codes: Vec<&str> =
            v["diagnostics"].as_array().unwrap().iter().filter_map(|d| d["code"].as_str()).collect();
        assert!(codes.contains(&code), "expected {code}, got {codes:?}");
        let names: Vec<String> = std::fs::read_dir(&self.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names.iter().all(|n| !n.starts_with(".mdpack-patch")),
            "temporary file left behind: {names:?}"
        );
        v
    }
}

fn s(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// Every entry not in `changed` is byte-identical after decompression.
fn untouched(before: &[u8], after: &[u8], changed: &[&str]) {
    let a = entries(before);
    let b = entries(after);
    for (name, data) in &a {
        if changed.contains(&name.as_str()) {
            continue;
        }
        let other = b.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("{name} vanished"));
        assert_eq!(&other.1, data, "{name} changed");
    }
}

#[test]
fn typed_edit_under_renamed_prefixes() {
    let c = Case::new("typed");
    let (code, v, out) = c.patch(json!({
        "allowed_parts": ["word/document.xml"],
        "edits": [{
            "id": "title-space",
            "select": {"role": "title"},
            "expect_count": 1,
            "expect": {"effective.space_after_pt": 12},
            "op": "set", "property": "space_after_pt", "value": 6,
            "verify": [
                {"xpath": "w:pPr/w:spacing/@w:after", "equals": "120"},
                {"xpath": "w:pPr/w:spacing/@w:afterLines", "absent": true},
                {"xpath": "w:pPr/w:spacing/@w:afterAutospacing", "absent": true}
            ]
        }]
    }));
    assert_eq!(code, 0, "{v:#}");
    let out = out.unwrap();
    let doc = part(&out, "word/document.xml");
    assert!(doc.contains(r#"<ns0:spacing ns0:after="120"/>"#), "{doc}");
    // Only that element changed; the rest of the part is the same text.
    assert_eq!(
        doc.replace(r#"<ns0:spacing ns0:after="120"/>"#, ""),
        document().replace(r#"<ns0:spacing ns0:after="240" ns0:afterLines="100"/>"#, "")
    );
    untouched(&c.bytes, &out, &["word/document.xml"]);
    assert_eq!(v["data"]["changes"]["modified"], json!(["word/document.xml"]));
    assert_eq!(v["data"]["artifacts"]["pdf_updated"], false);

    // Running it again on the result is "already applied", not a conflict.
    let rerun = c.dir.join("again.docx");
    let (code, v) = run(
        &["patch", s(&c.dir.join("revised.docx")), "--plan", s(&c.dir.join("plan.json")), "-o", s(&rerun)],
        None,
    );
    assert_eq!(code, 0, "{v:#}");
    assert_eq!(v["data"]["status"], "already_applied");
    assert!(!rerun.exists());
}

#[test]
fn text_found_by_bookends_across_runs() {
    let c = Case::new("text");
    let (code, v) = run(&["query", s(&c.input), "--selector", "text^=Results show;text$=gain."], None);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["count"], 1);
    assert_eq!(v["data"]["matches"][0]["paragraph"]["text"], "Results show a 12% gain.");
    assert_eq!(v["data"]["layout"]["measured"], false);
    let (code, v, out) = c.patch(json!({
        "allowed_parts": ["word/document.xml"],
        "edits": [{
            "select": {"text^": "Results show", "text$": "gain."},
            "expect": {"text": "Results show a 12% gain."},
            "op": "replace_text", "find": "a 12% gain", "replace": "a 15% gain",
            "verify": [{"xpath": ".", "equals": "Results show a 15% gain."}]
        }]
    }));
    assert_eq!(code, 0, "{v:#}");
    let doc = part(&out.unwrap(), "word/document.xml");
    // The run boundaries and the paraId stay.
    assert!(doc.contains(r#"<ns0:p w14:paraId="1A2B3C4D"><ns0:r><ns0:t xml:space="preserve">Results show </ns0:t></ns0:r><ns0:r><ns0:t>a 15% gain</ns0:t></ns0:r><ns0:r><ns0:t>.</ns0:t></ns0:r></ns0:p>"#), "{doc}");
}

#[test]
fn shared_even_header_is_copied_on_write() {
    let c = Case::new("header");
    let plan = json!({
        "allowed_parts": ["word/document.xml", "word/header*.xml", "word/_rels/document.xml.rels", "[Content_Types].xml"],
        "edits": [{
            "select": {"section": 1, "header": "even"},
            "op": "replace_text", "find": "Even header", "replace": "Part one header"
        }]
    });
    // Without the extra parts in scope the plan is refused.
    let narrow = c.rejected(
        json!({"allowed_parts": ["word/header1.xml"], "edits": plan["edits"].clone()}),
        "plan.scope",
    );
    assert!(narrow["data"]["parts_needed"].as_array().unwrap().len() >= 3);
    let (code, v, out) = c.patch(plan);
    assert_eq!(code, 0, "{v:#}");
    let out = out.unwrap();
    assert_eq!(part(&out, "word/header1.xml"), part(&c.bytes, "word/header1.xml"));
    let copy = part(&out, "word/header2.xml");
    assert!(copy.contains("<h:t>Part one header</h:t>"), "{copy}");
    let rels = part(&out, "word/_rels/document.xml.rels");
    assert!(rels.contains(r#"Id="rId4""#) && rels.contains(r#"Target="header2.xml""#), "{rels}");
    let doc = part(&out, "word/document.xml");
    let first = doc.find("headerReference").unwrap();
    assert!(doc[first..].starts_with(r#"headerReference ns0:type="even" ns1:id="rId4""#), "{doc}");
    assert_eq!(doc.matches(r#"ns1:id="rId2""#).count(), 1);
    assert!(part(&out, "[Content_Types].xml").contains("/word/header2.xml"));
    untouched(&c.bytes, &out, &["word/document.xml", "word/_rels/document.xml.rels", "[Content_Types].xml"]);
    let (code, v) = run(&["validate", s(&c.dir.join("revised.docx"))], None);
    assert_eq!(code, 0, "{v:#}");
}

#[test]
fn raw_edit_on_an_extension_part() {
    let c = Case::new("raw");
    let (code, v, out) = c.patch(json!({
        "allowed_parts": ["customXml/item1.xml"],
        "namespaces": {"m": META},
        "edits": [
            {"select": {"part": "customXml/item1.xml", "xpath": "/m:meta/m:status"},
             "expect": {"text": "draft"},
             "op": "set_text", "text": "final",
             "verify": [{"xpath": ".", "equals": "final"}]},
            {"select": {"part": "customXml/item1.xml", "xpath": "/m:meta"},
             "op": "insert", "position": "last_child", "xml": "<m:reviewed by=\"agent\"/>"}
        ]
    }));
    assert_eq!(code, 0, "{v:#}");
    let out = out.unwrap();
    assert_eq!(
        part(&out, "customXml/item1.xml"),
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><x:meta xmlns:x="{META}"><x:status>final</x:status><x:reviewed by="agent"/></x:meta>"#
        )
    );
    untouched(&c.bytes, &out, &["customXml/item1.xml"]);
}

#[test]
fn structural_selectors_ignore_prefixes() {
    let c = Case::new("select");
    let (code, v) = run(&["query", s(&c.input), "--selector", "/w:document/w:body/w:p[2]", "--xml"], None);
    assert_eq!(code, 0, "{v:#}");
    assert_eq!(v["data"]["matches"][0]["path"], "/w:document/w:body[1]/w:p[2]");
    assert!(v["data"]["matches"][0]["xml"].as_str().unwrap().starts_with("<ns0:p w14:paraId"));
    let (code, v) = run(&["query", s(&c.input), "--parts"], None);
    assert_eq!(code, 0);
    let parts = v["data"]["parts"].as_array().unwrap();
    let header = parts.iter().find(|p| p["part"] == "word/header1.xml").unwrap();
    assert_eq!(header["referenced_by"], json!(["word/document.xml#rId2"]));
    let (code, _) = run(&["query", s(&c.input), "--selector", "/q:document"], None);
    assert_eq!(code, 2, "an unbound prefix is a usage error");
}

#[test]
fn rejected_plans_write_nothing() {
    let c = Case::new("reject");
    let title_edit =
        json!({"select": {"role": "title"}, "op": "set", "property": "space_after_pt", "value": 6});
    c.rejected(json!({"base_sha256": "0".repeat(64), "allowed_parts": ["word/document.xml"], "edits": [title_edit.clone()]}), "plan.stale_base");
    c.rejected(json!({"allowed_parts": ["word/document.xml"], "edits": [{"select": {"role": "body"}, "op": "set", "property": "keep_next", "value": true}]}), "selector.ambiguous");
    c.rejected(json!({"allowed_parts": ["word/document.xml"], "edits": [{"select": {"text": "No such paragraph"}, "op": "set_text", "text": "x"}]}), "selector.no_match");
    // A valid first edit followed by one that breaks child order.
    c.rejected(
        json!({"allowed_parts": ["word/document.xml"], "edits": [
            title_edit.clone(),
            {"select": {"role": "title", "xpath": "/w:document/w:body/w:p[1]/w:pPr"}, "op": "insert", "position": "last_child", "xml": "<w:pStyle w:val=\"Other\"/>"}
        ]}),
        "plan.invalid_result",
    );
    c.rejected(
        json!({"allowed_parts": ["word/document.xml"], "edits": [
            {"select": {"role": "title"}, "op": "insert", "position": "after", "xml": "<w:p><w:bookmarkStart w:id=\"0\" w:name=\"again\"/><w:bookmarkEnd w:id=\"0\"/></w:p>"}
        ]}),
        "plan.invalid_result",
    );
    c.rejected(json!({"allowed_parts": ["word/document.xml"], "edits": [{"select": {"role": "title"}, "op": "insert", "xml": "<zz:p/>"}]}), "plan.bad_xml");
    c.rejected(
        json!({"allowed_parts": ["word/_rels/document.xml.rels"], "edits": [
            {"op": "add_rel", "source": "word/document.xml", "type": "oleObject", "target": "embeddings/x.bin"}
        ]}),
        "patch.disallowed_rel",
    );
    c.rejected(
        json!({"allowed_parts": ["word/_rels/document.xml.rels"], "edits": [
            {"op": "add_rel", "source": "word/document.xml", "type": "image", "target": "https://example.invalid/a.png", "external": true}
        ]}),
        "patch.disallowed_rel",
    );
    c.rejected(
        json!({"allowed_parts": ["word/_rels/document.xml.rels"], "edits": [
            {"op": "add_rel", "source": "word/document.xml", "type": "image", "target": "media/missing.png"}
        ]}),
        "rel.dangling",
    );
    c.rejected(
        json!({"allowed_parts": ["word/document.xml"], "edits": [
            title_edit.clone(),
            {"select": {"role": "title"}, "op": "set", "property": "space_after_pt", "value": 3}
        ]}),
        "plan.conflict",
    );
    c.rejected(
        json!({"allowed_parts": ["word/document.xml"], "edits": [{"select": {"role": "title"}, "expect": {"effective.space_after_pt": 20}, "op": "set", "property": "space_after_pt", "value": 6}]}),
        "plan.precondition",
    );
    c.rejected(json!({"allowed_parts": ["word/document.xml"], "edits": [{"select": {"text": "End of part one"}, "op": "remove"}]}), "plan.unsafe_remove");
    // A real run without a pinned base is refused; a dry run only warns.
    let p = c.dir.join("nobase.json");
    std::fs::write(
        &p,
        json!({"schema": "mdpack.patch/1", "allowed_parts": ["word/document.xml"], "edits": [title_edit]})
            .to_string(),
    )
    .unwrap();
    let (code, v) = run(&["patch", s(&c.input), "--plan", s(&p), "-o", s(&c.dir.join("nobase.docx"))], None);
    assert_eq!(code, 4, "{v:#}");
    assert!(!c.dir.join("nobase.docx").exists());
    let (code, v) =
        run(&["patch", s(&c.input), "--plan", "-", "--dry-run"], Some(&std::fs::read_to_string(&p).unwrap()));
    assert_eq!(code, 0, "{v:#}");
    assert_eq!(v["diagnostics"][0]["code"], "plan.no_base");
    assert_eq!(v["diagnostics"][0]["repair"]["suggestion"]["base_sha256"], sha(&c.bytes));
}

#[test]
fn outputs_are_not_overwritten_silently() {
    let c = Case::new("clobber");
    let plan = json!({"allowed_parts": ["word/document.xml"], "edits": [{"select": {"role": "title"}, "op": "set", "property": "align", "value": "left"}]});
    let p = c.plan(plan);
    let out = c.dir.join("taken.docx");
    std::fs::write(&out, b"keep me").unwrap();
    let (code, v) = run(&["patch", s(&c.input), "--plan", s(&p), "-o", s(&out)], None);
    assert_eq!(code, 1, "{v:#}");
    assert_eq!(std::fs::read(&out).unwrap(), b"keep me");
    let (code, _) = run(&["patch", s(&c.input), "--plan", s(&p), "-o", s(&out), "--force"], None);
    assert_eq!(code, 0);
    assert!(part(&std::fs::read(&out).unwrap(), "word/document.xml").contains(r#"<ns0:jc ns0:val="left"/>"#));
}

#[test]
fn zero_edit_round_trip_keeps_every_byte() {
    let c = Case::new("zero");
    let pkg = mdpack::ooxml::pkg::Pkg::open(c.bytes.clone()).unwrap();
    assert_eq!(pkg.to_bytes().unwrap(), c.bytes);
    let (code, v) = run(&["diff", s(&c.input), s(&c.input)], None);
    assert_eq!(code, 0);
    assert_eq!(v["data"]["identical_bytes"], true);
    assert_eq!(v["data"]["summary"]["parts_modified"], 0);
}

#[test]
fn signed_and_encrypted_files_are_read_only() {
    let dir = scratch("signed");
    let mut p = parts();
    p.push(("_xmlsignatures/sig1.xml", "<Signature/>".into()));
    let signed = dir.join("signed.docx");
    std::fs::write(&signed, docx(&p)).unwrap();
    let plan = dir.join("plan.json");
    std::fs::write(&plan, json!({"schema": "mdpack.patch/1", "base_sha256": sha(&std::fs::read(&signed).unwrap()), "allowed_parts": ["word/document.xml"], "edits": [{"select": {"role": "title"}, "op": "set", "property": "align", "value": "left"}]}).to_string()).unwrap();
    let (code, v) = run(&["patch", s(&signed), "--plan", s(&plan), "-o", s(&dir.join("out.docx"))], None);
    assert_eq!(code, 4, "{v:#}");
    assert_eq!(v["diagnostics"][0]["code"], "package.signed");
    let ole = dir.join("encrypted.docx");
    let mut bytes = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    bytes.extend([0u8; 512]);
    std::fs::write(&ole, bytes).unwrap();
    let (code, v) = run(&["validate", s(&ole)], None);
    assert_eq!(code, 1);
    assert_eq!(v["diagnostics"][0]["code"], "package.encrypted");
}

#[test]
fn checked_in_example_plans_parse() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/plans");
    let mut n = 0;
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "json") {
            let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
            if let Err(f) = mdpack::ooxml::plan::Plan::parse(&v) {
                panic!("{}: {f:?}", p.display());
            }
            n += 1;
        }
    }
    assert!(n >= 2);
}
