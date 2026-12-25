//! Formulas end to end: valid XML, no empty arguments, nothing lost, no hangs.

use mdpack::config::Config;
use mdpack::math::{MathContext, MathOutput};

fn convert(tex: &str) -> MathOutput {
    MathContext::default().convert(tex, true, &Config::default())
}

/// Structure without run properties: `sSup(x,2)`.
fn shape(tex: &str) -> String {
    let xml = document(&convert(tex).omml);
    let doc = roxmltree::Document::parse(&xml).unwrap_or_else(|e| panic!("{tex}: {e}\n{xml}"));
    let mut out = String::new();
    walk(doc.root_element(), &mut out);
    out.replace('\u{200B}', "·")
}

fn document(omml: &str) -> String {
    format!("<m:oMath xmlns:m=\"m\" xmlns:w=\"w\">{omml}</m:oMath>")
}

fn walk(n: roxmltree::Node<'_, '_>, out: &mut String) {
    let children: Vec<_> =
        n.children().filter(|c| c.is_element() && !c.tag_name().name().ends_with("Pr")).collect();
    match n.tag_name().name() {
        "r" => out.push_str(children.iter().filter_map(|t| t.text()).collect::<String>().as_str()),
        "oMath" | "e" | "sub" | "sup" | "num" | "den" | "deg" | "fName" | "lim" => {
            children.iter().for_each(|c| walk(*c, out));
        }
        name => {
            out.push_str(name);
            out.push('(');
            for (i, c) in children.iter().enumerate() {
                if i > 0 {
                    out.push('|');
                }
                walk(*c, out);
            }
            out.push(')');
        }
    }
}

#[test]
fn structures() {
    for (tex, want) in [
        ("x^2+y_1", "sSup(x|2)+sSub(y|1)"),
        ("x_i^2", "sSubSup(x|i|2)"),
        ("10^23", "sSup(10|2)3"),
        ("f'(x)", "sSup(f|′)(x)"),
        ("\\frac{a}{b}", "f(a|b)"),
        ("\\frac12", "f(1|2)"),
        ("\\sqrt[3]{x}", "rad(3|x)"),
        ("\\sqrt x", "rad(|x)"),
        ("\\sum_{i=1}^n a_i b_i + c", "nary(i=1|n|sSub(a|i)sSub(b|i))+c"),
        ("\\int_0^1 f(x)\\,dx = 1", "nary(0|1|f(x)\u{2009}dx)=1"),
        ("\\sum_i \\sum_j a_{ij}", "nary(i||nary(j||sSub(a|ij)))"),
        ("\\sum", "nary(||·)"),
        ("\\bigcup_k^n S_k", "nary(k|n|sSub(S|k))"),
        ("\\sin x + \\cos(2x)", "func(sin|x)+func(cos|(2x))"),
        ("\\sin^2 x", "func(sSup(sin|2)|x)"),
        ("\\lim_{x\\to 0} f", "func(limLow(lim|x→0)|f)"),
        ("\\log_2 n", "func(sSub(log|2)|n)"),
        ("\\operatorname*{argmax}_x f", "func(limLow(argmax|x)|f)"),
        ("\\left( \\frac12 \\right]", "d(f(1|2))"),
        ("\\left\\{ x \\middle| y \\right\\}", "d(x|y)"),
        ("\\Big( x \\Big)^2", "sSup(d(x)|2)"),
        ("\\big| x \\big|", "d(x)"),
        ("\\hat{x}\\overline{AB}", "acc(x)bar(AB)"),
        ("\\underbrace{a+b}_{n}", "limLow(groupChr(a+b)|n)"),
        ("\\overset{!}{=}", "limUpp(=|!)"),
        ("\\begin{pmatrix}a&b\\\\c&d\\end{pmatrix}", "d(m(mr(a|b)|mr(c|d)))"),
        ("\\begin{cases}1 & x>0\\\\ 0\\end{cases}", "d(m(mr(1|x>0)|mr(0|·)))"),
        ("\\begin{aligned}a&=b\\\\&=c\\end{aligned}", "eqArr(a&=b|&=c)"),
        ("a &= b \\\\ c &= d", "eqArr(a&=b|c&=d)"),
        ("a \\\\ b", "eqArr(a|b)"),
        ("a \\\\", "a"),
        ("x^{2+}\\mathbb{R}^+_{\\ge 0}", "sSup(x|2+)sSubSup(ℝ|≥0|+)"),
        ("A \\xrightarrow[b]{a} B", "AlimLow(box(groupChr(\u{2002}a\u{2002}))|b)B"),
        ("{}^{14}C", "sPre(·|14|C)"),
        ("{n+1 \\over 2}", "f(n+1|2)"),
        ("\\binom{n}{k}", "d(f(n|k))"),
        ("a \\not= b \\not\\in C", "a≠b∉C"),
        ("\\mathbb{R}\\mathcal{L}\\mathfrak{g}", "ℝℒ𝔤"),
        ("\\text{若 $x>0$ 则}", "若 x>0 则"),
        ("x \\bmod 2", "x\u{2005}mod\u{2005}2"),
        ("\\ce{H2O}", "sSub(H|2)O"),
        ("\\ce{SO4^2-}", "sSubSup(SO|4|2−)"),
        ("\\color{red}{x}+\\textcolor{blue}{y}", "x+y"),
        ("\\boxed{x}", "borderBox(x)"),
        ("|x-a|<\\delta", "d(x−a)<δ"),
        ("a|x|^2", "asSup(d(x)|2)"),
        ("||x|-|y||", "d(d(x)−d(y))"),
        ("p(x|y)=|f(x)|", "p(x∣y)=d(f(x))"),
        ("P(|X|>1|Y)", "P(d(X)>1∣Y)"),
        ("f|_{x=0}", "fsSub(∣|x=0)"),
        ("f\\big|_{x=0}", "fsSub(∣|x=0)"),
        ("\\|v\\|_2 \\mid \\lvert w\\rvert", "sSub(d(v)|2)∣d(w)"),
        ("A \\to B \\xrightarrow{} C", "A→B⟶C"),
        ("[a](b)", "[a](b)"),
    ] {
        assert_eq!(shape(tex), want, "{tex}");
    }
}

#[test]
fn macros_labels_and_tags_persist() {
    let cfg = Config::default();
    let mut m = MathContext::default();
    let defs = m.convert(
        r"\newcommand{\R}{\mathbb{R}} \newcommand\norm[2][2]{\lVert #2\rVert_{#1}} \def\half{\frac12}",
        true,
        &cfg,
    );
    assert_eq!(defs, MathOutput::default());
    m.convert(r"\DeclareMathOperator{\rank}{rank}", true, &cfg);
    let out = m.convert(r"x\in\R,\ \norm{v}+\norm[1]{w}+\half+\rank A \tag{1.2} \label{eq:a}", true, &cfg);
    assert!(out.problems.is_empty(), "{:?}", out.problems);
    assert_eq!(out.tag.as_deref(), Some("1.2"));
    for part in ["ℝ", ">v<", "begChr m:val=\"‖\"", ">rank<"] {
        assert!(out.omml.contains(part), "{part}: {}", out.omml);
    }
    assert!(m.convert(r"\eqref{eq:a}", false, &cfg).omml.contains("(1.2)"));
}

#[test]
fn portable_variants_exist_only_where_needed() {
    let of = |tex: &str, display| MathContext::default().convert(tex, display, &Config::default());
    for tex in ["x^2", "|x|", "\\sum_i x_i", "A\\to B", "a\\\\b", "\\ce{A -> B}"] {
        assert_eq!(of(tex, true).fallback, None, "{tex}");
    }
    let out = of(r"a &= b \\ &= c", true);
    assert!(out.omml.contains("&amp;"));
    assert!(out.fallback.is_some_and(|f| f.contains("<m:m>") && !f.contains("&amp;")));
    assert!(of(r"\begin{aligned}a&=b\\&=c\end{aligned}", false).omml.contains("<m:m>"));
    let out = of(r"\xrightarrow[b]{a} \bigcup_i S", true);
    assert!(out.omml.contains("groupChr") && out.omml.contains("<m:chr m:val=\"⋃\"/>"));
    assert!(out.fallback.is_some_and(|f| !f.contains("groupChr") && !f.contains("nary") && f.contains("⟶")));
}

#[test]
fn upright_words_are_text() {
    let xml = convert(r"\mathrm{CE} = \mathrm{d}x").omml;
    assert_eq!(xml.matches("<m:nor/>").count(), 1);
    assert_eq!(xml.matches("<m:sty m:val=\"p\"/>").count(), 1);
}

#[test]
fn unknown_commands_stay_visible() {
    let out = convert(r"a \frobnicate b");
    assert!(out.omml.contains("\\frobnicate"));
    assert_eq!(out.problems.len(), 1);
}

const CORPUS: &[&str] = &[
    r"\begin{equation}\begin{split} x &= \frac{-b \pm \sqrt{b^2-4ac}}{2a} \\ &= 1 \end{split}\tag{3}\end{equation}",
    r"\left\{\begin{array}{l|r} a & b \\[2ex] \hline c & \text{若 $x_1$} \end{array}\right.",
    r"\xrightarrow[\Delta]{\ce{2H2 + O2 ->[\text{点燃}] 2H2O}} \prod_{\substack{i<j\\j<k}}^{\infty}{}_a^b\mathbf{x}'",
    r"\def\a{\b\b}\def\b{\a\a}\a \newcommand{\x}[1]{\x{#1#1}}\x{y}",
    r"\iint\limits_D \Bigl[ \oint\nolimits_C \biggl( \sum_i \sin \log x \biggr) \Bigr]^{2^{3^4}} \over \lim\sup",
];

fn check(tex: &str) {
    let out = convert(tex);
    check_xml(tex, &document(&out.omml));
    if let Some(fallback) = out.fallback {
        check_xml(tex, &document(&fallback));
    }
}

fn check_xml(tex: &str, xml: &str) {
    let options = roxmltree::ParsingOptions::default();
    let doc =
        roxmltree::Document::parse_with_options(xml, options).unwrap_or_else(|e| panic!("{tex:?}: {e}"));
    for n in doc.descendants().filter(roxmltree::Node::is_element) {
        let argument =
            matches!(n.tag_name().name(), "e" | "sub" | "sup" | "num" | "den" | "deg" | "fName" | "lim");
        if argument && !n.has_children() {
            let properties =
                n.prev_siblings().chain(n.next_siblings()).find(|s| s.tag_name().name().ends_with("Pr"));
            let hide = format!("{}Hide", n.tag_name().name());
            let hidden = properties.is_some_and(|p| p.children().any(|c| c.tag_name().name() == hide));
            assert!(hidden, "{tex:?}: empty {}", n.tag_name().name());
        }
    }
}

#[test]
fn truncated_and_random_input_never_breaks() {
    for tex in CORPUS {
        for (i, _) in tex.char_indices() {
            check(&tex[..i]);
            check(&tex[i..]);
        }
    }
    let pieces = [
        "{",
        "}",
        "^",
        "_",
        "&",
        "\\\\",
        "\\left(",
        "\\right)",
        "\\middle|",
        "\\begin{matrix}",
        "\\end{matrix}",
        "\\frac",
        "\\sqrt",
        "[",
        "]",
        "'",
        "x",
        "1",
        " ",
        "\\sum",
        "\\sin",
        "\\big(",
        "\\big)",
        "\\big|",
        "\\text{",
        "$",
        "\\over",
        "\\not",
        "\\hat",
        "\\ce{",
        "->",
        "\\limits",
        "\\def\\x",
        "\\x",
        "#1",
        "中",
        "\\begin{cases}",
        "\\end{cases}",
        "\\tag{",
        "\\,",
        "+",
        "=",
        "(",
    ];
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    for _ in 0..3000 {
        let mut tex = String::new();
        for _ in 0..30 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            tex.push_str(pieces[(seed % pieces.len() as u64) as usize]);
        }
        check(&tex);
    }
}

#[test]
fn deep_and_long_input_is_linear() {
    let start = std::time::Instant::now();
    for unit in [
        "{",
        "\\sqrt",
        "\\sum",
        "\\sin",
        "\\sum(",
        "\\sin(",
        "x^",
        "\\left(",
        "\\big(",
        "\\sqrt[",
        "\\begin{matrix}",
        "a\\over ",
        "\\\\[",
    ] {
        let out = convert(&unit.repeat(20_000));
        assert!(out.omml.len() < 40_000_000, "{unit}: {}", out.omml.len());
    }
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
}

#[test]
fn physics_macros_are_opt_in() {
    let mut cfg = Config::default();
    cfg.math.physics = true;
    let mut math = MathContext::default();
    let output = math.convert(r"\dv[2]{f}{x}+\pdv{u}{t}+\ket{psi}+\bra{phi}", false, &cfg);
    assert!(output.omml.contains("<m:f>"), "{}", output.omml);
    assert!(output.problems.is_empty(), "{:?}", output.problems);
}

#[test]
fn half_open_interval_survives_libreoffice() {
    // LibreOffice drops a formula from an unmatched `[` on, so the portable
    // variant sets `[a,b)` as a delimiter pair; Word keeps plain characters.
    let out = convert(r"Q = f(B \cap [a, b))");
    assert_eq!(shape(r"Q = f(B \cap [a, b))"), "Q=f(B∩[a,b))");
    let portable = out.fallback.expect("a portable variant");
    assert!(portable.contains("<m:begChr m:val=\"[\"/>"), "{portable}");
    assert!(portable.contains("<m:endChr m:val=\")\"/>"), "{portable}");
    assert!(convert(r"f(x) + [y]").fallback.is_none());
}
