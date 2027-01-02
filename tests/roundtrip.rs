//! Fine-grained reconciliation: Word edits simulated at OOXML level must come back
//! as the smallest change to the Markdown source.
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    process::{Command, Output},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn cli(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mdpack")).current_dir(dir).args(args).output().unwrap()
}
fn ok(out: Output) -> String {
    assert!(
        out.status.success(),
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}
fn edit_part(input: &Path, output: &Path, part: &str, f: impl FnOnce(String) -> String) {
    let mut z = ZipArchive::new(fs::File::open(input).unwrap()).unwrap();
    let mut w = ZipWriter::new(fs::File::create(output).unwrap());
    let mut f = Some(f);
    for i in 0..z.len() {
        let mut e = z.by_index(i).unwrap();
        if e.name().unwrap() == part {
            let mut data = String::new();
            e.read_to_string(&mut data).unwrap();
            w.start_file(part, SimpleFileOptions::default()).unwrap();
            w.write_all(f.take().unwrap()(data).as_bytes()).unwrap();
        } else {
            w.raw_copy_file(e).unwrap();
        }
    }
    w.finish().unwrap();
}
fn edit(input: &Path, output: &Path, f: impl FnOnce(String) -> String) {
    edit_part(input, output, "word/document.xml", f)
}
/// Write `source`, make a portable DOCX, apply `change` and unpack it again.
fn round(source: &str, change: impl FnOnce(String) -> String) -> String {
    let t = tempfile::tempdir().unwrap();
    let p = t.path();
    fs::write(p.join("note.md"), source).unwrap();
    ok(cli(p, &["docx", "note.md", "--portable"]));
    edit(&p.join("note.docx"), &p.join("changed.docx"), change);
    ok(cli(p, &["unpack", "changed.docx", "-o", "out"]));
    fs::read_to_string(p.join("out/note.md")).unwrap()
}
/// The `<w:p>` element holding `text`.
fn paragraph(xml: &str, text: &str) -> std::ops::Range<usize> {
    let at = xml.find(text).unwrap_or_else(|| panic!("{text} not in document"));
    let start = xml[..at].rfind("<w:p>").into_iter().chain(xml[..at].rfind("<w:p ")).max().unwrap();
    let end = at + xml[at..].find("</w:p>").unwrap() + "</w:p>".len();
    start..end
}
fn without_bookmarks(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(at) = rest.find("<w:bookmark") {
        out.push_str(&rest[..at]);
        let end = at + rest[at..].find("/>").unwrap() + 2;
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

const RICH: &str = "# Notes\n\nSome *emphasis*, a [link][site] and `code` stay as written.\n\n\
- item one\n- item **two**\n\n<!-- a comment -->\n\nLast paragraph.\n\n[site]: https://example.com\n";

#[test]
fn text_edit_keeps_inline_syntax_and_references() {
    let got = round(RICH, |s| s.replace("stay as written.", "are kept exactly."));
    assert_eq!(got, RICH.replace("stay as written.", "are kept exactly."));
}

#[test]
fn edit_without_any_bookmarks() {
    let got = round(RICH, |s| without_bookmarks(&s).replace("Last paragraph.", "Last edited paragraph."));
    assert_eq!(got, RICH.replace("Last paragraph.", "Last edited paragraph."));
}

#[test]
fn list_item_edit_and_new_item() {
    let got = round(RICH, |s| {
        let s = s.replace("item one", "item uno");
        let r = paragraph(&s, "item uno");
        let copy = s[r.clone()].replace("item uno", "item three");
        format!("{}{}{}", &s[..r.end], copy, &s[r.end..])
    });
    assert_eq!(got, RICH.replace("- item one\n", "- item uno\n- item three\n"));
}

#[test]
fn split_and_merge_paragraphs() {
    let source = "# T\n\nFirst sentence. Second sentence.\n\nThird **block**.\n\nFourth block.\n";
    let got = round(source, |s| {
        let r = paragraph(&s, "First sentence.");
        let para = &s[r.clone()];
        let ppr_end = para.find("</w:pPr>").map_or(5, |i| i + 8);
        let split = para.replacen(
            "First sentence. Second sentence.",
            &format!("First sentence.</w:t></w:r></w:p>{}<w:r><w:t>Second sentence.", &para[..ppr_end]),
            1,
        );
        let s = format!("{}{}{}", &s[..r.start], split, &s[r.end..]);
        // Join the third and fourth paragraphs.
        let a = paragraph(&s, "Fourth block.");
        let text = s[a.clone()].find("<w:r>").map(|i| a.start + i).unwrap();
        let close = s[..a.start].rfind("</w:p>").unwrap();
        format!("{}{}", &s[..close], &s[text..])
    });
    assert_eq!(got, "# T\n\nFirst sentence.\n\nSecond sentence.\n\nThird **block**.Fourth block.\n");
}

#[test]
fn copy_and_move_blocks_keep_their_source() {
    let got = round(RICH, |s| {
        let a = paragraph(&s, "Some ");
        let last = paragraph(&s, "Last paragraph.");
        let block = s[a.clone()].to_owned();
        format!("{}{}{}{}", &s[..last.end], "", block, &s[last.end..])
    });
    assert!(got.matches("Some *emphasis*, a [link][site] and `code` stay as written.").count() == 2, "{got}");
    assert!(got.contains("[site]: https://example.com"), "{got}");
}

#[test]
fn task_box_toggle() {
    let source = "# Tasks\n\n- [ ] write the draft\n- [x] book the room\n";
    let got = round(source, |s| s.replacen("w14:val=\"0\"", "w14:val=\"1\"", 1));
    assert_eq!(got, "# Tasks\n\n- [x] write the draft\n- [x] book the room\n");
}

#[test]
fn deleted_block_keeps_reference_definitions() {
    let source = "# T\n\nSee [the site][s].\n\nGone soon.\n\n[s]: https://example.com\n\nEnd.\n";
    let got = round(source, |s| {
        let r = paragraph(&s, "Gone soon.");
        format!("{}{}", &s[..r.start], &s[r.end..])
    });
    assert!(got.contains("See [the site][s]."), "{got}");
    assert!(got.contains("[s]: https://example.com"), "{got}");
    assert!(!got.contains("Gone"), "{got}");
}

#[test]
fn footnote_text_edit() {
    let source = "# T\n\nClaim[^src] made.\n\n[^src]: Old *source* note.\n";
    let t = tempfile::tempdir().unwrap();
    let p = t.path();
    fs::write(p.join("note.md"), source).unwrap();
    ok(cli(p, &["docx", "note.md", "--portable"]));
    edit_part(&p.join("note.docx"), &p.join("changed.docx"), "word/footnotes.xml", |s| {
        s.replace("Old ", "New ")
    });
    ok(cli(p, &["unpack", "changed.docx", "-o", "out"]));
    assert_eq!(
        fs::read_to_string(p.join("out/note.md")).unwrap(),
        "# T\n\nClaim[^src] made.\n\n[^src]: New *source* note.\n"
    );
}

#[test]
fn repeated_cycles_do_not_accumulate_changes() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path();
    fs::write(p.join("note.md"), RICH).unwrap();
    let mut expected = RICH.to_owned();
    for k in 0..3 {
        ok(cli(p, &["docx", "note.md", "--portable", "-f"]));
        let word = format!("cycle{k}");
        edit(&p.join("note.docx"), &p.join("changed.docx"), |s| {
            s.replace("Last paragraph", &format!("Last paragraph {word}"))
        });
        expected = expected.replace("Last paragraph", &format!("Last paragraph {word}"));
        let out = format!("out{k}");
        ok(cli(p, &["unpack", "changed.docx", "-o", &out]));
        let got = fs::read_to_string(p.join(&out).join("note.md")).unwrap();
        assert_eq!(got, expected, "cycle {k}");
        fs::write(p.join("note.md"), got).unwrap();
    }
}

#[test]
fn new_formatted_paragraph_is_written_from_word() {
    let got = round(RICH, |s| {
        let r = paragraph(&s, "Last paragraph.");
        let new = "<w:p><w:r><w:t xml:space=\"preserve\">A </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r><w:r><w:t xml:space=\"preserve\"> addition.</w:t></w:r></w:p>";
        format!("{}{}{}", &s[..r.end], new, &s[r.end..])
    });
    assert!(got.contains("Last paragraph.\n\nA **bold** addition."), "{got}");
    assert!(got.contains("Some *emphasis*, a [link][site]"), "{got}");
}

#[cfg(feature = "diagrams")]
#[test]
fn best_effort_reports_what_was_not_carried() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path();
    fs::write(p.join("note.md"), "# T\n\n```mermaid\ngraph TD\n  A-->B\n```\n\nText.\n").unwrap();
    ok(cli(p, &["docx", "note.md", "--portable"]));
    edit(&p.join("note.docx"), &p.join("changed.docx"), |s| {
        let at = s.find("<w:drawing>").unwrap();
        format!("{}<w:t>x</w:t></w:r><w:r>{}", &s[..at], &s[at..]).replace("Text.", "Text edited.")
    });
    assert!(!cli(p, &["unpack", "changed.docx", "-o", "strict"]).status.success());
    ok(cli(p, &["unpack", "changed.docx", "--best-effort", "-o", "out"]));
    let got = fs::read_to_string(p.join("out/note.md")).unwrap();
    assert!(got.contains("```mermaid\ngraph TD\n  A-->B\n```"), "{got}");
    assert!(got.contains("Text edited."), "{got}");
    let report = fs::read_to_string(p.join("out/mdpack-recovery.txt")).unwrap();
    assert!(report.contains("diagram"), "{report}");
}

#[test]
fn rebased_link_and_footnote_survive_a_text_edit() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    fs::create_dir(p.join("out")).unwrap();
    fs::write(p.join("\u{6570} file.csv"), "a,b").unwrap();
    fs::write(p.join("note.md"), "Before[^demo].\n\n[data](<\u{6570} file.csv>)\n\n[^demo]: Example.\n")
        .unwrap();
    ok(cli(p, &["docx", "note.md", "--portable", "-o", "out/base.docx"]));
    ok(cli(p, &["unpack", "out/base.docx", "-o", "original"]));
    edit(&p.join("out/base.docx"), &p.join("out/edit.docx"), |s| s.replace("Before", "After"));
    fs::remove_file(p.join("\u{6570} file.csv")).unwrap();
    edit_part(&p.join("out/edit.docx"), &p.join("out/resaved.docx"), "word/_rels/document.xml.rels", |s| {
        assert!(s.contains("%E6%95%B0"));
        s.replace("%E6%95%B0", "\u{6570}")
    });
    ok(cli(p, &["unpack", "out/resaved.docx", "-o", "recovered"]));
    assert_eq!(
        fs::read_to_string(p.join("recovered/note.md")).unwrap(),
        fs::read_to_string(p.join("original/note.md")).unwrap().replace("Before", "After")
    );
}
