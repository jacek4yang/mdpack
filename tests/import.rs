//! DOCX → Markdown import (`mdpack::wordread`): third-party documents written
//! from raw XML, mdpack's own output, real LibreOffice files and hostile input.

#![allow(clippy::format_in_format_args)]

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use mdpack::config::Config;
use mdpack::diag::Diagnostics;
use mdpack::ooxml::{Limits, Package};
use mdpack::wordread::{self, ImportOptions, Severity};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const M: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
const WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";

// ----- building packages ----------------------------------------------------

/// A DOCX package assembled part by part.
#[derive(Default)]
struct Docx {
    body: String,
    styles: Option<String>,
    numbering: Option<String>,
    footnotes: Option<String>,
    comments: Option<String>,
    rels: Vec<(String, String, String, bool)>,
    media: Vec<(String, Vec<u8>)>,
    extra: Vec<(String, Vec<u8>)>,
    raw_document: Option<String>,
}

impl Docx {
    fn new(body: &str) -> Self {
        Docx { body: body.to_owned(), ..Docx::default() }
    }

    fn styles(mut self, inner: &str) -> Self {
        self.styles = Some(format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{W}">{inner}</w:styles>"#
        ));
        self
    }

    fn numbering(mut self, inner: &str) -> Self {
        self.numbering = Some(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><w:numbering xmlns:w="{W}">{inner}</w:numbering>"#
        ));
        self
    }

    fn footnotes(mut self, inner: &str) -> Self {
        self.footnotes = Some(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><w:footnotes xmlns:w="{W}" xmlns:r="{R}">{inner}</w:footnotes>"#
        ));
        self
    }

    fn comments(mut self, inner: &str) -> Self {
        self.comments = Some(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><w:comments xmlns:w="{W}">{inner}</w:comments>"#
        ));
        self
    }

    fn rel(mut self, id: &str, kind: &str, target: &str, external: bool) -> Self {
        self.rels.push((id.into(), kind.into(), target.into(), external));
        self
    }

    fn image(mut self, id: &str, name: &str, bytes: Vec<u8>) -> Self {
        self.rels.push((id.into(), "image".into(), format!("media/{name}"), false));
        self.media.push((format!("word/media/{name}"), bytes));
        self
    }

    fn bytes(&self) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        let mut put = |name: &str, data: &[u8]| {
            zip.start_file(name, opts).unwrap();
            zip.write_all(data).unwrap();
        };
        put(
            "[Content_Types].xml",
            br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#,
        );
        put(
            "_rels/.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#,
        );
        let doc = self.raw_document.clone().unwrap_or_else(|| {
            format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{W}" xmlns:r="{R}" xmlns:m="{M}" xmlns:wp="{WP}" xmlns:a="{A}" xmlns:pic="{PIC}" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"><w:body>{}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:left="1800" w:right="1800"/></w:sectPr></w:body></w:document>"#,
                self.body
            )
        });
        put("word/document.xml", doc.as_bytes());
        let mut rels = String::from(
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        );
        let mut add = |id: &str, kind: &str, target: &str, external: bool| {
            let mode = if external { r#" TargetMode="External""# } else { "" };
            rels.push_str(&format!(
                r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"{mode}/>"#
            ));
        };
        for (name, part, rid) in [
            ("styles", &self.styles, "rIdS"),
            ("numbering", &self.numbering, "rIdN"),
            ("footnotes", &self.footnotes, "rIdF"),
            ("comments", &self.comments, "rIdC"),
        ] {
            if part.is_some() {
                add(rid, name, &format!("{name}.xml"), false);
            }
        }
        for (id, kind, target, external) in &self.rels {
            add(id, kind, target, *external);
        }
        rels.push_str("</Relationships>");
        put("word/_rels/document.xml.rels", rels.as_bytes());
        for (name, part) in [
            ("styles", &self.styles),
            ("numbering", &self.numbering),
            ("footnotes", &self.footnotes),
            ("comments", &self.comments),
        ] {
            if let Some(xml) = part {
                put(&format!("word/{name}.xml"), xml.as_bytes());
            }
        }
        for (name, data) in self.media.iter().chain(&self.extra) {
            put(name, data);
        }
        zip.finish().unwrap().into_inner()
    }

    fn markdown(&self) -> (String, Vec<wordread::Issue>) {
        md_of_bytes(self.bytes())
    }
}

fn md_of_bytes(bytes: Vec<u8>) -> (String, Vec<wordread::Issue>) {
    let mut pkg = Package::open(Cursor::new(bytes)).unwrap();
    wordread::markdown_of(&mut pkg).unwrap()
}

fn md_of_file(path: &Path) -> (String, Vec<wordread::Issue>) {
    let mut pkg = Package::open(std::fs::File::open(path).unwrap()).unwrap();
    wordread::markdown_of(&mut pkg).unwrap()
}

fn p(style: &str, runs: &str) -> String {
    if style.is_empty() {
        format!("<w:p>{runs}</w:p>")
    } else {
        format!(r#"<w:p><w:pPr><w:pStyle w:val="{style}"/></w:pPr>{runs}</w:p>"#)
    }
}

fn r(text: &str) -> String {
    format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn rp(props: &str, text: &str) -> String {
    format!(r#"<w:r><w:rPr>{props}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::RgbImage::from_pixel(w, h, image::Rgb([40, 120, 200]))
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn inline_picture(rid: &str, descr: &str, cx_emu: u64, cy_emu: u64) -> String {
    format!(
        r#"<w:r><w:drawing><wp:inline><wp:extent cx="{cx_emu}" cy="{cy_emu}"/><wp:docPr id="1" name="Picture 1" descr="{descr}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="x"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    )
}

/// Styles as Word writes them for a Chinese user interface: numeric ids with
/// English built-in names, localized names for custom styles.
const WORD_ZH_STYLES: &str = r#"
<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri"/></w:rPr></w:rPrDefault></w:docDefaults>
<w:style w:type="paragraph" w:default="1" w:styleId="a"><w:name w:val="Normal"/></w:style>
<w:style w:type="paragraph" w:styleId="1"><w:name w:val="heading 1"/><w:basedOn w:val="a"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="2"><w:name w:val="heading 2"/><w:basedOn w:val="a"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
<w:style w:type="paragraph" w:customStyle="1" w:styleId="30"><w:name w:val="我的三级标题"/><w:basedOn w:val="2"/><w:pPr><w:outlineLvl w:val="2"/></w:pPr></w:style>
<w:style w:type="paragraph" w:styleId="a3"><w:name w:val="Title"/><w:basedOn w:val="a"/></w:style>
<w:style w:type="paragraph" w:styleId="a5"><w:name w:val="List Paragraph"/><w:basedOn w:val="a"/><w:pPr><w:ind w:left="420"/></w:pPr></w:style>
<w:style w:type="paragraph" w:customStyle="1" w:styleId="a7"><w:name w:val="代码"/><w:basedOn w:val="a"/><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="a9"><w:name w:val="Quote"/><w:basedOn w:val="a"/><w:pPr><w:ind w:left="864"/></w:pPr><w:rPr><w:i/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="ab"><w:name w:val="caption"/><w:basedOn w:val="a"/></w:style>
<w:style w:type="character" w:styleId="a4"><w:name w:val="Hyperlink"/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>
<w:style w:type="character" w:styleId="a6"><w:name w:val="Strong"/><w:rPr><w:b/></w:rPr></w:style>
<w:style w:type="character" w:styleId="a8"><w:name w:val="footnote reference"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>
<w:style w:type="table" w:styleId="ac"><w:name w:val="Table Grid"/></w:style>
"#;

const NUMBERING: &str = r#"
<w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:pPr><w:ind w:left="420" w:hanging="420"/></w:pPr></w:lvl><w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="lowerLetter"/><w:lvlText w:val="%2)"/><w:pPr><w:ind w:left="840" w:hanging="420"/></w:pPr></w:lvl></w:abstractNum>
<w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val=""/><w:pPr><w:ind w:left="420" w:hanging="420"/></w:pPr></w:lvl><w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/><w:lvlText w:val="o"/><w:pPr><w:ind w:left="840" w:hanging="420"/></w:pPr></w:lvl></w:abstractNum>
<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>
<w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>
<w:num w:numId="3"><w:abstractNumId w:val="0"/><w:lvlOverride w:ilvl="0"><w:startOverride w:val="5"/></w:lvlOverride></w:num>
"#;

fn item(num: u32, ilvl: u32, runs: &str) -> String {
    format!(
        r#"<w:p><w:pPr><w:pStyle w:val="a5"/><w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{num}"/></w:numPr></w:pPr>{runs}</w:p>"#
    )
}

// ----- third-party documents --------------------------------------------------

#[test]
fn word_with_chinese_user_interface() {
    let body = [
        p("a3", &r("项目报告")),
        p("1", &r("第一章 概述")),
        p("", &format!("{}{}{}", r("这是"), rp("<w:b/>", "加粗"), r("的中文，没有多余空格。"))),
        p("", &format!("{}{}{}", rp(r#"<w:rStyle w:val="a6"/>"#, "Strong 样式"), r(" 与 "), rp("<w:i/><w:iCs/>", "斜体 italic"))),
        p("2", &r("1.1 细节")),
        p("30", &r("自定义三级")),
        item(1, 0, &r("第一项")),
        item(1, 1, &r("子项甲")),
        item(1, 1, &r("子项乙")),
        item(1, 0, &r("第二项")),
        p("a5", &r("第二项的续段。")),
        item(2, 0, &r("圆点")),
        item(3, 0, &r("从五开始")),
        item(3, 0, &r("六")),
        p("a7", &r("fn main() {")),
        p("a7", &r(r#"    println!("hi");"#)),
        p("a7", &r("}")),
        p("a9", &r("名言警句。")),
        p("", &format!(r#"{}<w:hyperlink r:id="rIdL"><w:r><w:rPr><w:rStyle w:val="a4"/></w:rPr><w:t>官网</w:t></w:r></w:hyperlink>{}"#, r("访问"), r("。"))),
        p("", r#"<w:hyperlink w:anchor="_Toc1"><w:r><w:t>回到概述</w:t></w:r></w:hyperlink>"#),
        p("", &format!(r#"{}<w:r><w:rPr><w:rStyle w:val="a8"/></w:rPr><w:footnoteReference w:id="1"/></w:r>{}"#, r("脚注在此"), r("。"))),
        p("", &format!(r#"{}<m:oMath><m:sSup><m:e><m:r><m:t>x</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup></m:oMath>"#, r("公式 "))),
        p("", &inline_picture("rIdI", "示意图", 1905000, 952500)),
        p("ab", &r("图 1 系统示意图")),
    ]
    .concat();
    // The heading carries a bookmark that the internal link targets.
    let body = body.replace(
        r#"<w:pStyle w:val="1"/></w:pPr>"#,
        r#"<w:pStyle w:val="1"/></w:pPr><w:bookmarkStart w:id="0" w:name="_Toc1"/><w:bookmarkEnd w:id="0"/>"#,
    );
    let doc = Docx::new(&body)
        .styles(WORD_ZH_STYLES)
        .numbering(NUMBERING)
        .footnotes(r#"<w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:rPr><w:rStyle w:val="a8"/></w:rPr><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> 第一段。</w:t></w:r></w:p><w:p><w:r><w:t>第二段。</w:t></w:r></w:p></w:footnote>"#)
        .rel("rIdL", "hyperlink", "https://example.com/a_b", true)
        .image("rIdI", "image1.png", png(200, 100));
    let (md, issues) = doc.markdown();
    let expect = [
        "# 项目报告\n\n## 第一章 概述\n\n",
        "这是**加粗**的中文，没有多余空格。",
        "**Strong 样式** 与 *斜体 italic*",
        "### 1.1 细节\n\n#### 自定义三级\n\n",
        "1. 第一项\n   1. 子项甲\n   2. 子项乙\n2. 第二项\n\n   第二项的续段。\n\n- 圆点\n\n5. 从五开始\n6. 六\n\n",
        "```\nfn main() {\n    println!(\"hi\");\n}\n```",
        "> 名言警句。",
        "访问[官网](https://example.com/a_b)。",
        "[回到概述](#第一章-概述)",
        "脚注在此[^1]。",
        "公式 $x^{2}$",
        "![系统示意图](assets/image1.png)",
        "[^1]: 第一段。\n\n    第二段。\n",
    ];
    for e in expect {
        assert!(md.contains(e), "missing {e:?} in\n{md}");
    }
    assert!(!md.contains("图 1"), "the caption joins the picture:\n{md}");
    assert!(issues.iter().all(|i| i.severity < Severity::Lossy), "{issues:?}");
}

#[test]
fn wps_direct_formatting_and_outline_levels() {
    // No styles part at all: everything is direct formatting.
    let heading = |lvl: u32, t: &str| {
        format!(
            r#"<w:p><w:pPr><w:outlineLvl w:val="{lvl}"/><w:jc w:val="center"/></w:pPr>{}</w:p>"#,
            rp(r#"<w:rFonts w:eastAsia="黑体"/><w:b/><w:sz w:val="32"/>"#, t)
        )
    };
    let body = [
        heading(0, "一、总体要求"),
        p("", &format!("{}{}{}", r("正文"), rp(r#"<w:highlight w:val="yellow"/>"#, "高亮"), rp(r#"<w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/>"#, "底纹"))),
        heading(1, "（一）具体措施"),
        p("", &format!("{}{}{}{}", rp("<w:strike/>", "删除"), rp(r#"<w:u w:val="single"/>"#, "下划线"), rp(r#"<w:vertAlign w:val="superscript"/>"#, "上标"), rp(r#"<w:rFonts w:ascii="Courier New" w:hAnsi="Courier New"/>"#, "code_x"))),
        p("", &format!("{}<w:r><w:br/></w:r>{}", r("第一行"), r("第二行"))),
        p("", r#"<w:r><w:t>☐ 未完成</w:t></w:r>"#),
        p("", r#"<w:r><w:t>☑ 已完成</w:t></w:r>"#),
        p("", r#"<w:r><w:sym w:font="Wingdings" w:char="F0FE"/><w:t xml:space="preserve"> 符号框</w:t></w:r>"#),
        r#"<w:p><w:pPr><w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="auto"/></w:pBdr></w:pPr></w:p>"#.to_owned(),
        p("", &format!("{}<w:r><w:br w:type=\"page\"/></w:r>", r("分页前"))),
        p("", &r("分页后")),
    ]
    .concat();
    let (md, _) = Docx::new(&body).markdown();
    let expect = [
        "# 一、总体要求\n\n正文==高亮底纹==",
        "## （一）具体措施",
        "~~删除~~<u>下划线</u><sup>上标</sup>`code_x`",
        "第一行\\\n第二行",
        "- [ ] 未完成\n- [x] 已完成\n- [x] 符号框",
        "\n\n---\n\n分页前\n\n<div style=\"page-break-after: always\"></div>\n\n分页后\n",
    ];
    for e in expect {
        assert!(md.contains(e), "missing {e:?} in\n{md}");
    }
}

#[test]
fn merged_cells_become_an_html_table() {
    let tc = |props: &str, text: &str| format!("<w:tc><w:tcPr>{props}</w:tcPr><w:p>{}</w:p></w:tc>", r(text));
    let simple = format!(
        "<w:tbl><w:tblPr/><w:tblGrid/><w:tr>{}{}</w:tr><w:tr>{}{}</w:tr></w:tbl>",
        tc("", "名称"),
        tc("", "值"),
        tc("", "a|b"),
        format!(r#"<w:tc><w:p><w:pPr><w:jc w:val="right"/></w:pPr>{}</w:p></w:tc>"#, r("1")),
    );
    let merged = format!(
        "<w:tbl><w:tr><w:trPr><w:tblHeader/></w:trPr>{}{}</w:tr><w:tr>{}{}{}</w:tr><w:tr>{}{}{}</w:tr></w:tbl>",
        tc(r#"<w:vMerge w:val="restart"/>"#, "方法"),
        tc(r#"<w:gridSpan w:val="2"/>"#, "结果"),
        tc("<w:vMerge/>", ""),
        tc("", "甲 &amp; &lt;乙&gt;"),
        tc("", "丙"),
        tc("", "A"),
        format!("<w:tc><w:p>{}</w:p><w:p>{}</w:p></w:tc>", r("第一段"), r("第二段")),
        format!("<w:tc>{}{}</w:tc>", item(2, 0, &r("要点一")), item(2, 0, &r("要点二"))),
    );
    let body = format!("{simple}{}{merged}", p("", &r("之间")));
    let (md, _) = Docx::new(&body).numbering(NUMBERING).markdown();
    assert!(md.contains("| 名称 | 值 |\n|---|--:|\n| a\\|b | 1 |"), "{md}");
    assert!(md.contains("<table>\n<tr><th rowspan=\"2\">方法</th><th colspan=\"2\">结果</th></tr>\n<tr><td>甲 &amp; &lt;乙&gt;</td><td>丙</td></tr>"), "{md}");
    assert!(md.contains("<td>第一段<br>第二段</td><td><ul><li>要点一</li><li>要点二</li></ul></td>"), "{md}");
}

#[test]
fn tracked_changes_comments_fields_and_toc() {
    let body = [
        r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr><w:sdtContent><w:p><w:r><w:t>目录</w:t></w:r></w:p></w:sdtContent></w:sdt>"#.to_owned(),
        p("", &format!(r#"{}<w:ins w:id="1" w:author="甲"><w:r><w:t>新增</w:t></w:r></w:ins><w:del w:id="2" w:author="甲"><w:r><w:delText>删去</w:delText></w:r></w:del>{}"#, r("保留"), r("。"))),
        p("", &format!(r#"<w:commentRangeStart w:id="0"/>{}<w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r>"#, r("有批注"))),
        p("", &format!(r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> HYPERLINK "https://example.org/x y" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>{}<w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> XE "索引" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#, r("字段链接"))),
        p("", r#"<w:fldSimple w:instr=" PAGE "><w:r><w:t>7</w:t></w:r></w:fldSimple>"#),
    ]
    .concat();
    let doc = Docx::new(&body).comments(
        r#"<w:comment w:id="0" w:author="审阅人"><w:p><w:r><w:t>请核实</w:t></w:r></w:p></w:comment>"#,
    );
    let (md, issues) = doc.markdown();
    assert!(
        md.starts_with("[TOC]\n\n保留新增。\n\n有批注\n\n[字段链接](<https://example.org/x y>)\n\n7\n"),
        "{md}"
    );
    assert!(
        issues.iter().any(|i| i.severity == Severity::Approximate && i.message.contains("tracked")),
        "{issues:?}"
    );
    assert!(
        issues.iter().any(|i| i.severity == Severity::Info && i.message.contains("请核实")),
        "{issues:?}"
    );

    let mut pkg = Package::open(Cursor::new(doc.bytes())).unwrap();
    let document = wordread::Document::load(&mut pkg).unwrap();
    let opts = ImportOptions { accept_tracked_changes: false, ..ImportOptions::default() };
    let (md, ..) = wordread::to_markdown(&document, wordread::AssetSink::dry_run(), &opts).unwrap();
    assert!(md.contains("保留删去。"), "{md}");
}

#[test]
fn text_boxes_charts_and_linked_pictures() {
    let text_box = r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><wp:extent cx="100" cy="100"/><wp:docPr id="5" name="Text Box 5"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:txbx><w:txbxContent><w:p><w:r><w:t>框内文字</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback><w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>框内文字</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r>"#;
    let chart = r#"<w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><wp:docPr id="6" name="Chart 6" descr="销量图"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rIdChart"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#;
    let linked = r#"<w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><wp:docPr id="7" name="Picture 7"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:link="rIdExt"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#;
    let body = [p("", &format!("{}{text_box}", r("前文"))), p("", chart), p("", linked)].concat();
    let doc = Docx::new(&body).rel("rIdExt", "image", "http://127.0.0.1:9/never-fetched.png", true).rel(
        "rIdChart",
        "chart",
        "charts/chart1.xml",
        false,
    );
    let (md, issues) = doc.markdown();
    assert!(md.contains("前文\n\n框内文字"), "{md}");
    assert!(md.contains("**[chart: 销量图]**"), "{md}");
    assert!(md.contains("[linked picture](http://127.0.0.1:9/never-fetched.png)"), "{md}");
    assert!(
        issues.iter().any(|i| i.severity == Severity::Lossy && i.message.contains("chart")),
        "{issues:?}"
    );
    assert!(issues.iter().any(|i| i.message.contains("not downloaded")), "{issues:?}");
}

#[test]
fn display_math_numbers_and_escaping() {
    let math =
        |t: &str| format!(r#"<m:oMathPara><m:oMath><m:r><m:t>{t}</m:t></m:r></m:oMath></m:oMathPara>"#);
    let eq_table = format!(
        r#"<w:tbl><w:tr><w:tc><w:p/></w:tc><w:tc><w:p>{}</w:p></w:tc><w:tc><w:p>{}</w:p></w:tc></w:tr></w:tbl>"#,
        math("E=m"),
        r("（2.1）")
    );
    let body = [
        p("", &math("a+b")),
        eq_table,
        p("", &format!("{}{}", math("c"), r("(3)"))),
        p("", &r("价格 $5，*星号*，[方括号]，1. 不是列表，# 不是标题，snake_case，2 &lt; 3 &lt;b&gt;")),
        p("", &r("# 行首井号")),
    ]
    .concat();
    let (md, _) = Docx::new(&body).markdown();
    let expect = [
        "$$\na+b\n$$\n\n$$\nE=m \\tag{2.1}\n$$\n\n$$\nc \\tag{3}\n$$",
        "价格 \\$5，\\*星号\\*，\\[方括号\\]，1. 不是列表，# 不是标题，snake_case，2 < 3 \\<b>",
        "\\# 行首井号",
    ];
    for e in expect {
        assert!(md.contains(e), "missing {e:?} in\n{md}");
    }
}

#[test]
fn missing_parts_and_odd_order_are_tolerated() {
    // No styles, numbering pointing nowhere, a footnote reference without notes.
    let body = [
        item(9, 0, &r("无定义的编号")),
        p("", r#"<w:r><w:footnoteReference w:id="4"/></w:r>"#),
        p("Heading2", &r("未知样式名的标题")),
    ]
    .concat();
    let (md, issues) = Docx::new(&body).markdown();
    assert!(md.contains("无定义的编号"), "{md}");
    assert!(md.contains("## 未知样式名的标题"), "{md}");
    assert!(md.contains("[^1]"), "{md}");
    assert!(issues.iter().any(|i| i.severity == Severity::Lossy), "{issues:?}");
}

// ----- safety -------------------------------------------------------------------

#[test]
fn doctype_is_refused() {
    let mut doc = Docx::new("");
    doc.raw_document = Some(format!(
        r#"<?xml version="1.0"?><!DOCTYPE x [<!ENTITY a "aaaa">]><w:document xmlns:w="{W}"><w:body><w:p><w:r><w:t>&a;</w:t></w:r></w:p></w:body></w:document>"#
    ));
    let mut pkg = Package::open(Cursor::new(doc.bytes())).unwrap();
    assert!(wordread::Document::load(&mut pkg).is_err());
}

#[test]
fn oversized_parts_are_refused() {
    let big = p("", &r(&"字".repeat(40_000)));
    let doc = Docx::new(&big);
    let limits = Limits { entry: 64 * 1024, ..Limits::default() };
    let refused = Package::with_limits(Cursor::new(doc.bytes()), limits)
        .and_then(|mut pkg| wordread::Document::load(&mut pkg).map(drop));
    assert!(refused.is_err());
}

#[test]
fn hostile_targets_stay_inside_the_project() {
    let dir = tmp("hostile");
    let body = [
        p("", &inline_picture("rIdA", "a", 952500, 476250)),
        p("", &inline_picture("rIdB", "b", 952500, 476250)),
        p("", &inline_picture("rIdC", "c", 952500, 476250)),
    ]
    .concat();
    let mut doc = Docx::new(&body)
        .rel("rIdA", "image", "../../../../escape.png", false)
        .rel("rIdB", "image", "/etc/passwd", false)
        .rel("rIdC", "image", "media/con.png", false);
    doc.media.push(("word/media/con.png".into(), png(4, 4)));
    doc.extra.push(("escape.png".into(), png(4, 4)));
    let mut pkg = Package::open(Cursor::new(doc.bytes())).unwrap();
    let report = wordread::import(&mut pkg, &dir, "../evil", &ImportOptions::default()).unwrap();
    assert!(report.markdown.starts_with(&dir), "{:?}", report.markdown);
    assert!(!dir.parent().unwrap().join("escape.png").exists());
    for entry in walk(&dir) {
        assert!(entry.starts_with(&dir), "{entry:?}");
    }
    let md = std::fs::read_to_string(&report.markdown).unwrap();
    assert!(md.contains("](assets/"), "{md}");
    assert!(!md.contains(".."), "{md}");
}

#[test]
fn import_never_overwrites() {
    let dir = tmp("overwrite");
    let doc = Docx::new(
        &[
            p("", &inline_picture("rIdI", "图", 952500, 476250)),
            p("", &inline_picture("rIdJ", "同图", 952500, 476250)),
        ]
        .concat(),
    )
    .image("rIdI", "image1.png", png(30, 20))
    .image("rIdJ", "image2.png", png(30, 20));
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(dir.join("assets/image1.png"), b"user's own file").unwrap();
    let mut pkg = Package::open(Cursor::new(doc.bytes())).unwrap();
    let report = wordread::import(&mut pkg, &dir, "doc", &ImportOptions::default()).unwrap();
    assert_eq!(std::fs::read(dir.join("assets/image1.png")).unwrap(), b"user's own file");
    assert_eq!(report.assets, 1, "identical pictures are stored once");
    let md = std::fs::read_to_string(dir.join("doc.md")).unwrap();
    assert!(md.contains("![图](assets/image1-2.png)") && md.contains("![同图](assets/image1-2.png)"), "{md}");
    let mut pkg = Package::open(Cursor::new(doc.bytes())).unwrap();
    assert!(wordread::import(&mut pkg, &dir, "doc", &ImportOptions::default()).is_err());
    let mut pkg = Package::open(Cursor::new(doc.bytes())).unwrap();
    let opts = ImportOptions { overwrite: true, ..ImportOptions::default() };
    wordread::import(&mut pkg, &dir, "doc", &opts).unwrap();
}

fn tmp(tag: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("import-{tag}")).join("project");
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        if path.is_dir() {
            out.extend(walk(&path));
        }
        out.push(path);
    }
    out
}

// ----- mdpack's own documents ---------------------------------------------------

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples")
}

fn mdpack_docx(name: &str) -> Vec<u8> {
    let source = std::fs::read_to_string(examples().join(name)).unwrap();
    let mut diag = Diagnostics::default();
    mdpack::docx::convert_to_vec(&source, &examples(), Config::default(), &mut diag).unwrap()
}

fn count(md: &str, pattern: &str) -> usize {
    md.lines().filter(|l| l.starts_with(pattern)).count()
}

#[test]
fn mdpack_typora_syntax_comes_back() {
    let (md, issues) = md_of_bytes(mdpack_docx("typora-syntax.md"));
    let expect = [
        "# Typora 语法总览\n\n",
        "[TOC]",
        "### 1.1 段落与换行",
        "行末两个空格\\\n产生换行",
        "> 第一层引用。同一段的第二行。\n>\n> > 第二层引用，含 **加粗** 与 `code`。",
        "> [!NOTE]\n> 说明：补充信息。",
        "> [!CAUTION]\n",
        "- 减号列表\n  - 二级\n    1. 混合有序\n    2. 第二项\n       - 四级\n\n         四级条目的第二段。",
        "7. 从七开始\n8. 继续编号",
        "- [ ] 未完成任务\n- [x] 已完成任务\n  - [ ] 嵌套任务",
        "```\n\t制表符缩进\n",
        "| 左对齐 | 居中 | 右对齐 | 默认 |\n|---|:-:|--:|---|",
        "上文\n\n---\n\n下文",
        "数字脚注[^1]、命名脚注[^2]，以及再次引用同一脚注[^1]。",
        "~~删除线~~、<u>下划线</u>",
        "单词内的 snake_case_name 不受影响；转义 \\*星号\\* 与 \\_下划线\\_ 原样显示。",
        "H<sub>2</sub>O",
        "[文内链接](#23-链接)",
        "<td rowspan=\"2\">跨两行</td>",
        "$$\n\\begin{aligned}f(x)&=",
        "\\tag{1}\n$$",
        "[^2]: 命名脚注，含 **加粗**、`code` 与 $E=mc^{2}$。\n\n    脚注的第二段。",
    ];
    for e in expect {
        assert!(md.contains(e), "missing {e:?} in\n{md}");
    }
    assert!(count(&md, "## ") >= 4 && count(&md, "### ") >= 10, "{md}");
    let pictures = md.matches("](assets/").count() + md.matches("src=\"assets/").count();
    assert!(pictures >= if cfg!(feature = "diagrams") { 10 } else { 3 }, "{md}");
    assert!(!md.contains("  \n") && !md.contains("\n\n\n") && md.ends_with("\n") && !md.ends_with("\n\n"));
    assert!(issues.iter().all(|i| i.severity < Severity::Lossy), "{issues:?}");
}

#[test]
fn mdpack_academic_front_matter_and_tables() {
    let (md, _) = md_of_bytes(mdpack_docx("academic-zh.md"));
    assert!(md.starts_with("---\ntitle: 面向端侧部署的轻量级视觉 Transformer 研究\nsubtitle: A Lightweight Vision Transformer for On-Device Inference\nauthor: [张三, 李四, Jane Doe]\ndate: 2026 年 12 月\nabstract: |\n  视觉 Transformer"), "{md}");
    assert!(
        md.contains(
            "keywords: [视觉 Transformer, 模型压缩, 窗口注意力, on-device inference]\n---\n\n# 引言\n"
        ),
        "{md}"
    );
    assert!(
        md.contains("2. 设计通道重参数化模块，训练时多分支、推理时单分支：\n   1. 训练阶段使用 $3\\times3$"),
        "{md}"
    );
    assert!(md.contains("```\nclass WindowAttention(nn.Module):\n    \"\"\"局部窗口注意力"), "{md}");
    assert!(
        md.contains("| 模型 | 参数量 (M) | FLOPs (G) | 延迟 (ms) | Top-1 (%) |\n|---|--:|--:|--:|--:|"),
        "{md}"
    );
    assert!(md.contains("\\tag{2}\n$$"), "{md}");
    if cfg!(feature = "svg") {
        assert!(md.contains("![网络整体结构](assets/"), "{md}");
    }
    assert_eq!(md.matches("\n[^").count(), 3, "{md}");
}

#[test]
fn mdpack_showcase_lists_quotes_and_pictures() {
    let (md, _) = md_of_bytes(mdpack_docx("showcase.md"));
    let expect = [
        "- 含代码的条目：\n\n  ```\n  cargo build --release   # 编译\n  ```",
        "- 含引用的条目\n\n  > 引用内容",
        "3. 从三开始\n4. 继续\n   1. 嵌套有序",
        "> 第一层引用，包含 **加粗**、*强调* 与 `code`。\n>\n> > 第二层引用。",
        "> [!WARNING]\n> 操作不可撤销",
        "<th rowspan=\"2\">方法</th>",
        "| 转义 \\| 竖线 | $x^{2}$ | [链接](https://example.com) |",
        "![按原始尺寸显示的截图](assets/",
        "style=\"zoom:40%;\"",
        "泛型 Vec\\<String> 不应丢失",
    ];
    for e in expect {
        assert!(md.contains(e), "missing {e:?} in\n{md}");
    }
}

/// Every display formula of the examples, turned into OMML, back into TeX and
/// into OMML again, keeps its structure and its characters.
#[test]
fn equations_round_trip_through_omml() {
    let mut formulas: Vec<String> = Vec::new();
    for name in ["math.md", "academic-zh.md", "thesis-zh.md", "typora-syntax.md"] {
        let source = std::fs::read_to_string(examples().join(name)).unwrap();
        let mut rest = source.as_str();
        while let Some(start) = rest.find("\n$$\n") {
            let after = &rest[start + 4..];
            let Some(end) = after.find("\n$$") else { break };
            formulas.push(after[..end].to_owned());
            rest = &after[end + 3..];
        }
    }
    formulas.extend(
        [
            r"\frac{a}{b}+\sqrt[n]{x}+\binom{n}{k}",
            r"\sum_{i=1}^{n} x_i \prod_{j} y_j \int_a^b f \oint g",
            r"\lim_{x\to0}\frac{\sin x}{x}",
            r"\mathbf{A}\mathbb{R}\mathcal{L}\mathrm{d}x\boldsymbol{\alpha}",
            r"\hat{a}\tilde{b}\vec{c}\dot{d}\ddot{e}\bar{f}\overline{AB}\underline{x}",
            r"\overbrace{a+b}^{n}\underbrace{c+d}_{m}",
            r"\xrightarrow[below]{above}\xleftarrow{x}",
            r"\left( \frac{1}{2} \right] \left\{ x \middle| y \right\}",
            r"\begin{pmatrix}1&2\\3&4\end{pmatrix}\begin{vmatrix}a\end{vmatrix}",
            r"f(x)=\begin{cases}1&x>0\\0&\text{otherwise}\end{cases}",
            r"\begin{aligned}a&=b\\c&=d\end{aligned}",
            r"\cancel{x}\boxed{y}\phantom{z}",
            r"x^{2}_{i}{}^{14}_{6}\mathrm{C}f'(x)g''",
            r"\alpha\beta\Gamma\le\ge\neq\approx\infty\partial\nabla\cdot\times\pm",
            r"\operatorname{rank}A+\sin x+\log_2 n+\max_{i} a_i",
            r"\text{速度 } v=\frac{\Delta s}{\Delta t}",
        ]
        .map(str::to_owned),
    );
    assert!(formulas.len() > 30);
    let cfg = Config::default();
    let mut failures = Vec::new();
    for tex in &formulas {
        let first = mdpack::math::MathContext::default().convert(tex, true, &cfg);
        let xml = format!(r#"<m:oMath xmlns:m="{M}" xmlns:w="{W}">{}</m:oMath>"#, first.omml);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let Some(back) = wordread::omml_to_tex(doc.root_element()) else {
            failures.push(format!("{tex}: nothing came back"));
            continue;
        };
        let second = mdpack::math::MathContext::default().convert(&back, true, &cfg);
        if !second.problems.is_empty() {
            failures.push(format!("{tex}\n  -> {back}\n  problems {:?}", second.problems));
            continue;
        }
        let a = shape(&first.omml);
        let b = shape(&second.omml);
        if a != b {
            failures.push(format!("{tex}\n  -> {back}\n  {a}\n  {b}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} formulas changed:\n{}",
        failures.len(),
        formulas.len(),
        failures.join("\n\n")
    );
}

/// Structure and text without run properties.
fn shape(omml: &str) -> String {
    let xml = format!(r#"<m:oMath xmlns:m="{M}" xmlns:w="{W}">{omml}</m:oMath>"#);
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let mut out = String::new();
    walk_shape(doc.root_element(), &mut out);
    out.replace('\u{200B}', "")
}

fn walk_shape(n: roxmltree::Node<'_, '_>, out: &mut String) {
    let children: Vec<_> =
        n.children().filter(|c| c.is_element() && !c.tag_name().name().ends_with("Pr")).collect();
    match n.tag_name().name() {
        "r" => out.push_str(&children.iter().filter_map(|t| t.text()).collect::<String>()),
        "oMath" | "e" | "sub" | "sup" | "num" | "den" | "deg" | "fName" | "lim" => {
            children.iter().for_each(|c| walk_shape(*c, out))
        }
        name => {
            out.push_str(name);
            out.push('(');
            for (i, c) in children.iter().enumerate() {
                if i > 0 {
                    out.push('|');
                }
                walk_shape(*c, out);
            }
            out.push(')');
        }
    }
}

// ----- real files from LibreOffice -----------------------------------------------

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/import").join(name)
}

/// `MDPACK_DUMP=file.docx cargo test --test import dump -- --ignored --nocapture`
#[test]
#[ignore]
fn dump() {
    let path = std::env::var("MDPACK_DUMP").expect("MDPACK_DUMP");
    let (md, issues) = md_of_file(Path::new(&path));
    println!("{md}");
    for i in issues {
        eprintln!("{i}");
    }
}

/// `libreoffice-html.docx`: `soffice --headless --convert-to docx` of
/// `libreoffice-html.html` (LibreOffice 24.2).
#[test]
fn libreoffice_from_html() {
    let (md, issues) = md_of_file(&fixture("libreoffice-html.docx"));
    let expect = [
        "# 第一章 引言\n\n这是**加粗**、*斜体*、<u>下划线</u>、~~删除线~~与<sup>上标</sup>的中文段落，包含 English words 与[链接](https://example.com/doc)。",
        "1. 第一项\n2. 第二项\n   - 嵌套圆点\n   - 另一个\n3. 第三项\n\n- 无序一\n- 无序二",
        "| 名称 | 数值 |\n|---|--:|\n| 甲 | 10 |\n| 乙 | 20 |",
        "<th rowspan=\"2\" style=\"text-align: center\">方法</th><th colspan=\"2\" style=\"text-align: center\">结果</th>",
        "> 引用的一段话。",
        "```\nfn main() {\n    println!(\"hello\");\n}\n```",
        "![红色方块](assets/image1.png)",
        "\n\n---\n\n### 1.3.1 小节",
        "脚注示例[^1]结束。\n\n[^1]: 这是脚注内容。\n",
    ];
    for e in expect {
        assert!(md.contains(e), "missing {e:?} in\n{md}");
    }
    assert!(issues.iter().all(|i| i.severity < Severity::Approximate), "{issues:?}");
}

/// `libreoffice-math.docx`: `soffice --headless --convert-to docx` of
/// `libreoffice-math.fodt`, whose formulas LibreOffice exports as OMML.
#[test]
fn libreoffice_formulas_and_numbering() {
    let (md, _) = md_of_file(&fixture("libreoffice-math.docx"));
    let expect = [
        "# 公式\n\n行内公式 $x^{2}+\\frac{a}{b}$ 在句中，",
        "`inline_code`",
        "$$\n\\sum_{i=1}^{n} \\sqrt{i}\n$$",
        "## 编号列表\n\n3. 第三条\n4. 第四条",
        "<div style=\"page-break-after: always\"></div>\n\n分页后的段落。",
        "<tr><td colspan=\"2\">跨两列</td></tr>",
    ];
    for e in expect {
        assert!(md.contains(e), "missing {e:?} in\n{md}");
    }
}

/// `libreoffice-resaved-academic.docx`: mdpack's `examples/academic-zh.md`
/// opened and saved again as DOCX by LibreOffice, which renumbers every list
/// and rewrites styles and pictures.
#[test]
fn libreoffice_resaved_mdpack_document() {
    let dir = tmp("resaved");
    let mut pkg =
        Package::open(std::fs::File::open(fixture("libreoffice-resaved-academic.docx")).unwrap()).unwrap();
    let report = wordread::import(&mut pkg, &dir, "academic", &ImportOptions::default()).unwrap();
    let md = std::fs::read_to_string(&report.markdown).unwrap();
    let expect = [
        "---\ntitle: 面向端侧部署的轻量级视觉 Transformer 研究\n",
        "author: [张三, 李四, Jane Doe]\n",
        "1. 提出局部窗口与全局摘要相结合的注意力形式（见[第 2 节](#方法)），复杂度降为线性；\n2. 设计通道重参数化模块",
        "   1. 训练阶段使用 $3\\times3$、$1\\times1$ 与恒等三条分支；\n   2. 推理阶段合并为单个卷积，不改变输出；\n      - 合并过程无需重新训练；",
        "3. 在三个公开数据集上验证了方法的有效性。",
        "\\tag{1}\n$$",
        "![网络整体结构](assets/",
        "```\nclass WindowAttention(nn.Module):\n",
        "|---|--:|--:|--:|--:|",
        "[^3]: 测试时关闭动态调频",
    ];
    for e in expect {
        assert!(md.contains(e), "missing {e:?} in\n{md}");
    }
    assert_eq!(report.assets, 1);
    assert!(
        report.counts.footnotes == 3 && report.counts.tables >= 2 && report.counts.equations >= 2,
        "{:?}",
        report.counts
    );
    let picture = md.split("](assets/").nth(1).unwrap().split(')').next().unwrap();
    assert!(dir.join("assets").join(picture).is_file());
}
