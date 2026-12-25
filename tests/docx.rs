//! Structural tests of generated packages: well-formed parts, resolvable
//! relationships, unique ids, and the right native constructs for each feature.

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::path::PathBuf;

use mdpack::config::Config;
use mdpack::diag::Diagnostics;
use mdpack::docx::convert_to_vec;
use roxmltree::{Document, Node};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

struct Docx {
    parts: HashMap<String, Vec<u8>>,
    order: Vec<String>,
    warnings: Vec<String>,
}

impl Docx {
    fn text(&self, name: &str) -> &str {
        std::str::from_utf8(&self.parts[name]).unwrap()
    }

    fn body(&self) -> &str {
        self.text("word/document.xml")
    }

    /// `(style, text)` of every paragraph in the body.
    fn paragraphs(&self) -> Vec<(String, String)> {
        let doc = Document::parse(self.body()).unwrap();
        doc.descendants()
            .filter(|n| n.has_tag_name((W, "p")))
            .map(|p| {
                let style = p
                    .descendants()
                    .find(|n| n.has_tag_name((W, "pStyle")))
                    .and_then(|n| n.attribute((W, "val")))
                    .unwrap_or_default();
                let text: String =
                    p.descendants().filter(|n| n.has_tag_name((W, "t"))).filter_map(|n| n.text()).collect();
                (style.to_owned(), text)
            })
            .collect()
    }

    fn style_of(&self, text: &str) -> String {
        let all = self.paragraphs();
        all.iter()
            .find(|(_, t)| t.contains(text))
            .unwrap_or_else(|| panic!("{text:?} not in {all:#?}"))
            .0
            .clone()
    }
}

fn convert_with(md: &str, cfg: Config) -> Docx {
    let mut diag = Diagnostics::default();
    let bytes = convert_to_vec(md, &assets(), cfg, &mut diag).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut parts = HashMap::new();
    let mut order = Vec::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut data = Vec::new();
        f.read_to_end(&mut data).unwrap();
        let name = f.name().unwrap().into_owned();
        order.push(name.clone());
        parts.insert(name, data);
    }
    let docx = Docx { parts, order, warnings: diag.warnings().iter().map(|w| w.message.clone()).collect() };
    check_package(&docx);
    docx
}

fn convert(md: &str) -> Docx {
    convert_with(md, Config::default())
}

/// A folder with one small PNG in it.
fn assets() -> PathBuf {
    static ONCE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("mdpack-docx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_pixel(200, 100, image::Rgb([90, 90, 90])).save(dir.join("架构.png")).unwrap();
        mdpack::fsutil::canonical(&dir).unwrap()
    })
    .clone()
}

/// Invariants of every package, whatever the input.
fn check_package(docx: &Docx) {
    assert_eq!(docx.order[0], "[Content_Types].xml");
    assert!(docx.order.iter().all(|n| !n.ends_with('/')), "no folder entries");
    for (name, data) in &docx.parts {
        if name.ends_with(".xml") || name.ends_with(".rels") {
            let text = std::str::from_utf8(data).unwrap();
            if let Err(e) = Document::parse(text) {
                panic!("{name} is not well-formed: {e}\n{text}");
            }
        }
    }
    for part in ["document", "footnotes"] {
        let doc = Document::parse(docx.text(&format!("word/{part}.xml"))).unwrap();
        let mut known = HashSet::new();
        if let Some(rels) = docx.parts.get(&format!("word/_rels/{part}.xml.rels")) {
            let rels = Document::parse(std::str::from_utf8(rels).unwrap()).unwrap();
            for r in rels.root_element().children().filter(Node::is_element) {
                assert!(known.insert(r.attribute("Id").unwrap().to_owned()), "duplicate relationship id");
                if r.attribute("TargetMode").is_none() {
                    let target = format!("word/{}", r.attribute("Target").unwrap());
                    assert!(docx.parts.contains_key(&target), "{target} is missing");
                }
            }
        }
        for n in doc.descendants() {
            for a in n.attributes().filter(|a| a.namespace() == Some(R)) {
                assert!(known.contains(a.value()), "{part}: {} does not resolve", a.value());
            }
            if n.has_tag_name((W, "tc")) {
                let last = n.children().rfind(Node::is_element).unwrap();
                assert!(last.has_tag_name((W, "p")), "a cell must end in a paragraph");
            }
        }
        let mut ids = HashSet::new();
        for n in doc
            .descendants()
            .filter(|n| n.has_tag_name((W, "bookmarkStart")) || n.tag_name().name() == "docPr")
        {
            let id = n.attribute((W, "id")).or(n.attribute("id")).unwrap();
            assert!(ids.insert(id.to_owned()), "id {id} is used twice");
        }
        let anchors = doc.descendants().filter_map(|n| n.attribute((W, "anchor")));
        let names: HashSet<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name((W, "bookmarkStart")))
            .filter_map(|n| n.attribute((W, "name")))
            .collect();
        for a in anchors {
            assert!(names.contains(a), "bookmark {a} is missing");
        }
    }
    // Footnote references and footnotes correspond one to one.
    let ids = |part: &str, element: &str| -> Vec<i32> {
        let doc = Document::parse(docx.text(part)).unwrap();
        doc.descendants()
            .filter(|n| n.has_tag_name((W, element)))
            .map(|n| n.attribute((W, "id")).unwrap().parse().unwrap())
            .filter(|id| *id > 0)
            .collect()
    };
    let (mut refs, mut notes) =
        (ids("word/document.xml", "footnoteReference"), ids("word/footnotes.xml", "footnote"));
    refs.sort_unstable();
    notes.sort_unstable();
    assert_eq!(refs, notes);
    // Adjacent tables would be merged by Word.
    let doc = Document::parse(docx.body()).unwrap();
    for t in doc.descendants().filter(|n| n.has_tag_name((W, "tbl"))) {
        let next = t.next_sibling_element();
        assert!(!next.is_none_or(|n| n.has_tag_name((W, "tbl")) || n.has_tag_name((W, "sectPr"))));
    }
}

#[test]
fn empty_document() {
    convert("");
}

#[test]
fn leading_heading_becomes_title() {
    let d = convert("# 论文\n\n## 引言\n\n正文\n\n### 背景\n");
    assert_eq!(d.style_of("论文"), "Title");
    assert_eq!(d.style_of("引言"), "Heading1");
    assert_eq!(d.style_of("背景"), "Heading2");
    assert_eq!(d.style_of("正文"), "BodyText");
    let d = convert("# A\n\n# B\n");
    assert_eq!((d.style_of("A"), d.style_of("B")), ("Heading1".into(), "Heading1".into()));
}

#[test]
fn front_matter_fills_title_block_and_properties() {
    let d = convert(
        "---\ntitle: 标题 & 其他\nauthor: [张三, Li Si]\nkeywords: [一, 二]\nabstract: 概述。\n---\n\n# 章\n\n文\n",
    );
    assert_eq!(d.style_of("标题"), "Title");
    assert_eq!(d.style_of("张三"), "Author");
    assert_eq!(d.style_of("概述"), "Abstract");
    assert_eq!(d.style_of("章"), "Heading1");
    assert!(d.text("docProps/core.xml").contains("标题 &amp; 其他"));
}

#[test]
fn links_and_bookmarks() {
    let d =
        convert("## 引言\n\n见[引言](#引言)与[站点](https://a.b/中?x=1&y=2 \"提示\")，[坏](#nowhere)。\n");
    let body = d.body();
    assert!(body.contains("w:anchor=\"_Toc000001\"") && body.contains("w:name=\"_Toc000001\""));
    assert!(body.contains("w:tooltip=\"提示\""));
    assert!(d.text("word/_rels/document.xml.rels").contains("https://a.b/%E4%B8%AD?x=1&amp;y=2"));
    assert!(d.warnings.iter().any(|w| w.contains("nowhere")));
    assert!(d.paragraphs().iter().any(|(_, t)| t.contains("坏")));
}

#[test]
fn footnotes_in_any_order() {
    let d = convert(
        "[^b]: 先定义\n\n甲[^a]乙[^b]丙[^a]\n\n[^a]: 见 <https://x.y>\n\n    第二段\n\n[^c]: 无人引用\n",
    );
    assert_eq!(d.body().matches("<w:footnoteReference ").count(), 2);
    assert_eq!(d.body().matches("NOTEREF _RefNote1 ").count(), 1);
    let notes = d.text("word/footnotes.xml");
    assert!(notes.contains("先定义") && notes.contains("第二段"));
    assert!(d.text("word/_rels/footnotes.xml.rels").contains("https://x.y"));
    assert!(d.paragraphs().iter().any(|(_, t)| t.contains("无人引用")), "text is never lost");
    assert!(d.warnings.iter().any(|w| w.contains("never used")));
}

#[test]
fn nested_lists_and_tasks() {
    let d = convert(
        "1. 一\n   - 甲\n\n     续\n   - 乙\n2. 二\n\n- [x] 完成\n- [ ] 待办\n\n-\n- ```\n  code\n  ```\n",
    );
    let body = d.body();
    assert_eq!(body.matches("<w14:checkbox>").count(), 2);
    assert!(body.contains("w14:val=\"2611\"") && body.contains("☑") && body.contains("☐"));
    assert_eq!(d.style_of("续"), "ListParagraph");
    assert_eq!(d.style_of("code"), "SourceCode");
}

#[test]
fn figures_and_captions() {
    let d = convert("![系统架构](架构.png)\n\n![](架构.png)\n\n图 2 自带编号\n\n行内 ![x](架构.png) 图\n");
    let p = d.paragraphs();
    assert!(
        p.iter().any(|(s, t)| s == "Caption" && t.contains("系统架构") && t.starts_with("图 1")),
        "{p:?}"
    );
    assert!(d.body().contains("SEQ 图"));
    assert_eq!(d.style_of("自带编号"), "Caption");
    assert_eq!(p.iter().filter(|(s, _)| s == "Figure").count(), 2);
    assert_eq!(
        d.parts.keys().filter(|k| k.starts_with("word/media/")).count(),
        1,
        "one file, used three times"
    );
}

#[test]
fn a_picture_on_its_own_line_is_a_figure() {
    let d = convert("1. 步骤\n   ![](架构.png)\n   图 3 界面\n\n   续\n2. ![](架构.png)\n");
    let styles: Vec<_> = d.paragraphs().into_iter().map(|p| p.0).collect();
    assert_eq!(&styles[..5], ["ListParagraph", "Figure", "Caption", "ListParagraph", "ListParagraph"]);
}

#[test]
fn missing_and_remote_images_stay_visible() {
    let d = convert("中文 ![图示](gone.png) 与 ![徽章](https://img/x.svg)\n");
    let text: String = d.paragraphs().into_iter().map(|p| p.1).collect();
    assert!(text.contains("gone.png") && text.contains("徽章"), "{text}");
    assert_eq!(d.warnings.len(), 2, "{:?}", d.warnings);
}

#[test]
fn tables_captions_and_neighbours() {
    let d = convert("表 1 参数\n\n| a | b |\n|:-:|--:|\n| 1 | **x** |\n\n| c |\n|---|\n| 2 |\n");
    assert_eq!(d.style_of("参数"), "Caption");
    assert_eq!(d.body().matches("<w:tbl>").count(), 2);
    assert!(d.body().contains("<w:tblHeader/>"));
}

#[test]
fn equations() {
    let d = convert("设 $x^2$ 有\n\n$$\nE = mc^2 \\tag{1}\n$$\n\n其中 $m$ 为质量。\n\n前 $$a+b$$ 后\n");
    let doc = Document::parse(d.body()).unwrap();
    assert!(doc.descendants().filter(|n| n.tag_name().name() == "oMath").count() >= 4);
    assert_eq!(d.style_of("为质量"), "BodyTextFlush");
    assert_eq!(d.style_of("后"), "BodyTextFlush");
}

#[test]
fn table_of_contents() {
    let d = convert("# 题\n\n[TOC]\n\n## 一\n\n### 二\n");
    let body = d.body();
    assert!(body.contains("TOC \\o") && body.contains("PAGEREF _Toc000002"));
    assert!(d.paragraphs().iter().any(|(s, t)| s == "TOC2" && t.contains("二")));
    assert!(d.text("word/settings.xml").contains("updateFields"));
}

#[test]
fn quotes_alerts_rules_and_breaks() {
    let d = convert(
        "> 引\n>\n> > 内\n\n> [!WARNING]\n> 小心\n\n---\n\n<div style=\"page-break-after: always\"></div>\n\n新页：\n\n中\n文 and\nmore\n",
    );
    assert_eq!(
        (d.style_of("引"), d.style_of("内"), d.style_of("警告")),
        ("Quote".into(), "Quote".into(), "Quote".into())
    );
    assert_eq!(d.style_of("新页"), "BodyText");
    assert!(d.body().contains("<w:pageBreakBefore/>") && d.body().contains("HorizontalRule"));
    assert!(d.paragraphs().iter().any(|(_, t)| t == "中文 and more"), "{:?}", d.paragraphs());
}

#[test]
fn control_characters_do_not_break_the_xml() {
    convert("a\u{1}b `\u{1b}[0m` ]]> &amp; <b>x</b>\n\n```\n\u{8}<&>\n```\n");
}

#[test]
fn typora_extensions_and_forward_equation_reference() {
    let mut cfg = Config::default();
    cfg.math.numbering = mdpack::config::EquationNumbering::All;
    let got = convert_with(
        "#标题\n\n==Marked== x^2^ H~2~O :smile: $ x $ and $\\eqref{eq:next}$.\n\n$$\ny=x^2 \\label{eq:next}\n$$\n\n`==literal== :smile: $ x $`\n",
        cfg,
    );
    assert!(got.body().contains("Marked"));
    assert!(got.body().contains("w:fill=\"DEDEDE\""));
    assert!(got.body().contains("superscript"));
    assert!(got.body().contains("subscript"));
    assert!(got.body().contains('😄'));
    assert!(got.body().contains("(1)"));
    assert!(got.body().contains("==literal== :smile: $ x $"));
}

#[test]
fn syntax_options_are_switchable() {
    let mut cfg = Config::default();
    cfg.syntax.highlight = false;
    cfg.syntax.emoji = false;
    cfg.syntax.superscript = false;
    cfg.syntax.subscript = false;
    cfg.syntax.loose_math = false;
    let got = convert_with("==mark== :smile: x^2^ H~2~O $ x $", cfg);
    assert!(got.body().contains("==mark=="));
    assert!(got.body().contains(":smile:"));
    assert!(got.body().contains("x^2^"));
}

#[test]
fn inline_footnote_is_not_lost() {
    let got = convert("Before ^[Inline note with **bold**] after.");
    assert!(got.body().contains("footnoteReference"));
    assert!(got.text("word/footnotes.xml").contains("Inline note with"));
    assert!(got.text("word/footnotes.xml").contains("bold"));
}
