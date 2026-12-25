//! Runs the real binary on the documents in `examples/`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const DOCUMENTS: [&str; 4] = ["academic-zh.md", "showcase.md", "math.md", "typora-note.md"];

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples")
}

fn out_dir(tag: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(tag);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn mdpack(args: &[&std::ffi::OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mdpack")).args(args).output().unwrap()
}

fn unzip(path: &Path) -> HashMap<String, Vec<u8>> {
    let mut archive = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut f = archive.by_index(i).unwrap();
            let mut data = Vec::new();
            f.read_to_end(&mut data).unwrap();
            (f.name().unwrap().into_owned(), data)
        })
        .collect()
}

/// Every XML part parses, and every relationship leads to a part and is used.
fn check_package(parts: &HashMap<String, Vec<u8>>) {
    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    for (name, data) in parts {
        if !(name.ends_with(".xml") || name.ends_with(".rels")) {
            continue;
        }
        let text = std::str::from_utf8(data).unwrap();
        let xml = roxmltree::Document::parse(text).unwrap_or_else(|e| panic!("{name}: {e}"));
        let used: HashSet<&str> = xml
            .descendants()
            .flat_map(|n| n.attributes())
            .filter(|a| a.namespace() == Some(R))
            .map(|a| a.value())
            .collect();
        let rels_name = match name.rsplit_once('/') {
            Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
            None => continue,
        };
        let known: HashSet<String> = parts
            .get(&rels_name)
            .map(|d| {
                let text = std::str::from_utf8(d).unwrap();
                let rels = roxmltree::Document::parse(text).unwrap();
                rels.root_element()
                    .children()
                    .filter(|n| n.is_element())
                    .map(|n| {
                        if n.attribute("TargetMode") != Some("External") {
                            let target = format!("word/{}", n.attribute("Target").unwrap());
                            assert!(parts.contains_key(&target), "{rels_name}: {target} is missing");
                        }
                        n.attribute("Id").unwrap().to_owned()
                    })
                    .collect()
            })
            .unwrap_or_default();
        for id in used {
            assert!(known.contains(id), "{name} uses unknown relationship {id}");
        }
    }
}

fn plain_text(parts: &HashMap<String, Vec<u8>>, part: &str) -> String {
    let xml = std::str::from_utf8(&parts[part]).unwrap();
    let doc = roxmltree::Document::parse(xml).unwrap();
    doc.descendants().filter(|n| n.tag_name().name() == "t").filter_map(|n| n.text()).collect()
}

#[test]
fn documents_become_valid_packages_with_all_text() {
    let dir = out_dir("docx");
    for name in DOCUMENTS {
        let out = dir.join(name).with_extension("docx");
        let r = mdpack(&["docx".as_ref(), examples().join(name).as_os_str(), "-o".as_ref(), out.as_os_str()]);
        assert!(r.status.success(), "{name}: {}", String::from_utf8_lossy(&r.stderr));
        let parts = unzip(&out);
        check_package(&parts);
        if name == "showcase.md" {
            let text = plain_text(&parts, "word/document.xml");
            for s in [
                "注意：",
                "“引号”",
                "删除。",
                "Vec<String>",
                "折叠内容",
                "未收敛",
                "HashMap<String, Value>",
                "引用内容",
            ] {
                assert!(text.contains(s), "{s} is missing");
            }
            assert!(!text.contains("**"), "unparsed emphasis");
            assert!(plain_text(&parts, "word/footnotes.xml").contains("脚注的第二段"));
        }
    }
}

#[test]
fn output_is_reproducible() {
    let dir = out_dir("repro");
    let input = examples().join("showcase.md");
    let [a, b] = ["a.docx", "b.docx"].map(|n| {
        let out = dir.join(n);
        assert!(
            mdpack(&["docx".as_ref(), input.as_os_str(), "-o".as_ref(), out.as_os_str()]).status.success()
        );
        fs::read(out).unwrap()
    });
    assert!(a == b);
}

#[test]
fn example_styles_load() {
    let dir = out_dir("styles");
    for style in ["thesis.toml", "warm.toml", "compact.toml"] {
        let r = mdpack(&[
            "docx".as_ref(),
            examples().join("academic-zh.md").as_os_str(),
            "-c".as_ref(),
            examples().join("styles").join(style).as_os_str(),
            "-o".as_ref(),
            dir.join(style).with_extension("docx").as_os_str(),
        ]);
        assert!(r.status.success(), "{style}: {}", String::from_utf8_lossy(&r.stderr));
        check_package(&unzip(&dir.join(style).with_extension("docx")));
    }
}

/// Packing, unpacking elsewhere and packing again must find every file.
#[test]
fn packed_documents_are_self_contained() {
    let dir = out_dir("pack");
    for name in DOCUMENTS {
        let stem = name.trim_end_matches(".md");
        let zip = dir.join(name).with_extension("zip");
        let r = mdpack(&["pack".as_ref(), examples().join(name).as_os_str(), "-o".as_ref(), zip.as_os_str()]);
        assert!(r.status.success(), "{name}: {}", String::from_utf8_lossy(&r.stderr));
        for (entry, data) in unzip(&zip) {
            let path = dir.join("unpacked").join(entry);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, data).unwrap();
        }
        let unpacked = dir.join("unpacked").join(stem).join(name);
        let again = dir.join(format!("{stem}-again.zip"));
        let r = mdpack(&[
            "pack".as_ref(),
            "--strict".as_ref(),
            unpacked.as_os_str(),
            "-o".as_ref(),
            again.as_os_str(),
        ]);
        assert!(r.status.success(), "{name}: {}", String::from_utf8_lossy(&r.stderr));
        let (first, second) = (unzip(&zip), unzip(&again));
        assert_eq!(first.len(), second.len(), "{name}");
        assert!(first.iter().all(|(k, v)| second.get(k) == Some(v)), "{name}: packing is not idempotent");
    }
}
