use std::{fs, io::Read, path::Path, process::Command};

fn links(doc: &Path) -> String {
    let mut zip = zip::ZipArchive::new(fs::File::open(doc).unwrap()).unwrap();
    let mut xml = String::new();
    zip.by_name("word/_rels/document.xml.rels").unwrap().read_to_string(&mut xml).unwrap();
    xml
}

#[test]
fn external_files_follow_the_docx_location() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("out")).unwrap();
    fs::write(root.join("data file.csv"), "a,b").unwrap();
    fs::write(
        root.join("note.md"),
        "[data](<data file.csv#test>) and [link](https://example.com/file?a=1)\n",
    )
    .unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_mdpack")).current_dir(root).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    run(&["docx", "note.md", "--strict", "-o", "out/regular.docx"]);
    run(&["docx", "note.md", "--strict", "--portable", "-o", "out/portable.docx"]);
    run(&["unpack", "out/portable.docx", "-o", "recovered"]);
    fs::write(root.join("mdpack.toml"), "[project]\nfiles=['note.md']\noutput='project'\n").unwrap();
    run(&["build", ".", "--emit", "docx"]);
    for name in ["regular", "portable", "project"] {
        let xml = links(&root.join(format!("out/{name}.docx")));
        assert!(xml.contains(r#"Target="../data%20file.csv#test""#), "{name} {xml}");
        assert!(xml.contains("https://example.com/file?a=1"));
    }
}
