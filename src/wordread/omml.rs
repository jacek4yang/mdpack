//! Office Math (OMML) back to LaTeX, the reverse of `crate::math`.
//!
//! The output aims at Typora/MathJax and at `crate::math` re-reading it to the same
//! structure. Unknown elements keep their text so nothing silently disappears.

use std::collections::HashMap;
use std::sync::LazyLock;

use roxmltree::Node;

const M: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
const DEPTH: usize = 96;

fn is_m(n: Node, name: &str) -> bool {
    n.is_element() && n.tag_name().name() == name
}

fn mchild<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is_m(*c, name))
}

fn mval<'a>(n: Node<'a, '_>) -> Option<&'a str> {
    n.attribute((M, "val"))
        .or_else(|| n.attribute("val"))
        .or_else(|| n.attributes().find(|a| a.name() == "val").map(|a| a.value()))
}

/// `<m:xPr><m:name m:val=…/></m:xPr>` of element `n`.
fn prop<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    let pr = n.children().find(|c| c.is_element() && c.tag_name().name().ends_with("Pr"))?;
    let p = mchild(pr, name)?;
    Some(mval(p).unwrap_or("1"))
}

fn on(v: Option<&str>) -> bool {
    v.is_some_and(|v| matches!(v, "1" | "on" | "true"))
}

#[rustfmt::skip]
const SYMBOLS: &str = "sum ∑ prod ∏ coprod ∐ bigcup ⋃ bigcap ⋂ bigvee ⋁ bigwedge ⋀ bigoplus ⨁ bigotimes ⨂ \
    bigodot ⨀ biguplus ⨄ bigsqcup ⨆ int ∫ iint ∬ iiint ∭ iiiint ⨌ oint ∮ oiint ∯ oiiint ∰ \
    alpha α beta β gamma γ delta δ epsilon ϵ varepsilon ε zeta ζ eta η theta θ \
    vartheta ϑ iota ι kappa κ varkappa ϰ lambda λ mu μ nu ν xi ξ pi π varpi ϖ rho ρ \
    varrho ϱ sigma σ varsigma ς tau τ upsilon υ phi ϕ varphi φ chi χ psi ψ omega ω \
    Gamma Γ Delta Δ Theta Θ Lambda Λ Xi Ξ Pi Π Sigma Σ Upsilon Υ Phi Φ Psi Ψ Omega Ω \
    infty ∞ partial ∂ nabla ∇ hbar ℏ ell ℓ wp ℘ Re ℜ Im ℑ aleph ℵ beth ℶ gimel ℷ daleth ℸ \
    imath ı jmath ȷ forall ∀ exists ∃ nexists ∄ neg ¬ emptyset ∅ top ⊤ bot ⊥ \
    angle ∠ measuredangle ∡ sphericalangle ∢ triangle △ square □ blacksquare ■ Diamond ◇ lozenge ◊ \
    blacklozenge ⧫ bigstar ★ clubsuit ♣ diamondsuit ♢ heartsuit ♡ spadesuit ♠ flat ♭ natural ♮ sharp ♯ \
    checkmark ✓ maltese ✠ dagger † ddagger ‡ prime ′ backprime ‵ eth ð mho ℧ Finv Ⅎ complement ∁ \
    ldots … cdots ⋯ vdots ⋮ ddots ⋱ | ‖ surd √ \
    blacktriangle ▲ blacktriangledown ▼ triangledown ▽ bigcirc ◯ \
    pm ± mp ∓ times × div ÷ cdot ⋅ ast ∗ star ⋆ circ ∘ bullet ∙ oplus ⊕ ominus ⊖ \
    otimes ⊗ oslash ⊘ odot ⊙ cap ∩ cup ∪ uplus ⊎ sqcap ⊓ sqcup ⊔ vee ∨ wedge ∧ \
    setminus ∖ wr ≀ amalg ⨿ diamond ⋄ triangleleft ◁ triangleright ▷ \
    bigtriangleup △ lhd ⊲ rhd ⊳ unlhd ⊴ unrhd ⊵ dotplus ∔ divideontimes ⋇ \
    ltimes ⋉ rtimes ⋊ curlywedge ⋏ curlyvee ⋎ veebar ⊻ barwedge ⊼ \
    circledast ⊛ circledcirc ⊚ circleddash ⊝ intercal ⊺ Cap ⋒ Cup ⋓ \
    boxplus ⊞ boxminus ⊟ boxtimes ⊠ boxdot ⊡ gtrdot ⋗ lessdot ⋖ \
    le ≤ ge ≥ ne ≠ ll ≪ gg ≫ lll ⋘ ggg ⋙ equiv ≡ sim ∼ simeq ≃ \
    approx ≈ approxeq ≊ cong ≅ asymp ≍ doteq ≐ doteqdot ≑ propto ∝ prec ≺ succ ≻ \
    preceq ⪯ succeq ⪰ preccurlyeq ≼ succcurlyeq ≽ precsim ≾ succsim ≿ \
    leqslant ⩽ geqslant ⩾ leqq ≦ geqq ≧ lesssim ≲ gtrsim ≳ lessapprox ⪅ gtrapprox ⪆ lessgtr ≶ gtrless ≷ \
    in ∈ notin ∉ ni ∋ subset ⊂ supset ⊃ \
    subseteq ⊆ supseteq ⊇ nsubseteq ⊈ nsupseteq ⊉ subsetneq ⊊ supsetneq ⊋ \
    Subset ⋐ Supset ⋑ sqsubset ⊏ sqsupset ⊐ sqsubseteq ⊑ sqsupseteq ⊒ \
    mid ∣ nmid ∤ parallel ∥ nparallel ∦ vdash ⊢ dashv ⊣ models ⊨ Vdash ⊩ \
    nvdash ⊬ nvDash ⊭ bowtie ⋈ smile ⌣ frown ⌢ therefore ∴ because ∵ \
    coloneqq ≔ triangleq ≜ circeq ≗ bumpeq ≏ Bumpeq ≎ eqcirc ≖ backsim ∽ \
    nless ≮ ngtr ≯ nleq ≰ ngeq ≱ lneq ⪇ gneq ⪈ lneqq ≨ gneqq ≩ \
    nprec ⊀ nsucc ⊁ nsim ≁ ncong ≇ \
    rightarrow → leftarrow ← leftrightarrow ↔ Rightarrow ⇒ Leftarrow ⇐ Leftrightarrow ⇔ \
    longrightarrow ⟶ longleftarrow ⟵ longleftrightarrow ⟷ Longrightarrow ⟹ \
    Longleftarrow ⟸ Longleftrightarrow ⟺ mapsto ↦ longmapsto ⟼ hookrightarrow ↪ hookleftarrow ↩ \
    uparrow ↑ downarrow ↓ updownarrow ↕ Uparrow ⇑ Downarrow ⇓ Updownarrow ⇕ nearrow ↗ searrow ↘ swarrow ↙ \
    nwarrow ↖ rightharpoonup ⇀ rightharpoondown ⇁ leftharpoonup ↼ leftharpoondown ↽ rightleftharpoons ⇌ \
    leftrightharpoons ⇋ rightleftarrows ⇄ leftrightarrows ⇆ rightrightarrows ⇉ leftleftarrows ⇇ \
    upuparrows ⇈ downdownarrows ⇊ upharpoonright ↾ upharpoonleft ↿ downharpoonright ⇂ downharpoonleft ⇃ \
    rightsquigarrow ⇝ leftrightsquigarrow ↭ twoheadrightarrow ↠ twoheadleftarrow ↞ \
    rightarrowtail ↣ leftarrowtail ↢ dashrightarrow ⇢ dashleftarrow ⇠ curvearrowright ↷ curvearrowleft ↶ \
    circlearrowright ↻ circlearrowleft ↺ looparrowright ↬ looparrowleft ↫ Lsh ↰ Rsh ↱ multimap ⊸ \
    nrightarrow ↛ nleftarrow ↚ nleftrightarrow ↮ nRightarrow ⇏ nLeftarrow ⇍ nLeftrightarrow ⇎ \
    langle ⟨ rangle ⟩ lfloor ⌊ rfloor ⌋ lceil ⌈ rceil ⌉ ulcorner ⌜ urcorner ⌝ llcorner ⌞ lrcorner ⌟";

static NAMES: LazyLock<HashMap<char, &'static str>> = LazyLock::new(|| {
    let mut map = HashMap::new();
    let mut words = SYMBOLS.split_whitespace();
    while let (Some(name), Some(symbol)) = (words.next(), words.next()) {
        if let Some(c) = symbol.chars().next() {
            map.entry(c).or_insert(name);
        }
    }
    map
});

const FUNCTIONS: &[&str] = &[
    "sin", "cos", "tan", "cot", "sec", "csc", "sinh", "cosh", "tanh", "coth", "arcsin", "arccos", "arctan",
    "arg", "ln", "log", "lg", "exp", "dim", "ker", "deg", "hom", "lim", "max", "min", "sup", "inf", "gcd",
    "det", "Pr",
];

fn function_command(word: &str) -> Option<String> {
    let w = word.trim();
    if FUNCTIONS.contains(&w) {
        return Some(format!("\\{w}"));
    }
    Some(match w {
        "lim sup" | "limsup" => "\\limsup".into(),
        "lim inf" | "liminf" => "\\liminf".into(),
        "arg max" | "argmax" => "\\operatorname*{arg\\,max}".into(),
        "arg min" | "argmin" => "\\operatorname*{arg\\,min}".into(),
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Font {
    Plain,
    Roman,
    Bold,
    BoldItalic,
    Script,
    Fraktur,
    Double,
    Sans,
    Mono,
}

impl Font {
    fn command(self) -> &'static str {
        match self {
            Font::Plain => "",
            Font::Roman => "mathrm",
            Font::Bold => "mathbf",
            Font::BoldItalic => "boldsymbol",
            Font::Script => "mathcal",
            Font::Fraktur => "mathfrak",
            Font::Double => "mathbb",
            Font::Sans => "mathsf",
            Font::Mono => "mathtt",
        }
    }
}

/// A mathematical alphanumeric symbol → its font and plain letter.
fn unstyle(c: char) -> Option<(Font, char)> {
    let hole = match c {
        'ℂ' => Some((Font::Double, 'C')),
        'ℍ' => Some((Font::Double, 'H')),
        'ℕ' => Some((Font::Double, 'N')),
        'ℙ' => Some((Font::Double, 'P')),
        'ℚ' => Some((Font::Double, 'Q')),
        'ℝ' => Some((Font::Double, 'R')),
        'ℤ' => Some((Font::Double, 'Z')),
        'ℬ' => Some((Font::Script, 'B')),
        'ℰ' => Some((Font::Script, 'E')),
        'ℱ' => Some((Font::Script, 'F')),
        'ℋ' => Some((Font::Script, 'H')),
        'ℐ' => Some((Font::Script, 'I')),
        'ℒ' => Some((Font::Script, 'L')),
        'ℳ' => Some((Font::Script, 'M')),
        'ℛ' => Some((Font::Script, 'R')),
        'ℯ' => Some((Font::Script, 'e')),
        'ℊ' => Some((Font::Script, 'g')),
        'ℴ' => Some((Font::Script, 'o')),
        'ℭ' => Some((Font::Fraktur, 'C')),
        'ℌ' => Some((Font::Fraktur, 'H')),
        'ℨ' => Some((Font::Fraktur, 'Z')),
        'ℎ' => Some((Font::Plain, 'h')),
        _ => None,
    };
    if hole.is_some() {
        return hole;
    }
    let code = c as u32;
    let letters = [
        (0x1D400, Font::Bold),
        (0x1D434, Font::Plain),
        (0x1D468, Font::BoldItalic),
        (0x1D49C, Font::Script),
        (0x1D4D0, Font::Script),
        (0x1D504, Font::Fraktur),
        (0x1D538, Font::Double),
        (0x1D56C, Font::Fraktur),
        (0x1D5A0, Font::Sans),
        (0x1D5D4, Font::Sans),
        (0x1D608, Font::Sans),
        (0x1D63C, Font::Sans),
        (0x1D670, Font::Mono),
    ];
    for (base, font) in letters {
        if (base..base + 52).contains(&code) {
            let i = code - base;
            let ch = if i < 26 { b'A' + i as u8 } else { b'a' + (i - 26) as u8 };
            return Some((font, ch as char));
        }
    }
    for (base, font) in [
        (0x1D7CE, Font::Bold),
        (0x1D7D8, Font::Double),
        (0x1D7E2, Font::Sans),
        (0x1D7EC, Font::Sans),
        (0x1D7F6, Font::Mono),
    ] {
        if (base..base + 10).contains(&code) {
            return Some((font, (b'0' + (code - base) as u8) as char));
        }
    }
    None
}

fn accent(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{302}' | '\u{2C6}' | '^' => "hat",
        '\u{303}' | '\u{2DC}' | '~' => "tilde",
        '\u{305}' | '\u{304}' | '\u{AF}' | '\u{203E}' => "bar",
        '\u{20D7}' | '\u{2192}' => "vec",
        '\u{20D6}' | '\u{2190}' => "overleftarrow",
        '\u{20E1}' | '\u{2194}' => "overleftrightarrow",
        '\u{307}' | '\u{2D9}' => "dot",
        '\u{308}' | '\u{A8}' => "ddot",
        '\u{20DB}' => "dddot",
        '\u{20DC}' => "ddddot",
        '\u{30C}' | '\u{2C7}' => "check",
        '\u{306}' | '\u{2D8}' => "breve",
        '\u{301}' | '\u{B4}' => "acute",
        '\u{300}' | '`' => "grave",
        '\u{30A}' | '\u{2DA}' => "mathring",
        _ => return None,
    })
}

fn arrow(c: &str) -> Option<&'static str> {
    Some(match c {
        "→" | "⟶" => "xrightarrow",
        "←" | "⟵" => "xleftarrow",
        "↔" | "⟷" => "xleftrightarrow",
        "⇒" | "⟹" => "xRightarrow",
        "⇐" | "⟸" => "xLeftarrow",
        "⇔" | "⟺" => "xLeftrightarrow",
        "↦" | "⟼" => "xmapsto",
        "↪" => "xhookrightarrow",
        "↩" => "xhookleftarrow",
        "⇀" => "xrightharpoonup",
        "⇁" => "xrightharpoondown",
        "↼" => "xleftharpoonup",
        "↽" => "xleftharpoondown",
        "⇌" => "xrightleftharpoons",
        "⇋" => "xleftrightharpoons",
        "↠" => "xtwoheadrightarrow",
        "=" | "══" => "xlongequal",
        _ => return None,
    })
}

fn delimiter(c: &str, left: bool) -> String {
    match c {
        "" => ".".into(),
        "{" => "\\{".into(),
        "}" => "\\}".into(),
        "⟨" | "〈" => "\\langle".into(),
        "⟩" | "〉" => "\\rangle".into(),
        "‖" | "∥" => "\\|".into(),
        "∣" => "|".into(),
        "⌊" => "\\lfloor".into(),
        "⌋" => "\\rfloor".into(),
        "⌈" => "\\lceil".into(),
        "⌉" => "\\rceil".into(),
        "⟦" => "\\llbracket".into(),
        "⟧" => "\\rrbracket".into(),
        "(" | ")" | "[" | "]" | "|" | "/" => c.into(),
        other => {
            let _ = left;
            other
                .chars()
                .next()
                .map(|ch| symbol(ch).unwrap_or_else(|| ch.to_string()))
                .unwrap_or_else(|| ".".into())
        }
    }
}

/// LaTeX for a single character in math mode; `None` for plain ASCII letters/digits.
fn symbol(c: char) -> Option<String> {
    Some(match c {
        '−' | '‐' | '–' => "-".into(),
        '′' => "'".into(),
        '″' => "''".into(),
        '‴' => "'''".into(),
        '°' => "^{\\circ}".into(),
        '∗' => "*".into(),
        '…' => "\\ldots".into(),
        '\u{2009}' | '\u{200A}' => "\\,".into(),
        '\u{205F}' | '\u{2005}' => "\\:".into(),
        '\u{2004}' => "\\;".into(),
        '\u{A0}' => "~".into(),
        '\u{2002}' => "\\enspace".into(),
        '\u{2003}' => "\\quad".into(),
        '\u{200B}' | '\u{2061}' | '\u{2062}' | '\u{2063}' | '\u{2064}' | '\u{FEFF}' => String::new(),
        '#' | '$' | '%' | '&' | '_' | '{' | '}' => format!("\\{c}"),
        '\\' => "\\backslash".into(),
        '^' => "\\hat{}".into(),
        '~' => "\\sim".into(),
        c => return NAMES.get(&c).map(|n| format!("\\{n}")),
    })
}

/// Characters inside `\text{…}`, where only text-mode commands work.
fn escape_text_mode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\textbackslash{}"),
            '^' => out.push_str("\\textasciicircum{}"),
            '~' => out.push_str("\\textasciitilde{}"),
            '{' | '}' | '#' | '$' | '%' | '&' | '_' => {
                out.push('\\');
                out.push(c);
            }
            '\u{200B}' => {}
            c => out.push(c),
        }
    }
    out
}

fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\backslash "),
            '{' | '}' | '#' | '$' | '%' | '&' | '_' => {
                out.push('\\');
                out.push(c);
            }
            '^' => out.push_str("\\hat{}"),
            '~' => out.push_str("\\sim "),
            '\u{200B}' => {}
            c => out.push(c),
        }
    }
    out
}

/// Append `s`, separating a control word from a following letter.
fn push(out: &mut String, s: &str) {
    if s.is_empty() {
        return;
    }
    if s.starts_with(|c: char| c.is_ascii_alphabetic()) && ends_with_control_word(out) {
        out.push(' ');
    }
    out.push_str(s);
}

fn ends_with_control_word(s: &str) -> bool {
    let trimmed = s.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    trimmed.len() < s.len() && trimmed.ends_with('\\') && !trimmed.ends_with("\\\\")
}

/// `{x}` unless `x` is one character or one command.
fn group(x: &str) -> String {
    let x = x.trim();
    if x.is_empty() {
        return "{}".into();
    }
    if x.chars().count() == 1 || is_atom(x) { x.to_owned() } else { format!("{{{x}}}") }
}

/// `\alpha`, `\mathbf{K}`, `\mathrm{CE}`, `\hat{x}`: one control word with at
/// most one braced argument, which a script can follow without braces.
fn is_atom(x: &str) -> bool {
    let Some(rest) = x.strip_prefix('\\') else { return false };
    let name_len = rest.chars().take_while(|c| c.is_ascii_alphabetic()).count();
    if name_len == 0 {
        return false;
    }
    let name = &rest[..name_len];
    if matches!(
        name,
        "left"
            | "right"
            | "begin"
            | "end"
            | "frac"
            | "dfrac"
            | "tfrac"
            | "binom"
            | "sqrt"
            | "overset"
            | "underset"
            | "stackrel"
    ) {
        return false;
    }
    let tail = &rest[name_len..];
    if tail.is_empty() {
        return true;
    }
    let Some(inner) = tail.strip_prefix('{').and_then(|t| t.strip_suffix('}')) else { return false };
    let mut depth = 0i32;
    for c in inner.chars() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// A braced argument, always.
fn arg(x: &str) -> String {
    format!("{{{}}}", x.trim())
}

#[derive(Debug, Default)]
struct Writer {
    /// Inside `m:eqArr`: `&` is an alignment point.
    align: bool,
    depth: usize,
}

/// LaTeX for an `m:oMath`, `m:oMathPara` or any OMML element. `None` when the
/// formula is empty.
pub fn omml_to_tex(node: Node) -> Option<String> {
    let mut w = Writer::default();
    let tex = if is_m(node, "oMathPara") {
        let parts: Vec<String> = node
            .children()
            .filter(|c| is_m(*c, "oMath"))
            .map(|m| w.row(m))
            .filter(|s| !s.trim().is_empty())
            .collect();
        if parts.len() > 1 {
            format!("\\begin{{gathered}}\n{}\n\\end{{gathered}}", parts.join(" \\\\\n"))
        } else {
            parts.into_iter().next().unwrap_or_default()
        }
    } else {
        w.row(node)
    };
    let tex = tidy(&tex);
    (!tex.is_empty()).then_some(tex)
}

fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.trim().chars() {
        if c == ' ' {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            space = false;
            out.push(c);
        }
    }
    out
}

impl Writer {
    /// The children of `n` as one row.
    fn row(&mut self, n: Node) -> String {
        let mut out = String::new();
        if self.depth > DEPTH {
            return out;
        }
        self.depth += 1;
        for c in n.children().filter(|c| c.is_element()) {
            let part = self.element(c);
            push(&mut out, &part);
        }
        self.depth -= 1;
        out
    }

    fn arg_of(&mut self, n: Node, name: &str) -> String {
        mchild(n, name).map(|e| self.row(e)).unwrap_or_default()
    }

    fn element(&mut self, c: Node) -> String {
        let name = c.tag_name().name();
        if name.ends_with("Pr") && name != "Pr" {
            return String::new();
        }
        match name {
            "r" => self.run(c),
            "t" => escape_text(c.text().unwrap_or("")),
            "f" => self.fraction(c),
            "sSup" => {
                let base = self.arg_of(c, "e");
                let sup = self.arg_of(c, "sup");
                script(&base, None, Some(&sup))
            }
            "sSub" => {
                let base = self.arg_of(c, "e");
                let sub = self.arg_of(c, "sub");
                script(&base, Some(&sub), None)
            }
            "sSubSup" => {
                let base = self.arg_of(c, "e");
                let sub = self.arg_of(c, "sub");
                let sup = self.arg_of(c, "sup");
                script(&base, Some(&sub), Some(&sup))
            }
            "sPre" => {
                let sub = self.arg_of(c, "sub");
                let sup = self.arg_of(c, "sup");
                let base = self.arg_of(c, "e");
                let mut s = "{}".to_owned();
                if !sub.trim().is_empty() {
                    s.push_str(&format!("_{}", arg(&sub)));
                }
                if !sup.trim().is_empty() {
                    s.push_str(&format!("^{}", arg(&sup)));
                }
                format!("{s}{}", group(&base))
            }
            "rad" => {
                let deg = self.arg_of(c, "deg");
                let body = self.arg_of(c, "e");
                if on(prop(c, "degHide")) || deg.trim().is_empty() {
                    format!("\\sqrt{}", arg(&body))
                } else {
                    format!("\\sqrt[{}]{}", deg.trim(), arg(&body))
                }
            }
            "nary" => self.nary(c),
            "d" => self.delimited(c),
            "m" => self.matrix(c, None),
            "eqArr" => self.eq_array(c),
            "func" => self.function(c),
            "acc" => {
                let mark = prop(c, "chr").and_then(|v| v.chars().next()).unwrap_or('\u{302}');
                let body = self.arg_of(c, "e");
                match accent(mark) {
                    Some(cmd) => format!("\\{cmd}{}", arg(&body)),
                    None => format!("\\overset{}{}", arg(&mark.to_string()), arg(&body)),
                }
            }
            "bar" => {
                let body = self.arg_of(c, "e");
                if prop(c, "pos") == Some("top") {
                    format!("\\overline{}", arg(&body))
                } else {
                    format!("\\underline{}", arg(&body))
                }
            }
            "groupChr" => self.group_char(c, None),
            "limLow" | "limUpp" => self.limit(c, name == "limUpp"),
            "box" => self.arg_of(c, "e"),
            "borderBox" => {
                let body = self.arg_of(c, "e");
                let hidden = ["hideTop", "hideBot", "hideLeft", "hideRight"].iter().all(|p| on(prop(c, p)));
                let (bltr, tlbr, h) =
                    (on(prop(c, "strikeBLTR")), on(prop(c, "strikeTLBR")), on(prop(c, "strikeH")));
                match (hidden, bltr, tlbr, h) {
                    (true, true, true, _) => format!("\\xcancel{}", arg(&body)),
                    (true, true, false, _) => format!("\\cancel{}", arg(&body)),
                    (true, false, true, _) => format!("\\bcancel{}", arg(&body)),
                    (true, false, false, true) => format!("\\sout{}", arg(&body)),
                    (true, ..) => body,
                    _ => format!("\\boxed{}", arg(&body)),
                }
            }
            "phant" => {
                let body = self.arg_of(c, "e");
                if prop(c, "show").is_some_and(|v| !on(Some(v))) {
                    let zero_wid = on(prop(c, "zeroWid"));
                    let zero_height = on(prop(c, "zeroAsc")) && on(prop(c, "zeroDesc"));
                    let cmd = match (zero_wid, zero_height) {
                        (true, false) => "vphantom",
                        (false, true) => "hphantom",
                        _ => "phantom",
                    };
                    format!("\\{cmd}{}", arg(&body))
                } else {
                    body
                }
            }
            "oMath" | "e" | "num" | "den" | "sub" | "sup" | "deg" | "lim" | "fName" | "sdtContent"
            | "ins" | "moveTo" | "customXml" | "smartTag" | "hyperlink" => self.row(c),
            "sdt" => mchild(c, "sdtContent").map(|s| self.row(s)).unwrap_or_default(),
            "AlternateContent" => {
                let choice = c.children().find(|x| is_m(*x, "Choice") || is_m(*x, "Fallback"));
                choice.map(|x| self.row(x)).unwrap_or_default()
            }
            "Choice" | "Fallback" => self.row(c),
            "oMathPara" => c
                .children()
                .filter(|x| is_m(*x, "oMath"))
                .map(|x| self.row(x))
                .collect::<Vec<_>>()
                .join(" \\\\ "),
            // Word runs inside math: text.
            "del" | "moveFrom" | "bookmarkStart" | "bookmarkEnd" | "proofErr" | "commentRangeStart"
            | "commentRangeEnd" | "permStart" | "permEnd" => String::new(),
            _ => {
                // Unknown: keep whatever text it has.
                let text: String = c.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect();
                if text.trim().is_empty() {
                    String::new()
                } else {
                    format!("\\text{{{}}}", escape_text_mode(&text))
                }
            }
        }
    }

    fn run(&mut self, r: Node) -> String {
        let mut text = String::new();
        for t in r.children().filter(|c| c.is_element()) {
            match t.tag_name().name() {
                "t" => text.push_str(t.text().unwrap_or("")),
                "tab" => text.push('\u{2003}'),
                _ => {}
            }
        }
        let rpr = mchild(r, "rPr");
        let normal =
            rpr.is_some_and(|p| mchild(p, "nor").is_some_and(|n| mval(n).is_none_or(|v| on(Some(v)))));
        let sty = rpr.and_then(|p| mchild(p, "sty")).and_then(mval);
        let scr = rpr.and_then(|p| mchild(p, "scr")).and_then(mval);
        let word_run = r.tag_name().namespace() != Some(M);
        if normal || word_run {
            return self.normal_text(&text);
        }
        let font = match (scr, sty) {
            (Some("double-struck"), _) => Font::Double,
            (Some("script"), _) => Font::Script,
            (Some("fraktur"), _) => Font::Fraktur,
            (Some("sans-serif"), _) => Font::Sans,
            (Some("monospace"), _) => Font::Mono,
            (_, Some("p")) => Font::Roman,
            (_, Some("b")) => Font::Bold,
            (_, Some("bi")) => Font::BoldItalic,
            _ => Font::Plain,
        };
        self.math_text(&text, font)
    }

    /// Text set with `m:nor`: words, a function name or an operator.
    fn normal_text(&mut self, text: &str) -> String {
        let clean: String = text.chars().filter(|c| *c != '\u{200B}').collect();
        if clean.trim().is_empty() {
            return clean.chars().filter_map(symbol).collect();
        }
        if let Some(f) = function_command(&clean) {
            return f;
        }
        if clean.chars().all(|c| !c.is_alphanumeric() && !c.is_whitespace()) {
            return self.math_text(&clean, Font::Plain);
        }
        if clean.chars().all(|c| c.is_ascii_alphanumeric()) {
            if clean.chars().count() == 1 {
                return format!("\\mathrm{{{clean}}}");
            }
            return format!("\\mathrm{{{clean}}}");
        }
        format!("\\text{{{}}}", escape_text_mode(&clean))
    }

    fn math_text(&mut self, text: &str, font: Font) -> String {
        let mut out = String::new();
        let mut styled = String::new();
        let mut styled_font = Font::Plain;
        let flush = |out: &mut String, styled: &mut String, f: Font| {
            if !styled.is_empty() {
                if f == Font::Plain {
                    push(out, styled);
                } else {
                    push(out, &format!("\\{}{{{}}}", f.command(), styled));
                }
                styled.clear();
            }
        };
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            let (f, ch) = match unstyle(c) {
                Some((f, ch)) => (f, ch),
                None => (font, c),
            };
            if ch.is_ascii_alphanumeric() {
                let f = if ch.is_ascii_digit() && matches!(f, Font::Roman | Font::BoldItalic) {
                    Font::Plain
                } else {
                    f
                };
                if f != styled_font {
                    flush(&mut out, &mut styled, styled_font);
                    styled_font = f;
                }
                styled.push(ch);
                continue;
            }
            flush(&mut out, &mut styled, styled_font);
            styled_font = Font::Plain;
            if chars.peek() == Some(&'\u{338}') {
                chars.next();
                push(&mut out, "\\not");
            }
            if c == '&' && self.align {
                out.push('&');
                continue;
            }
            match symbol(ch) {
                Some(s) => {
                    let wrapped = if matches!(font, Font::Bold | Font::BoldItalic)
                        && NAMES.contains_key(&ch)
                        && ch.is_alphabetic()
                    {
                        format!("\\boldsymbol{{{s}}}")
                    } else {
                        s
                    };
                    push(&mut out, &wrapped);
                }
                None if ch == ' ' => out.push(' '),
                None if ch.is_ascii() => out.push(ch),
                None if ch.is_alphabetic() && !is_cjk(ch) => out.push(ch),
                None => push(&mut out, &format!("\\text{{{ch}}}")),
            }
        }
        flush(&mut out, &mut styled, styled_font);
        out
    }

    fn fraction(&mut self, c: Node) -> String {
        let num = self.arg_of(c, "num");
        let den = self.arg_of(c, "den");
        match prop(c, "type") {
            Some("noBar") => format!("{{{} \\atop {}}}", num.trim(), den.trim()),
            Some("lin") => format!("{}/{}", group(&num), group(&den)),
            Some("skw") => format!("{{}}^{}/_{}", arg(&num), arg(&den)),
            _ => format!("\\frac{}{}", arg(&num), arg(&den)),
        }
    }

    fn nary(&mut self, c: Node) -> String {
        let chr = prop(c, "chr").unwrap_or("∫");
        let op = chr.chars().next().map(|ch| symbol(ch).unwrap_or_else(|| format!("\\mathop{{{ch}}}")));
        let mut s = op.unwrap_or_else(|| "\\int".into());
        let integral = chr.starts_with(['∫', '∬', '∭', '∮', '∯', '∰', '⨌']);
        if integral && prop(c, "limLoc") == Some("undOvr") {
            s.push_str("\\limits");
        }
        let sub = self.arg_of(c, "sub");
        let sup = self.arg_of(c, "sup");
        if !on(prop(c, "subHide")) && !sub.trim().is_empty() {
            s.push_str(&format!("_{}", arg(&sub)));
        }
        if !on(prop(c, "supHide")) && !sup.trim().is_empty() {
            s.push_str(&format!("^{}", arg(&sup)));
        }
        let body = self.arg_of(c, "e");
        let body = body.trim();
        if body.is_empty() {
            return s;
        }
        if needs_group(body) { format!("{s}{{{body}}}") } else { format!("{s} {body}") }
    }

    fn delimited(&mut self, c: Node) -> String {
        let attr = |name: &str, default: &'static str| -> String {
            match c.children().find(|p| is_m(*p, "dPr")).and_then(|p| mchild(p, name)) {
                Some(n) => mval(n).unwrap_or("").to_owned(),
                None => default.to_owned(),
            }
        };
        let (open, close, sep) = (attr("begChr", "("), attr("endChr", ")"), attr("sepChr", "|"));
        let parts: Vec<Node> = c.children().filter(|e| is_m(*e, "e")).collect();
        // A lone matrix, binomial or case distinction inside the fence.
        if let [only] = parts.as_slice() {
            let inner: Vec<Node> =
                only.children().filter(|x| x.is_element() && !x.tag_name().name().ends_with("Pr")).collect();
            if let [single] = inner.as_slice() {
                if is_m(*single, "m") || is_m(*single, "eqArr") {
                    let env = match (open.as_str(), close.as_str()) {
                        ("(", ")") => Some("pmatrix"),
                        ("[", "]") => Some("bmatrix"),
                        ("{", "}") => Some("Bmatrix"),
                        ("|", "|") => Some("vmatrix"),
                        ("‖", "‖") | ("∥", "∥") => Some("Vmatrix"),
                        ("{", "") => Some("cases"),
                        _ => None,
                    };
                    if let Some(env) = env {
                        return if is_m(*single, "m") {
                            self.matrix(*single, Some(env))
                        } else {
                            let rows = self.rows_of_eq_array(*single);
                            format!("\\begin{{{env}}}{}\\end{{{env}}}", rows.join(" \\\\ "))
                        };
                    }
                }
                if is_m(*single, "f") && prop(*single, "type") == Some("noBar") && open == "(" && close == ")"
                {
                    let num = self.arg_of(*single, "num");
                    let den = self.arg_of(*single, "den");
                    return format!("\\binom{}{}", arg(&num), arg(&den));
                }
            }
        }
        let mut s = format!("\\left{}", delimiter(&open, true));
        for (i, p) in parts.iter().enumerate() {
            if i > 0 {
                let sep = delimiter(&sep, false);
                push(&mut s, &format!(" \\middle{sep} "));
            }
            let body = self.row(*p);
            let glued = ends_with_control_word(&s) && body.starts_with(|c: char| c.is_ascii_alphabetic());
            if glued || !s.ends_with(' ') && !body.is_empty() {
                s.push(' ');
            }
            s.push_str(body.trim());
        }
        s.push_str(&format!(" \\right{}", delimiter(&close, false)));
        s
    }

    fn cells(&mut self, row: Node) -> Vec<String> {
        row.children().filter(|e| is_m(*e, "e")).map(|e| self.row(e).trim().to_owned()).collect()
    }

    fn matrix(&mut self, m: Node, env: Option<&str>) -> String {
        let mpr = m.children().find(|p| is_m(*p, "mPr"));
        let mut aligns = Vec::new();
        if let Some(mcs) = mpr.and_then(|p| mchild(p, "mcs")) {
            for mc in mcs.children().filter(|x| is_m(*x, "mc")) {
                let pr = mchild(mc, "mcPr");
                let count: usize = pr
                    .and_then(|p| mchild(p, "count"))
                    .and_then(mval)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(1);
                let jc = pr.and_then(|p| mchild(p, "mcJc")).and_then(mval).unwrap_or("center");
                aligns.extend(std::iter::repeat_n(jc.to_owned(), count.min(64)));
            }
        }
        let tight = mpr.and_then(|p| mchild(p, "cGp")).and_then(mval) == Some("0");
        let rows: Vec<Vec<String>> = m.children().filter(|r| is_m(*r, "mr")).map(|r| self.cells(r)).collect();
        let alternating = aligns.len() >= 2
            && aligns.iter().enumerate().all(|(i, a)| a == if i % 2 == 0 { "right" } else { "left" });
        if env.is_none() && tight && alternating {
            // The portable form of `aligned`.
            let lines: Vec<String> = rows
                .iter()
                .map(|r| {
                    r.iter()
                        .map(|c| c.trim_start_matches("\\quad\\quad").trim().to_owned())
                        .collect::<Vec<_>>()
                        .join(" & ")
                })
                .collect();
            return format!("\\begin{{aligned}}{}\\end{{aligned}}", lines.join(" \\\\ "));
        }
        let body: Vec<String> = rows.iter().map(|r| r.join(" & ")).collect();
        let body = body.join(" \\\\ ");
        match env {
            Some(env) => format!("\\begin{{{env}}}{body}\\end{{{env}}}"),
            None if aligns.iter().any(|a| a != "center") => {
                let spec: String = aligns
                    .iter()
                    .map(|a| match a.as_str() {
                        "left" => 'l',
                        "right" => 'r',
                        _ => 'c',
                    })
                    .collect();
                format!("\\begin{{array}}{{{spec}}}{body}\\end{{array}}")
            }
            None => format!("\\begin{{matrix}}{body}\\end{{matrix}}"),
        }
    }

    fn rows_of_eq_array(&mut self, a: Node) -> Vec<String> {
        let old = std::mem::replace(&mut self.align, true);
        let rows = a
            .children()
            .filter(|e| is_m(*e, "e"))
            .map(|e| {
                let row = self.row(e);
                row.replace("\\quad\\quad&", "&").replace("\\quad\\quad &", "&").trim().to_owned()
            })
            .collect();
        self.align = old;
        rows
    }

    fn eq_array(&mut self, a: Node) -> String {
        let rows = self.rows_of_eq_array(a);
        let env = if rows.iter().any(|r| has_alignment(r)) { "aligned" } else { "gathered" };
        format!("\\begin{{{env}}}{}\\end{{{env}}}", rows.join(" \\\\ "))
    }

    fn function(&mut self, c: Node) -> String {
        let name_node = mchild(c, "fName");
        let name = match name_node {
            Some(n) => {
                let elements: Vec<Node> = n.children().filter(|x| x.is_element()).collect();
                if elements.iter().all(|x| is_m(*x, "r")) {
                    let word: String = elements
                        .iter()
                        .flat_map(|r| r.children().filter(|t| is_m(*t, "t")).filter_map(|t| t.text()))
                        .collect();
                    function_command(&word).unwrap_or_else(|| {
                        if word.chars().all(|c| c.is_ascii_alphabetic()) && !word.is_empty() {
                            format!("\\operatorname{{{word}}}")
                        } else {
                            self.row(n)
                        }
                    })
                } else {
                    self.row(n)
                }
            }
            None => String::new(),
        };
        let body = self.arg_of(c, "e");
        let body = body.trim();
        if body.is_empty() {
            return name;
        }
        if body.starts_with(['(', '[']) || body.starts_with("\\left") {
            format!("{name}{body}")
        } else if needs_group(body) || body.chars().count() > 1 && !body.starts_with('\\') {
            format!("{name}{{{body}}}")
        } else {
            let mut s = name;
            push(&mut s, " ");
            s.push_str(body);
            s
        }
    }

    /// `m:groupChr`; `label` puts a second label on an arrow.
    fn group_char(&mut self, c: Node, below: Option<&str>) -> String {
        let chr = prop(c, "chr").unwrap_or("⏟");
        let pos = prop(c, "pos").unwrap_or("bot");
        let body = self.arg_of(c, "e");
        let label = body.replace("\\enspace", "").trim().to_owned();
        if let Some(cmd) = arrow(chr) {
            // The character below the label: the label is above the arrow.
            return match (pos, below) {
                ("top", _) => format!("\\{cmd}[{label}]{{}}"),
                (_, Some(b)) => format!("\\{cmd}[{}]{}", b.trim(), arg(&label)),
                _ => format!("\\{cmd}{}", arg(&label)),
            };
        }
        match chr {
            "⏟" | "︸" => format!("\\underbrace{}", arg(&body)),
            "⏞" | "︷" => format!("\\overbrace{}", arg(&body)),
            "⏝" => format!("\\underparen{}", arg(&body)),
            "⏜" => format!("\\overparen{}", arg(&body)),
            "⎵" => format!("\\underbracket{}", arg(&body)),
            "⎴" => format!("\\overbracket{}", arg(&body)),
            other => {
                let sym = other
                    .chars()
                    .next()
                    .map(|ch| symbol(ch).unwrap_or_else(|| ch.to_string()))
                    .unwrap_or_default();
                if pos == "top" {
                    format!("\\overset{}{}", arg(&sym), arg(&body))
                } else {
                    format!("\\underset{}{}", arg(&sym), arg(&body))
                }
            }
        }
    }

    fn limit(&mut self, c: Node, upper: bool) -> String {
        let lim = self.arg_of(c, "lim");
        let base_node = mchild(c, "e");
        // Unwrap `box` and single-child rows to find what the limit decorates.
        let mut inner = base_node;
        while let Some(n) = inner {
            let kids: Vec<Node> =
                n.children().filter(|x| x.is_element() && !x.tag_name().name().ends_with("Pr")).collect();
            match kids.as_slice() {
                [k] if is_m(*k, "box") || is_m(*k, "e") => inner = mchild(*k, "e"),
                [k] => {
                    inner = Some(*k);
                    break;
                }
                _ => break,
            }
        }
        if let Some(k) = inner {
            if is_m(k, "groupChr") {
                let chr = prop(k, "chr").unwrap_or("⏟");
                if arrow(chr).is_some() && !upper && prop(k, "pos").unwrap_or("bot") == "bot" {
                    return self.group_char(k, Some(&lim));
                }
                let brace = self.group_char(k, None);
                if brace.starts_with("\\underbrace") && !upper || brace.starts_with("\\overbrace") && upper {
                    return format!("{brace}{}{}", if upper { "^" } else { "_" }, arg(&lim));
                }
            }
            // The portable form of a labelled arrow: a long arrow with limits.
            if is_m(k, "limLow") && upper {
                let low_lim = self.arg_of(k, "lim");
                let low_base: String =
                    k.descendants().filter(|d| is_m(*d, "t")).filter_map(|d| d.text()).collect();
                if let Some(cmd) = arrow(low_base.trim()) {
                    return format!("\\{cmd}[{}]{}", low_lim.trim(), arg(&lim));
                }
            }
            if is_m(k, "r") {
                let text: String = k.children().filter(|t| is_m(*t, "t")).filter_map(|t| t.text()).collect();
                if let Some(cmd) =
                    arrow(text.trim()).filter(|_| text.trim().chars().count() > 0 && text.trim() != "=")
                    && text.trim().starts_with(['⟶', '⟵', '⟷', '⟹', '⟸', '⟺', '⟼', '═'])
                {
                    return if upper {
                        format!("\\{cmd}{}", arg(&lim))
                    } else {
                        format!("\\{cmd}[{}]{{}}", lim.trim())
                    };
                }
            }
        }
        let base = base_node.map(|b| self.row(b)).unwrap_or_default();
        let b = base.trim();
        const BIG: [&str; 12] = [
            "sum",
            "prod",
            "coprod",
            "bigcup",
            "bigcap",
            "bigvee",
            "bigwedge",
            "bigoplus",
            "bigotimes",
            "bigodot",
            "biguplus",
            "bigsqcup",
        ];
        let name = b.strip_prefix('\\').unwrap_or("");
        let operator = !name.is_empty()
            && (function_command(name).is_some()
                || name.starts_with("operatorname")
                || BIG.contains(&name)
                || matches!(name, "lim" | "max" | "min" | "sup" | "inf" | "limsup" | "liminf"));
        if operator {
            return format!("{b}{}{}", if upper { "^" } else { "_" }, arg(&lim));
        }
        if upper {
            format!("\\overset{}{}", arg(&lim), arg(b))
        } else {
            format!("\\underset{}{}", arg(&lim), arg(b))
        }
    }
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x2FFFF)
}

/// `&` outside `\&`.
fn has_alignment(s: &str) -> bool {
    let b = s.as_bytes();
    b.iter().enumerate().any(|(i, c)| *c == b'&' && (i == 0 || b[i - 1] != b'\\'))
}

/// Whether a body has a binary operator or relation at brace depth 0.
fn needs_group(s: &str) -> bool {
    let mut depth = 0i32;
    let mut prev = ' ';
    for c in s.chars() {
        match c {
            '{' if prev != '\\' => depth += 1,
            '}' if prev != '\\' => depth -= 1,
            '+' | '-' | '=' | '<' | '>' | ',' if depth == 0 => return true,
            _ => {}
        }
        prev = c;
    }
    depth == 0 && (s.contains("\\pm") || s.contains("\\le") || s.contains("\\ge"))
}

fn script(base: &str, sub: Option<&str>, sup: Option<&str>) -> String {
    let b = base.trim();
    let mut s = if b.is_empty() { "{}".to_owned() } else { group(b) };
    if let Some(sub) = sub.filter(|x| !x.trim().is_empty()) {
        s.push('_');
        s.push_str(&arg(sub));
    }
    if let Some(sup) = sup.filter(|x| !x.trim().is_empty()) {
        let t = sup.trim();
        if t.chars().all(|c| c == '\'') && sub.is_none() {
            s.push_str(t);
        } else {
            s.push('^');
            s.push_str(&arg(sup));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tex(xml: &str) -> String {
        let doc = format!(r#"<m:oMath xmlns:m="{M}" xmlns:w="w">{xml}</m:oMath>"#);
        let d = roxmltree::Document::parse(&doc).unwrap();
        omml_to_tex(d.root_element()).unwrap_or_default()
    }

    #[test]
    fn basics() {
        assert_eq!(
            tex("<m:sSup><m:e><m:r><m:t>x</m:t></m:r></m:e><m:sup><m:r><m:t>2</m:t></m:r></m:sup></m:sSup>"),
            "x^{2}"
        );
        assert_eq!(
            tex("<m:f><m:num><m:r><m:t>a</m:t></m:r></m:num><m:den><m:r><m:t>b</m:t></m:r></m:den></m:f>"),
            "\\frac{a}{b}"
        );
        assert_eq!(tex("<m:r><m:t>α≤β</m:t></m:r>"), "\\alpha\\le\\beta");
        assert_eq!(tex("<m:r><m:t>𝔸ℝx</m:t></m:r>"), "\\mathbb{AR}x");
        assert_eq!(tex("<m:r><m:rPr><m:nor/></m:rPr><m:t>速度 v</m:t></m:r>"), "\\text{速度 v}");
        assert_eq!(
            tex(
                "<m:d><m:e><m:m><m:mr><m:e><m:r><m:t>1</m:t></m:r></m:e><m:e><m:r><m:t>0</m:t></m:r></m:e></m:mr></m:m></m:e></m:d>"
            ),
            "\\begin{pmatrix}1 & 0\\end{pmatrix}"
        );
        assert_eq!(
            tex(
                "<m:func><m:fName><m:r><m:rPr><m:nor/></m:rPr><m:t>sin</m:t></m:r></m:fName><m:e><m:r><m:t>x</m:t></m:r></m:e></m:func>"
            ),
            "\\sin x"
        );
        assert_eq!(
            tex(
                "<m:nary><m:naryPr><m:chr m:val=\"∑\"/></m:naryPr><m:sub><m:r><m:t>i=1</m:t></m:r></m:sub><m:sup><m:r><m:t>n</m:t></m:r></m:sup><m:e><m:r><m:t>a</m:t></m:r></m:e></m:nary>"
            ),
            "\\sum_{i=1}^{n} a"
        );
        assert_eq!(tex("<m:r><m:t>a≠\u{200B}b</m:t></m:r>"), "a\\ne b");
    }
}
