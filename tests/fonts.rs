//! No installed fonts are needed. Use Typst's redistributable test inputs.
use std::{
    fs,
    io::Read,
    path::Path,
    process::{Command, Output},
};
use zip::ZipArchive;

fn run(root: &Path, args: &[&str], success: bool) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_mdpack"))
        .current_dir(root)
        .env("XDG_CONFIG_HOME", root)
        .env("APPDATA", root)
        .env_remove("MDPACK_FONT_DIR")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.success(),
        success,
        "{args:?}: {} {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn read(root: &Path, name: &str, part: &str) -> Vec<u8> {
    let mut doc = ZipArchive::new(fs::File::open(root.join(name)).unwrap()).unwrap();
    let mut data = Vec::new();
    doc.by_name(part).unwrap().read_to_end(&mut data).unwrap();
    data
}

#[test]
fn missing_fonts_are_atomic_and_embedding_is_optional() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("n.md"), "# A\n\nSome text").unwrap();
    fs::write(root.join("mdpack.toml"), "[font]\nmono='An Uninstalled Face For Testing'").unwrap();
    run(root, &["docx", "n.md"], true);
    let before = fs::read(root.join("n.docx")).unwrap();
    assert!(!String::from_utf8(read(root, "n.docx", "word/fontTable.xml")).unwrap().contains("w:embed"));
    let out = run(root, &["docx", "n.md", "--embed-fonts", "--force"], false);
    assert!(String::from_utf8_lossy(&out.stderr).contains("An Uninstalled Face For Testing"));
    assert_eq!(before, fs::read(root.join("n.docx")).unwrap());
}

#[test]
fn bad_zip_does_not_write_or_extract() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("n.md"), "Text").unwrap();
    let mut z = zip::ZipWriter::new(fs::File::create(root.join("input.zip")).unwrap());
    z.start_file("../escape.ttf", zip::write::SimpleFileOptions::default()).unwrap();
    z.finish().unwrap();
    let out = run(root, &["docx", "n.md", "--embed-fonts", "--font-dir", "input.zip"], false);
    assert!(String::from_utf8_lossy(&out.stderr).contains("unsafe"));
    assert!(!root.join("n.docx").exists());
}

#[cfg(feature = "pdf")]
#[test]
fn per_user_zip_and_portable_project() {
    use std::io::Write;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("mdpack/fonts")).unwrap();
    let bundle = root.join("mdpack/fonts/test.zip");
    let mut z = zip::ZipWriter::new(fs::File::create(&bundle).unwrap());
    let mut count = 0;
    for (font, info) in typst_kit::fonts::embedded() {
        if info.family.as_str() == "DejaVu Sans Mono" {
            z.start_file(format!("kit/{count}.ttf"), zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(font.data()).unwrap();
            count += 1;
        }
    }
    z.finish().unwrap();
    assert_eq!(count, 4);
    let mut config = String::from("[font]\nembed=true\n");
    for k in ["body", "heading", "emphasis", "latin", "mono", "math"] {
        config.push_str(&format!("{k}='DejaVu Sans Mono'\n"));
    }
    fs::write(root.join("mdpack/config.toml"), &config).unwrap();
    fs::write(root.join("n.md"), "# Demo\n\nText and **bold**.").unwrap();
    run(root, &["docx", "n.md", "--portable"], true);
    let xml = |p| String::from_utf8(read(root, "n.docx", p)).unwrap();
    let table = xml("word/fontTable.xml");
    let rels = xml("word/_rels/fontTable.xml.rels");
    assert!(xml("[Content_Types].xml").contains("obfuscatedFont"));
    assert!(xml("word/settings.xml").contains("<w:embedTrueTypeFonts/>"));
    for (i, style) in ["Regular", "Bold", "Italic", "BoldItalic"].iter().enumerate() {
        let n = i + 1;
        assert!(table.contains(&format!(r#"<w:embed{style} r:id="rId{n}" w:fontKey="{{"#)));
        assert!(rels.contains(&format!("fonts/font{n}.odttf")));
        let data = read(root, "n.docx", &format!("word/fonts/font{n}.odttf"));
        assert_ne!(&data[..4], &[0, 1, 0, 0]);
    }
    run(root, &["validate", "n.docx", "--json"], true);
    let inspection = run(root, &["inspect", "n.docx", "--json"], true);
    let info: serde_json::Value = serde_json::from_slice(&inspection.stdout).unwrap();
    assert_eq!(info["content"]["embedded_font_parts"], 4);
    fs::rename(bundle, root.join("kit.zip")).unwrap();
    run(root, &["unpack", "n.docx", "-o", "restore"], true);
    assert_eq!(fs::read(root.join("restore/n.md")).unwrap(), fs::read(root.join("n.md")).unwrap());
    fs::write(
        root.join("mdpack.toml"),
        format!(
            "[project]\nfiles=['n.md']\noutput='paper'\nfont_profile='portable'\nfonts=['kit.zip']\n{config}"
        ),
    )
    .unwrap();
    run(root, &["check", ".", "--no-layout", "--embed-fonts", "--json"], true);
    run(root, &["build", ".", "--emit", "docx", "--json"], true);
    assert_eq!(
        read(root, "out/paper.docx", "word/fonts/font1.odttf"),
        read(root, "n.docx", "word/fonts/font1.odttf")
    );
    fs::remove_file(root.join("kit.zip")).unwrap();
    run(root, &["build", ".", "--emit", "docx", "--json"], false);
}
