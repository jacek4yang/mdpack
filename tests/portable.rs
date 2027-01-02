//! Exercise the public CLI and simulate Word saving a native edit at OOXML level.
//! Real Word/WPS/LibreOffice round trips are a separate compatibility gate.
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
fn bytes(file: &Path, name: &str) -> Vec<u8> {
    let mut z = ZipArchive::new(fs::File::open(file).unwrap()).unwrap();
    let mut out = Vec::new();
    z.by_name(name).unwrap().read_to_end(&mut out).unwrap();
    out
}
fn edit(input: &Path, output: &Path, f: impl FnOnce(String) -> String) {
    let mut z = ZipArchive::new(fs::File::open(input).unwrap()).unwrap();
    let mut w = ZipWriter::new(fs::File::create(output).unwrap());
    let mut f = Some(f);
    for i in 0..z.len() {
        let mut e = z.by_index(i).unwrap();
        if e.name().unwrap() == "word/document.xml" {
            let mut data = String::new();
            e.read_to_string(&mut data).unwrap();
            w.start_file("word/document.xml", SimpleFileOptions::default()).unwrap();
            w.write_all(f.take().unwrap()(data).as_bytes()).unwrap();
        } else {
            w.raw_copy_file(e).unwrap();
        }
    }
    w.finish().unwrap();
}
fn snapshot(dir: &Path, source: &str) {
    fs::write(dir.join("note.md"), source).unwrap();
    ok(cli(dir, &["docx", "note.md", "--portable"]));
}

#[test]
fn exact_source_recovery_and_strip() {
    let temp = tempfile::tempdir().unwrap();
    let p = temp.path();
    image::RgbImage::from_pixel(10, 8, image::Rgb([30, 40, 50])).save(p.join("img.png")).unwrap();
    let source = "# Title\n\nFirst **bold** text.\n\n![Original](img.png)\n\n```rust\nfn main() {}\n```\n";
    snapshot(p, source);
    ok(cli(p, &["unpack", "note.docx", "-o", "project"]));
    let restored = fs::read_to_string(p.join("project/note.md")).unwrap();
    assert_eq!(restored, source.replace("(img.png)", "(assets/img.png)"));
    assert_eq!(fs::read(p.join("img.png")).unwrap(), fs::read(p.join("project/assets/img.png")).unwrap());
    assert!(p.join("project/mdpack.toml").is_file());
    assert!(!cli(p, &["unpack", "note.docx", "-o", "project"]).status.success());
    ok(cli(p, &["strip", "note.docx", "-o", "clean.docx"]));
    let clean = p.join("clean.docx");
    let mut z = ZipArchive::new(fs::File::open(&clean).unwrap()).unwrap();
    assert!(z.by_name("customXml/item1.xml").is_err());
    assert!(!String::from_utf8(bytes(&clean, "word/document.xml")).unwrap().contains("mdpack_b"));
    assert!(String::from_utf8(bytes(&clean, "word/document.xml")).unwrap().contains("First"));
    // No trace of the source is left in any part.
    for i in 0..z.len() {
        let mut e = z.by_index(i).unwrap();
        let mut data = Vec::new();
        std::io::Read::read_to_end(&mut e, &mut data).unwrap();
        let text = String::from_utf8_lossy(&data);
        assert!(!text.contains("jacek4yang/mdpack/portable"), "{}", e.name().unwrap());
        assert!(!text.contains("fn main() {}"), "{}", e.name().unwrap_or_default());
    }
    // Without its source the copy is still recovered, as a reconstruction only.
    assert!(!cli(p, &["unpack", "clean.docx", "--original", "-o", "missing"]).status.success());
    let out = ok(cli(p, &["unpack", "clean.docx", "-o", "rebuilt"]));
    assert!(out.contains("best effort"), "{out}");
    let rebuilt = fs::read_to_string(p.join("rebuilt/clean.md")).unwrap();
    assert!(rebuilt.contains("First **bold** text."), "{rebuilt}");
    assert!(rebuilt.contains("fn main() {}"), "{rebuilt}");
    let inspect = ok(cli(p, &["inspect", "clean.docx"]));
    assert!(inspect.contains("none embedded") && inspect.contains("reconstructed"), "{inspect}");
    let inspect = ok(cli(p, &["inspect", "--json", "note.docx"]));
    let v: serde_json::Value = serde_json::from_str(&inspect).unwrap();
    assert_eq!(v["recovery"]["mode"], "exact");
    assert_eq!(v["source"]["source_digest_ok"], true);
    assert_eq!(v["content"]["pictures"], 1);
}

#[test]
fn update_text_without_touching_other_source() {
    let temp = tempfile::tempdir().unwrap();
    let p = temp.path();
    let source = "# Title\n\nAlpha old.\n\nUnchanged **bold** and `source`!\n\n$$\nx^2+y=0\n$$\n";
    snapshot(p, source);
    edit(&p.join("note.docx"), &p.join("changed.docx"), |s| s.replace("Alpha old.", "Alpha new."));
    ok(cli(p, &["unpack", "changed.docx", "-o", "edited"]));
    let got = fs::read_to_string(p.join("edited/note.md")).unwrap();
    assert!(got.contains("Alpha new"), "{got}");
    assert!(!got.contains("Alpha old"));
    assert!(got.contains("Unchanged **bold** and `source`!\n\n$$\nx^2+y=0\n$$"), "{got}");
    ok(cli(p, &["unpack", "changed.docx", "--original", "-o", "original"]));
    assert_eq!(fs::read_to_string(p.join("original/note.md")).unwrap(), source);
}

#[test]
fn insert_delete_and_reorder() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    snapshot(p, "# Title\n\nOne.\n\nTwo.\n\nThree.\n");
    edit(&p.join("note.docx"), &p.join("changed.docx"), |s| {
        let range = |i: usize| {
            let id = 1_000_000_000 + i;
            let start = s.find(&format!("<w:bookmarkStart w:id=\"{id}\" w:name=\"mdpack_b{i}\"/>")).unwrap();
            let endstr = format!("<w:bookmarkEnd w:id=\"{id}\"/>");
            let end = s.find(&endstr).unwrap() + endstr.len();
            start..end
        };
        let a = range(1);
        let _b = range(2);
        let c = range(3);
        format!(
            "{}{}<w:p><w:r><w:t>Inserted</w:t></w:r></w:p>{}{}",
            &s[..a.start],
            &s[c.clone()],
            &s[a.clone()],
            &s[c.end..]
        )
    });
    ok(cli(p, &["unpack", "changed.docx", "-o", "edited"]));
    let got = fs::read_to_string(p.join("edited/note.md")).unwrap();
    assert!(
        got.find("Three").unwrap() < got.find("Inserted").unwrap()
            && got.find("Inserted").unwrap() < got.find("One").unwrap(),
        "{got}"
    );
    assert!(!got.contains("Two"), "{got}");
}

#[test]
fn footnoted_edit() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path();
    snapshot(p, "# Title\n\nNote[^a].\n\n[^a]: Old.\n");
    edit(&p.join("note.docx"), &p.join("changed.docx"), |s| s.replace("Note", "Changed"));
    ok(cli(p, &["unpack", "changed.docx", "-o", "edited"]));
    assert_eq!(
        fs::read_to_string(p.join("edited/note.md")).unwrap(),
        "# Title\n\nChanged[^a].\n\n[^a]: Old.\n"
    );
    ok(cli(p, &["unpack", "changed.docx", "--original", "-o", "original"]));
}

#[cfg(feature = "diagrams")]
#[test]
fn refused_diagram_edit() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path();
    // A rendered diagram cannot be turned back into its source: refused, nothing written.
    let p = &p.join("diagram");
    fs::create_dir(p).unwrap();
    snapshot(p, "# Title\n\n```mermaid\ngraph TD\n  A-->B\n```\n\nText.\n");
    edit(&p.join("note.docx"), &p.join("diagram.docx"), |s| {
        let at = s.find("<w:drawing>").unwrap();
        format!("{}<w:t>x</w:t></w:r><w:r>{}", &s[..at], &s[at..])
    });
    let out = cli(p, &["unpack", "diagram.docx", "-o", "refused"]);
    assert!(!out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(!p.join("refused").exists());
}

#[test]
fn missing_local_asset_is_an_error() {
    let t = tempfile::tempdir().unwrap();
    let p = t.path();
    fs::write(p.join("note.md"), "![](missing.png)\n").unwrap();
    assert!(!cli(p, &["docx", "note.md", "--portable"]).status.success());
    assert!(!p.join("note.docx").exists());
}

#[test]
fn changed_table_and_native_formula() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    snapshot(p, "# Title\n\n| A | B |\n| --- | --- |\n| oldcell | second |\n\n$$\nx^2+y=0\n$$\n");
    edit(&p.join("note.docx"), &p.join("changed.docx"), |s| {
        s.replace("oldcell", "newcell").replace("+y=0</m:t>", "+z=0</m:t>")
    });
    ok(cli(p, &["unpack", "changed.docx", "-o", "edited"]));
    let got = fs::read_to_string(p.join("edited/note.md")).unwrap();
    assert!(got.contains("newcell") && !got.contains("oldcell"), "{got}");
    assert!(got.contains("z=0"), "{got}");
}

#[test]
fn cosmetic_run_split_and_bookmark_renumber() {
    let tmp = tempfile::tempdir().unwrap();
    let p = tmp.path();
    let source = "# Title\n\nA distinctive sentence.\n\n```rust\nlet a = 1;\n```\n";
    snapshot(p, source);
    edit(&p.join("note.docx"), &p.join("saved.docx"), |s| {
        s.replace("A distinctive sentence.", "A distinctive </w:t></w:r><w:r><w:t>sentence.")
            .replace("1000000001", "433")
    });
    ok(cli(p, &["unpack", "saved.docx", "-o", "restored"]));
    assert_eq!(fs::read_to_string(p.join("restored/note.md")).unwrap(), source);
}

#[test]
fn real_libreoffice_saved_fixture_reconciles_and_strips() {
    // Actual LibreOffice Writer edit-and-save from GitHub Actions
    // (run 51831807539); the editor moved bookmarks into paragraphs,
    // renumbered IDs and cloned an identical page-number footer.
    let t = tempfile::tempdir().unwrap();
    let p = t.path();
    fs::write(p.join("saved.docx"), include_bytes!("fixtures/portable-libreoffice-edit.docx")).unwrap();
    ok(cli(p, &["unpack", "saved.docx", "-o", "restored"]));
    let got = fs::read_to_string(p.join("restored/fixture.md")).unwrap();
    assert_eq!(got, "# Research\n\nEdited inside LibreOffice.\n\nKeep **this** original block.\n");
    ok(cli(p, &["strip", "saved.docx", "-o", "clean.docx"]));
    let mut clean = ZipArchive::new(fs::File::open(p.join("clean.docx")).unwrap()).unwrap();
    assert!(clean.by_name("customXml/item1.xml").is_err());
    assert!(
        String::from_utf8(bytes(&p.join("clean.docx"), "word/document.xml"))
            .unwrap()
            .contains("Edited inside LibreOffice.")
    );
}
