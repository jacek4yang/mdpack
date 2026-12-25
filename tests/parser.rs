//! The document tree, seen from outside.

use mdpack::config::Config;
use mdpack::markdown::ast::*;
use mdpack::markdown::parse::{blocks, plain_text};

fn kinds(src: &str) -> Vec<BlockKind<'_>> {
    blocks(src, &Config::default()).map(|b| b.kind).collect()
}

/// Compact notation of a tree, for readable assertions.
fn show(src: &str) -> String {
    blocks(src, &Config::default()).map(|b| block(&b)).collect::<Vec<_>>().join(" ")
}

fn many(b: &[Block<'_>]) -> String {
    b.iter().map(block).collect::<Vec<_>>().join(" ")
}

fn block(b: &Block<'_>) -> String {
    match &b.kind {
        BlockKind::Heading { level, content, .. } => format!("h{level}({})", inlines(content)),
        BlockKind::Paragraph(i) => format!("p({})", inlines(i)),
        BlockKind::Quote { alert, blocks } => match alert {
            Some(a) => format!("{a:?}[{}]", many(blocks)),
            None => format!("quote[{}]", many(blocks)),
        },
        BlockKind::List(l) => {
            let items: Vec<_> = l
                .items
                .iter()
                .map(|i| format!("{}{}", i.task.map_or("", |t| if t { "☑" } else { "☐" }), many(&i.blocks)))
                .collect();
            let start = l.start.map_or(String::new(), |s| s.to_string());
            format!("{}{start}{{{}}}", if l.tight { "list" } else { "loose" }, items.join("; "))
        }
        BlockKind::Code { lang, text } => format!("code:{lang}({text})"),
        BlockKind::Math(t) => format!("math({})", t.trim()),
        BlockKind::Table(t) => {
            let rows = |r: &[Row<'_>]| {
                r.iter()
                    .map(|r| {
                        r.iter()
                            .map(|c| {
                                let span = if c.col_span + c.row_span > 2 {
                                    format!("{}x{}:", c.col_span, c.row_span)
                                } else {
                                    String::new()
                                };
                                format!("{span}{}", many(&c.blocks))
                            })
                            .collect::<Vec<_>>()
                            .join("|")
                    })
                    .collect::<Vec<_>>()
                    .join("/")
            };
            format!("table{:?}[{}][{}]", t.aligns, rows(&t.head), rows(&t.body))
        }
        BlockKind::Aligned { align, blocks } => format!("{align:?}[{}]", many(blocks)),
        BlockKind::FootnoteDefinition { label, blocks } => format!("fn:{label}[{}]", many(blocks)),
        BlockKind::Rule => "rule".into(),
        BlockKind::PageBreak => "break".into(),
        BlockKind::Toc => "toc".into(),
    }
}

fn inlines(i: &[Inline<'_>]) -> String {
    i.iter()
        .map(|i| match i {
            Inline::Text(t) => t.to_string(),
            Inline::Code(t) => format!("`{t}`"),
            Inline::Math { tex, display } => format!("{}{tex}$", if *display { "$$" } else { "$" }),
            Inline::Styled { style, content } => format!("{style:?}<{}>", inlines(content)),
            Inline::Link { dest, content, .. } => format!("[{}]({dest})", inlines(content)),
            Inline::Image(i) => format!("!{}({})", i.alt, i.dest),
            Inline::FootnoteReference(l) => format!("^{l}"),
            Inline::SoftBreak => "~".into(),
            Inline::LineBreak => "/".into(),
        })
        .collect()
}

#[test]
fn text_events_are_joined_without_copying() {
    let k = kinds("a_b_c * d [x] & e");
    let BlockKind::Paragraph(p) = &k[0] else { panic!() };
    assert!(matches!(&p[..], [Inline::Text(std::borrow::Cow::Borrowed("a_b_c * d [x] & e"))]), "{p:?}");
}

#[test]
fn front_matter_offsets_and_mid_document_rules() {
    let src = "---\ntitle: x\n---\n# A\n\ntext\n\n---\nb: c\n\n---\n";
    assert_eq!(show(src), "h1(A) p(text) rule p(b: c) rule");
    let first = blocks(src, &Config::default()).next().unwrap();
    assert_eq!(&src[first.offset..first.offset + 3], "# A");
}

#[test]
fn lists() {
    assert_eq!(show("- a\n- [x] b\n  - [ ] c\n"), "list{p(a); ☑p(b) list{☐p(c)}}");
    assert_eq!(show("3. a\n\n   b\n4. c\n"), "loose3{p(a) p(b); p(c)}");
    assert_eq!(show("- [ ] a\n\n- b\n"), "loose{☐p(a); p(b)}");
    assert_eq!(show("-\n- ```rust\n  x\n  ```\n"), "list{p(); code:rust(x)}");
}

#[test]
fn quotes_alerts_and_footnotes() {
    assert_eq!(show("> [!NOTE]\n> hi\n\n> a\n> > b"), "Note[p(hi)] quote[p(a) quote[p(b)]]");
    assert_eq!(show("x[^a]\n\n[^a]: one\n\n    two\n"), "p(x^a) fn:a[p(one) p(two)]");
}

#[test]
fn tables() {
    assert_eq!(
        show("|a|b|\n|-|:-:|\n|x \\| y|<br>z<br/>w|\n||**q**|"),
        "table[None, Center][p(a)|p(b)][p(x | y)|p(z/w)/p()|p(Strong<q>)]"
    );
}

#[test]
fn math_and_money() {
    assert_eq!(show("$x$ 为 $5/月,$6 和 $`y`$"), "p($x$ 为 $5/月,$6 和 $y$)");
    assert_eq!(show("$$\na\n$$"), "math(a)");
    assert_eq!(show("有 $$a$$ 时"), "p(有 $$a$ 时)");
    assert_eq!(show("```math\nE=mc^2\n```"), "math(E=mc^2)");
}

#[test]
fn special_paragraphs() {
    assert_eq!(
        show("[TOC]\n\n[toc]\n\n\\newpage\n\n<div style=\"page-break-after: always;\"></div>\n\nx"),
        "toc toc break break p(x)"
    );
}

#[test]
fn autolinks() {
    assert_eq!(
        show("见https://a.b/c_d_e。<https://x.y> <me@x.y> [https://in.link](u)"),
        "p(见[https://a.b/c_d_e](https://a.b/c_d_e)。[https://x.y](https://x.y) [me@x.y](mailto:me@x.y) [https://in.link](u))"
    );
}

#[test]
fn image_sizes() {
    let get = |src: &str| -> Image<'static> {
        let Some(BlockKind::Paragraph(p)) = blocks(src, &Config::default()).next().map(|b| b.kind) else {
            panic!("{src}")
        };
        let Some(Inline::Image(i)) = p.into_iter().next() else { panic!("{src}") };
        Image { dest: i.dest.into_owned().into(), title: i.title.into_owned().into(), ..i }
    };
    let i = get("![a|300x200](x.png \"T\")");
    assert_eq!((i.alt.as_str(), i.title.as_ref()), ("a", "T"));
    assert_eq!((i.width, i.height), (Some(Length::Pixels(300.0)), Some(Length::Pixels(200.0))));
    assert_eq!(get("![a|b](x.png)").alt, "a|b");
    let i = get("<img src=\"a&amp;b.png\" alt='x' style=\"zoom:50%;\" width=\"40%\" />");
    assert_eq!((i.dest.as_ref(), i.zoom, i.width), ("a&b.png", Some(0.5), Some(Length::Relative(0.4))));
}

#[test]
fn inline_html() {
    assert_eq!(
        show("H<sub>2</sub>O <kbd>Ctrl</kbd>+<b>*x*</b><br>y <!-- c -->z"),
        "p(HSubscript<2>O `Ctrl`+Strong<Emphasis<x>>/y z)"
    );
    assert_eq!(show("a Vec<String> and </T> b"), "p(a Vec<String> and </T> b)");
    assert_eq!(
        show("<a href=\"u?a=1&amp;b\">t</a> <span style=\"font-weight:bold\">s</span> <span>n</span>"),
        "p([t](u?a=1&b) Strong<s> n)"
    );
}

#[test]
fn html_blocks_contain_markdown() {
    assert_eq!(
        show("<div align=\"center\">\n\n**x**\n\n![i](a.png)\n\n</div>\n\nafter"),
        "Center[p(Strong<x>) p(!i(a.png))] p(after)"
    );
    assert_eq!(
        show("<p align=\"center\">\n  <img src=\"a.png\">\n  text\n</p>\nafter"),
        "Center[p(!(a.png)~text)] p(after)"
    );
    assert_eq!(show("<details>\n<summary>More</summary>\n\n- a\n\n</details>"), "p(Strong<More>) list{p(a)}");
    assert_eq!(show("<center>unclosed\n\nstill"), "Center[p(unclosed) p(still)]");
    assert_eq!(show("<h2 align=center>T &amp; U</h2><hr>"), "h2(T & U) rule");
}

#[test]
fn html_lists_and_pre() {
    assert_eq!(show("<ul><li>a<li>b <ol start=3><li>c</li></ol></li></ul>"), "list{p(a); p(b) list3{p(c)}}");
    assert_eq!(
        show("<pre><code class=\"language-c\">\nint  a;\n\n  &lt;b&gt;\n</code></pre>"),
        "code:c(int  a;\n\n  <b>)"
    );
}

#[test]
fn html_tables() {
    let src = "<table>\n<caption>Cap</caption>\n<thead><tr><th>A</th><th align=right>B</th></tr></thead>\n\
        <tbody>\n<tr><td rowspan=2>1</td><td>2</td></tr>\n<tr><td>\n\n- md\n\n</td></tr>\n</tbody></table>\n\nend";
    assert_eq!(show(src), "p(Cap) table[None, Right][p(A)|p(B)][1x2:p(1)|p(2)/list{p(md)}] p(end)");
    assert_eq!(
        show("<table><tr><th>h</th></tr><tr><td colspan=2>x</td></tr></table>"),
        "table[None, None][p(h)][2x1:p(x)]"
    );
}

#[test]
fn figures_and_media() {
    assert_eq!(
        show("<figure><img src=a.png alt=x><figcaption>Cap <b>b</b></figcaption></figure>"),
        "Center[p(!x(a.png)) p(Cap Strong<b>)]"
    );
    let mut b = blocks(
        "<video controls><source src=\"m/v.mp4\">no support</video>\n\n<script>x</script>",
        &Config::default(),
    );
    let got: Vec<_> = b.by_ref().map(|b| block(&b)).collect();
    assert_eq!(got, ["p([v.mp4](m/v.mp4))"]);
    assert_eq!(b.take_problems().len(), 2);
}

#[test]
fn hostile_nesting_keeps_the_text() {
    let deep = 20_000;
    for (open, close) in
        [("> ", ""), ("<div align=center>", "</div>"), ("<b>", "</b>"), ("<table><tr><td>", "")]
    {
        let src = format!("{}needle{}", open.repeat(deep), close.repeat(deep));
        let found = blocks(&src, &Config::default()).any(|b| block(&b).contains("needle"));
        assert!(found, "{open}");
    }
    let nested: String = (0..300).map(|i| format!("{}- x{i}\n", "  ".repeat(i))).collect();
    let text = show(&nested);
    assert!((0..300).all(|i| text.contains(&format!("x{i}"))));
    let stars = format!("{}needle{}", "*a ".repeat(3000), "*".repeat(3000));
    assert!(show(&stars).contains("needle"));
}

#[test]
fn plain_text_drops_formatting() {
    let k = kinds("# a **b** `c` [d](e) $f$\n");
    let BlockKind::Heading { content, slug, .. } = &k[0] else { panic!() };
    assert_eq!(plain_text(content), "a b c d f");
    assert_eq!(slug, "a-b-c-d-f");
}

#[test]
fn long_input_is_linear() {
    let start = std::time::Instant::now();
    let long = "中文 **重点：**内容 https://a.b/c `x` $y$ <b>z</b> ".repeat(40_000);
    let n = mdpack::markdown::normalize::normalize(
        &long,
        &Config::parse("[math]\ntex_delimiters = true").unwrap(),
    );
    assert_eq!(blocks(&n.text, &Config::default()).count(), 1);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

#[test]
fn rules_in_the_middle_do_not_hide_references() {
    let src = "text\n\n---\nsee ![a](x.png)\n\n![b](y.png)\n---\n\nmore\n";
    let refs = mdpack::markdown::scan::scan(src);
    let dests: Vec<_> = refs.iter().map(|r| &src[r.range.clone()]).collect();
    assert_eq!(dests, ["x.png", "y.png"]);
}
