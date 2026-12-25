//! `mdpack pack` from file to archive and back.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use mdpack::diag::Diagnostics;
use mdpack::pack::{Options, Summary, run};

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("mdpack-it-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Self(mdpack::fsutil::canonical(&p).unwrap())
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let p = self.0.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, content).unwrap();
        p
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn options(input: &Path) -> Options {
    Options { input: input.to_owned(), ..Options::default() }
}

/// Runs and returns the summary with all warnings as `line: message`.
fn pack(options: &Options) -> (Summary, Vec<String>) {
    let mut diag = Diagnostics::default();
    let summary = run(options, &mut diag).unwrap();
    let warnings =
        diag.warnings().iter().map(|w| format!("{}: {}", w.line.unwrap_or(0), w.message)).collect();
    (summary, warnings)
}

fn error(options: &Options) -> String {
    run(options, &mut Diagnostics::default()).unwrap_err().to_string()
}

fn entries(zip: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut ar = zip::ZipArchive::new(File::open(zip).unwrap()).unwrap();
    let names: Vec<_> = ar.file_names().map(|n| n.unwrap().into_owned()).collect();
    names
        .into_iter()
        .map(|n| {
            let mut v = Vec::new();
            ar.by_name(&n).unwrap().read_to_end(&mut v).unwrap();
            (n, v)
        })
        .collect()
}

fn text(zip: &Path, entry: &str) -> String {
    String::from_utf8(entries(zip).remove(entry).unwrap()).unwrap()
}

#[test]
fn rewrites_every_kind_of_reference_and_nothing_else() {
    let d = Dir::new("rewrite");
    d.write("store/one image.png", "1");
    d.write("rel.png", "2");
    d.write("图 片.png", "3");
    d.write("data (v1).csv", "4");
    let store = d.0.join("store").display().to_string();
    let md = format!(
        "\u{FEFF}# T\r\n![a]({store}/one%20image.png)\r\n<img src=\"rel.png\" style=\"zoom:50%;\" />\r\n\
         ![again](<{store}/one image.png>)\r\n![spaces]({store}/one image.png \"t\")\r\n![web](https://x/y.png)\r\n\
         ```\r\n![code](rel.png)\r\n```\r\n`![c](rel.png)`   \r\n\
         ![r][pic] ![[rel.png|300]] ![zh](图%20片.png) [d](<data (v1).csv>) [here](#t)\r\n\r\n\
         [pic]:   rel.png   'Title'\r\n"
    );
    let input = d.write("note.md", &md);
    let (s, warnings) = pack(&options(&input));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!((s.media, s.linked), (3, 1));
    assert_eq!(s.output, d.0.join("note.zip"));

    let want = md
        .replace(&format!("{store}/one%20image.png"), "assets/one_image.png")
        .replace(&format!("{store}/one image.png"), "assets/one_image.png")
        .replace("src=\"rel.png\"", "src=\"assets/rel.png\"")
        .replace("[[rel.png", "[[assets/rel.png")
        .replace(":   rel.png", ":   assets/rel.png")
        .replace("图%20片.png", "assets/图_片.png")
        .replace("data (v1).csv", "assets/data__v1_.csv");
    assert_eq!(text(&s.output, "note/note.md"), want);
    let names: Vec<_> = entries(&s.output).into_keys().collect();
    assert_eq!(
        names,
        [
            "note/assets/data__v1_.csv",
            "note/assets/one_image.png",
            "note/assets/rel.png",
            "note/assets/图_片.png",
            "note/note.md"
        ]
    );
}

#[test]
fn collisions_and_duplicates() {
    let d = Dir::new("names");
    for (n, c) in [("a/x.png", "1"), ("b/X.png", "2"), ("c/x.png", "1"), ("c/x-2.png", "3")] {
        d.write(n, c);
    }
    let input = d.write("n.md", "![](a/x.png)![](b/X.png)![](c/x.png)![](c/x-2.png)![](a/x.png)");
    let (s, _) = pack(&options(&input));
    assert_eq!(
        text(&s.output, "n/n.md"),
        "![](assets/x.png)![](assets/X-2.png)![](assets/x.png)![](assets/x-2-2.png)![](assets/x.png)"
    );
    assert_eq!((s.media, s.duplicates, s.files.len()), (3, 2, 4));
}

#[test]
fn unresolved_references_are_reported_with_lines() {
    let d = Dir::new("missing");
    d.write("sub/x.txt", "x");
    let md = "a\n![gone](/nope/x.png)\n\n[f](nope.pdf) [dir](sub) f[1](a, b)\n";
    let input = d.write("n.md", md);
    let (s, w) = pack(&options(&input));
    assert_eq!(w.len(), 3, "{w:?}");
    assert!(w[0].starts_with("2: image not found") && w[0].contains("/nope/x.png"), "{w:?}");
    assert!(w[1].starts_with("4: linked file not found") && w[2].starts_with("4: folders are not packed"));
    assert_eq!(text(&s.output, "n/n.md"), md);

    fs::remove_file(&s.output).unwrap();
    assert!(error(&Options { strict: true, ..options(&input) }).contains("3 unresolved references"));
    assert!(!s.output.exists());
}

#[test]
fn linked_files() {
    let d = Dir::new("links");
    d.write("docs/a.pdf", "a");
    d.write("docs/other.md", "![](z.png)");
    d.write("outside.txt", "o");
    d.write("docs/i.png", "i");
    let md =
        "[a](a.pdf#page=3) [o](other.md) [x](../outside.txt) [self](./n.md#top) [m](mailto:a@b.c) ![](i.png)";
    let input = d.write("docs/n.md", md);
    let (s, w) = pack(&options(&input));
    assert_eq!(
        text(&s.output, "n/n.md"),
        "[a](assets/a.pdf#page=3) [o](assets/other.md) [x](assets/outside.txt) [self](n.md#top) \
         [m](mailto:a@b.c) ![](assets/i.png)"
    );
    assert_eq!((s.media, s.linked, w.len()), (1, 3, 2), "{w:?}");
    assert!(w[0].contains("other.md") && w[1].contains("outside"));

    let (s, w) = pack(&Options { images_only: true, force: true, ..options(&input) });
    assert!(w.is_empty() && s.linked == 0);
    assert_eq!(text(&s.output, "n/n.md"), md.replace("(i.png)", "(assets/i.png)"));
}

#[test]
fn delete_removes_document_and_images_only() {
    let d = Dir::new("delete");
    let img = d.write("store/image-1.png", vec![7u8; 4096]);
    let twin = d.write("store/twin.png", vec![7u8; 4096]);
    let pdf = d.write("a.pdf", "a");
    let input = d.write("note.md", format!("hi\n![x]({})\n![y](store/twin.png)[p](a.pdf)\n", img.display()));
    let (s, w) = pack(&Options { delete: true, ..options(&input) });
    assert!(w.is_empty() && s.kept.is_none(), "{w:?} {:?}", s.kept);
    assert!(!input.exists() && !img.exists() && !twin.exists() && pdf.exists());
    assert_eq!(s.deleted, [img, twin, input]);
    assert!(s.freed > 8192);
    let e = entries(&d.0.join("note.zip"));
    assert_eq!(e["note/assets/image-1.png"], vec![7u8; 4096]);
    assert_eq!(
        e["note/note.md"],
        b"hi\n![x](assets/image-1.png)\n![y](assets/image-1.png)[p](assets/a.pdf)\n"
    );
}

#[test]
fn delete_keeps_what_is_still_needed() {
    let d = Dir::new("keep");
    let ok = d.write("ok.png", "x");
    let input = d.write("n.md", "![a](ok.png)\n![b](gone.png)\n");
    let (s, _) = pack(&Options { delete: true, ..options(&input) });
    assert!(s.kept.is_some() && s.deleted.is_empty());
    assert!(input.exists() && ok.exists() && d.0.join("n.zip").exists());

    let shared = d.write("my pic.png", "y");
    d.write("other.md", "![](my%20pic.png)");
    let input = d.write("m.md", "![](ok.png)![](<my pic.png>)");
    d.write("n.md", "nothing");
    let (s, w) = pack(&Options { delete: true, ..options(&input) });
    assert!(shared.exists() && !ok.exists() && !input.exists(), "{:?}", s.kept);
    assert!(w[0].contains("other.md refers to it too"), "{w:?}");
}

#[test]
fn outputs_are_not_overwritten_by_accident() {
    let d = Dir::new("force");
    let input = d.write("n.md", "see [zip](n.zip)");
    let (s, _) = pack(&options(&input));
    assert!(s.bytes > 0);
    assert!(error(&options(&input)).contains("--force"));
    // The document links to the very file that would be replaced.
    assert!(error(&Options { force: true, ..options(&input) }).contains("would overwrite"));
    assert!(
        error(&Options { force: true, output: Some(input.clone()), ..options(&input) })
            .contains("would overwrite")
    );
    d.write("n.md", "no links");
    pack(&Options { force: true, ..options(&input) });
    assert_eq!(text(&s.output, "n/n.md"), "no links");
    let leftovers =
        fs::read_dir(&d.0).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "part"));
    assert_eq!(leftovers.count(), 0);
}

#[test]
fn output_folder_dry_run_and_bad_input() {
    let d = Dir::new("misc");
    d.write("i.png", "i");
    fs::create_dir(d.0.join("out")).unwrap();
    let input = d.write("n.md", "![](i.png)");
    let into = Options { output: Some(d.0.join("out")), ..options(&input) };
    let (s, _) = pack(&Options { dry_run: true, delete: true, ..into.clone() });
    assert_eq!(s.files, [(d.0.join("i.png"), "assets/i.png".to_owned())]);
    assert!(!s.output.exists() && input.exists());
    let (s, _) = pack(&into);
    assert_eq!(s.output, d.0.join("out/n.zip"));

    let gbk = d.write("gbk.md", [0xC4, 0xE3, 0xBA, 0xC3]);
    assert!(error(&options(&gbk)).contains("not UTF-8"));
    assert!(error(&options(&d.0)).contains("folder"));
    assert!(error(&options(&d.0.join("none.md"))).contains("none.md"));
}

/// `---` lines later in the document are rules, not metadata that hides content.
#[test]
fn images_between_rules_are_found_with_and_without_front_matter() {
    for front in ["", "---\ntitle: T\n---\n\n"] {
        let text = format!("{front}intro\n\n---\n![a](a.png)\n\n---\n\n![b](b.png)\n");
        let found = mdpack::markdown::scan::scan(&text);
        let dests: Vec<_> = found.iter().map(|r| &text[r.range.clone()]).collect();
        assert_eq!(dests, ["a.png", "b.png"], "{front:?}");
    }
}
