//! LaTeX command names and the characters they stand for.

use std::collections::HashMap;
use std::sync::LazyLock;

/// TeX's atom classes, as far as they matter for finding operands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Ord,
    Op,
    Rel,
    Open,
    Close,
    Punct,
}

#[rustfmt::skip]
const ORD: &str = "alpha α beta β gamma γ delta δ epsilon ϵ varepsilon ε zeta ζ eta η theta θ \
    vartheta ϑ iota ι kappa κ varkappa ϰ lambda λ mu μ nu ν xi ξ omicron ο pi π varpi ϖ rho ρ \
    varrho ϱ sigma σ varsigma ς tau τ upsilon υ phi ϕ varphi φ chi χ psi ψ omega ω digamma ϝ \
    Gamma Γ Delta Δ Theta Θ Lambda Λ Xi Ξ Pi Π Sigma Σ Upsilon Υ Phi Φ Psi Ψ Omega Ω \
    Alpha Α Beta Β Epsilon Ε Zeta Ζ Eta Η Iota Ι Kappa Κ Mu Μ Nu Ν Omicron Ο Rho Ρ Tau Τ Chi Χ \
    varGamma Γ varDelta Δ varTheta Θ varLambda Λ varXi Ξ varPi Π varSigma Σ varPhi Φ varPsi Ψ varOmega Ω \
    infty ∞ partial ∂ nabla ∇ hbar ℏ hslash ℏ ell ℓ wp ℘ Re ℜ Im ℑ aleph ℵ beth ℶ gimel ℷ daleth ℸ \
    imath ı jmath ȷ forall ∀ exists ∃ nexists ∄ neg ¬ lnot ¬ emptyset ∅ varnothing ∅ top ⊤ bot ⊥ \
    angle ∠ measuredangle ∡ sphericalangle ∢ triangle △ square □ Box □ blacksquare ■ Diamond ◇ lozenge ◊ \
    blacklozenge ⧫ bigstar ★ clubsuit ♣ diamondsuit ♢ heartsuit ♡ spadesuit ♠ flat ♭ natural ♮ sharp ♯ \
    checkmark ✓ maltese ✠ dag † dagger † ddag ‡ ddagger ‡ S § P ¶ copyright © circledR ® pounds £ \
    yen ¥ euro € degree ° prime ′ backprime ‵ eth ð mho ℧ Finv Ⅎ Bbbk 𝕜 complement ∁ \
    dots … ldots … cdots ⋯ vdots ⋮ ddots ⋱ iddots ⋰ adots ⋰ dotsc … dotsb ⋯ dotsm ⋯ dotsi ⋯ dotso … \
    mathellipsis … textellipsis … | ‖ Vert ‖ vert | backslash \\ surd √ diagup ╱ diagdown ╲ \
    blacktriangle ▲ blacktriangledown ▼ triangledown ▽ bigcirc ◯ qed ∎ N ℕ Z ℤ Q ℚ R ℝ C ℂ \
    AA Å aa å o ø O Ø ae æ AE Æ oe œ OE Œ ss ß lq ‘ rq ’ % % # # $ $ & & _ _ colon :";

#[rustfmt::skip]
const OP: &str = "pm ± mp ∓ times × div ÷ cdot ⋅ ast ∗ star ⋆ circ ∘ bullet ∙ oplus ⊕ ominus ⊖ \
    otimes ⊗ oslash ⊘ odot ⊙ cap ∩ cup ∪ uplus ⊎ sqcap ⊓ sqcup ⊔ vee ∨ lor ∨ wedge ∧ land ∧ \
    setminus ∖ smallsetminus ∖ wr ≀ amalg ⨿ diamond ⋄ triangleleft ◁ triangleright ▷ \
    bigtriangleup △ bigtriangledown ▽ lhd ⊲ rhd ⊳ unlhd ⊴ unrhd ⊵ dotplus ∔ divideontimes ⋇ \
    ltimes ⋉ rtimes ⋊ leftthreetimes ⋋ rightthreetimes ⋌ curlywedge ⋏ curlyvee ⋎ veebar ⊻ barwedge ⊼ \
    doublebarwedge ⩞ circledast ⊛ circledcirc ⊚ circleddash ⊝ centerdot ⋅ intercal ⊺ Cap ⋒ Cup ⋓ \
    boxplus ⊞ boxminus ⊟ boxtimes ⊠ boxdot ⊡ gtrdot ⋗ lessdot ⋖ And &";

#[rustfmt::skip]
const REL: &str = "le ≤ leq ≤ ge ≥ geq ≥ ne ≠ neq ≠ ll ≪ gg ≫ lll ⋘ ggg ⋙ equiv ≡ sim ∼ simeq ≃ \
    approx ≈ approxeq ≊ cong ≅ asymp ≍ doteq ≐ Doteq ≑ doteqdot ≑ propto ∝ varpropto ∝ prec ≺ succ ≻ \
    preceq ⪯ succeq ⪰ preccurlyeq ≼ succcurlyeq ≽ precsim ≾ succsim ≿ precapprox ⪷ succapprox ⪸ \
    leqslant ⩽ geqslant ⩾ leqq ≦ geqq ≧ lesssim ≲ gtrsim ≳ lessapprox ⪅ gtrapprox ⪆ lessgtr ≶ gtrless ≷ \
    lesseqgtr ⋚ gtreqless ⋛ eqslantless ⪕ eqslantgtr ⪖ in ∈ notin ∉ ni ∋ owns ∋ notni ∌ subset ⊂ supset ⊃ \
    subseteq ⊆ supseteq ⊇ nsubseteq ⊈ nsupseteq ⊉ subsetneq ⊊ supsetneq ⊋ varsubsetneq ⊊ varsupsetneq ⊋ \
    subseteqq ⫅ supseteqq ⫆ Subset ⋐ Supset ⋑ sqsubset ⊏ sqsupset ⊐ sqsubseteq ⊑ sqsupseteq ⊒ \
    mid ∣ nmid ∤ parallel ∥ nparallel ∦ perp ⊥ vdash ⊢ dashv ⊣ models ⊨ vDash ⊨ Vdash ⊩ Vvdash ⊪ \
    nvdash ⊬ nvDash ⊭ nVdash ⊮ bowtie ⋈ Join ⋈ smile ⌣ frown ⌢ between ≬ pitchfork ⋔ therefore ∴ because ∵ \
    coloneqq ≔ eqqcolon ≕ coloneq ≔ triangleq ≜ circeq ≗ bumpeq ≏ Bumpeq ≎ eqcirc ≖ backsim ∽ backsimeq ⋍ \
    trianglelefteq ⊴ trianglerighteq ⊵ vartriangleleft ⊲ vartriangleright ⊳ blacktriangleleft ◀ \
    blacktriangleright ▶ ntriangleleft ⋪ ntriangleright ⋫ ntrianglelefteq ⋬ ntrianglerighteq ⋭ \
    nless ≮ ngtr ≯ nleq ≰ ngeq ≱ nleqslant ≰ ngeqslant ≱ lneq ⪇ gneq ⪈ lneqq ≨ gneqq ≩ lnsim ⋦ gnsim ⋧ \
    nprec ⊀ nsucc ⊁ npreceq ⋠ nsucceq ⋡ precnsim ⋨ succnsim ⋩ nsim ≁ ncong ≇ napprox ≉ nequiv ≢ \
    to → rightarrow → leftarrow ← gets ← leftrightarrow ↔ Rightarrow ⇒ Leftarrow ⇐ Leftrightarrow ⇔ \
    implies ⟹ impliedby ⟸ iff ⟺ longrightarrow ⟶ longleftarrow ⟵ longleftrightarrow ⟷ Longrightarrow ⟹ \
    Longleftarrow ⟸ Longleftrightarrow ⟺ mapsto ↦ longmapsto ⟼ hookrightarrow ↪ hookleftarrow ↩ \
    uparrow ↑ downarrow ↓ updownarrow ↕ Uparrow ⇑ Downarrow ⇓ Updownarrow ⇕ nearrow ↗ searrow ↘ swarrow ↙ \
    nwarrow ↖ rightharpoonup ⇀ rightharpoondown ⇁ leftharpoonup ↼ leftharpoondown ↽ rightleftharpoons ⇌ \
    leftrightharpoons ⇋ rightleftarrows ⇄ leftrightarrows ⇆ rightrightarrows ⇉ leftleftarrows ⇇ \
    upuparrows ⇈ downdownarrows ⇊ upharpoonright ↾ upharpoonleft ↿ downharpoonright ⇂ downharpoonleft ⇃ \
    restriction ↾ rightsquigarrow ⇝ leadsto ⇝ leftrightsquigarrow ↭ twoheadrightarrow ↠ twoheadleftarrow ↞ \
    rightarrowtail ↣ leftarrowtail ↢ dashrightarrow ⇢ dashleftarrow ⇠ curvearrowright ↷ curvearrowleft ↶ \
    circlearrowright ↻ circlearrowleft ↺ looparrowright ↬ looparrowleft ↫ Lsh ↰ Rsh ↱ multimap ⊸ \
    nrightarrow ↛ nleftarrow ↚ nleftrightarrow ↮ nRightarrow ⇏ nLeftarrow ⇍ nLeftrightarrow ⇎ \
    Rrightarrow ⇛ Lleftarrow ⇚ ratio ∶ vcentcolon ∶";

const OPEN: &str = "{ { lbrace { lbrack [ langle ⟨ lfloor ⌊ lceil ⌈ lvert | lVert ‖ ulcorner ⌜ llcorner ⌞ \
    lgroup ⟮ lmoustache ⎰ llbracket ⟦";
const CLOSE: &str = "} } rbrace } rbrack ] rangle ⟩ rfloor ⌋ rceil ⌉ rvert | rVert ‖ urcorner ⌝ lrcorner ⌟ \
    rgroup ⟯ rmoustache ⎱ rrbracket ⟧";

static SYMBOLS: LazyLock<HashMap<&'static str, (&'static str, Class)>> = LazyLock::new(|| {
    let mut map = HashMap::with_capacity(640);
    for (list, class) in
        [(ORD, Class::Ord), (OP, Class::Op), (REL, Class::Rel), (OPEN, Class::Open), (CLOSE, Class::Close)]
    {
        let mut words = list.split_whitespace();
        while let (Some(name), Some(symbol)) = (words.next(), words.next()) {
            map.insert(name, (symbol, class));
        }
    }
    map
});

pub fn symbol(name: &str) -> Option<(&'static str, Class)> {
    SYMBOLS.get(name).copied()
}

/// Large operators: the character and whether limits go above and below.
pub fn big_operator(name: &str) -> Option<(&'static str, bool)> {
    Some(match name {
        "sum" => ("∑", true),
        "prod" => ("∏", true),
        "coprod" => ("∐", true),
        "bigcup" => ("⋃", true),
        "bigcap" => ("⋂", true),
        "bigvee" => ("⋁", true),
        "bigwedge" => ("⋀", true),
        "bigoplus" => ("⨁", true),
        "bigotimes" => ("⨂", true),
        "bigodot" => ("⨀", true),
        "biguplus" => ("⨄", true),
        "bigsqcup" => ("⨆", true),
        "int" | "smallint" => ("∫", false),
        "iint" => ("∬", false),
        "iiint" => ("∭", false),
        "iiiint" => ("⨌", false),
        "oint" => ("∮", false),
        "oiint" => ("∯", false),
        "oiiint" => ("∰", false),
        _ => return None,
    })
}

/// Named functions: the printed name and whether subscripts go below.
pub fn function(name: &str) -> Option<(&'static str, bool)> {
    #[rustfmt::skip]
    const PLAIN: &[&str] = &[
        "sin", "cos", "tan", "cot", "sec", "csc", "sinh", "cosh", "tanh", "coth", "arcsin", "arccos",
        "arctan", "arg", "ln", "log", "lg", "exp", "dim", "ker", "deg", "hom",
    ];
    if let Some(n) = PLAIN.iter().find(|n| **n == name) {
        return Some((n, false));
    }
    Some(match name {
        "lim" => ("lim", true),
        "max" => ("max", true),
        "min" => ("min", true),
        "sup" => ("sup", true),
        "inf" => ("inf", true),
        "limsup" | "varlimsup" => ("lim sup", true),
        "liminf" | "varliminf" => ("lim inf", true),
        "injlim" | "varinjlim" => ("inj lim", true),
        "projlim" | "varprojlim" => ("proj lim", true),
        "gcd" => ("gcd", true),
        "det" => ("det", true),
        "Pr" => ("Pr", true),
        "argmax" => ("arg max", true),
        "argmin" => ("arg min", true),
        _ => return None,
    })
}

/// Combining character for `m:acc`.
pub fn accent(name: &str) -> Option<char> {
    Some(match name {
        "hat" | "widehat" => '\u{302}',
        "bar" => '\u{305}',
        "tilde" | "widetilde" => '\u{303}',
        "vec" | "overrightarrow" => '\u{20D7}',
        "overleftarrow" => '\u{20D6}',
        "overleftrightarrow" => '\u{20E1}',
        "dot" => '\u{307}',
        "ddot" => '\u{308}',
        "dddot" => '\u{20DB}',
        "ddddot" => '\u{20DC}',
        "check" | "widecheck" => '\u{30C}',
        "breve" => '\u{306}',
        "acute" => '\u{301}',
        "grave" => '\u{300}',
        "mathring" => '\u{30A}',
        _ => return None,
    })
}

/// Arrow of `\xrightarrow` and relatives.
pub fn extensible_arrow(name: &str) -> Option<&'static str> {
    Some(match name {
        "xrightarrow" | "xlongrightarrow" => "→",
        "xleftarrow" => "←",
        "xleftrightarrow" => "↔",
        "xRightarrow" => "⇒",
        "xLeftarrow" => "⇐",
        "xLeftrightarrow" => "⇔",
        "xmapsto" => "↦",
        "xhookrightarrow" => "↪",
        "xhookleftarrow" => "↩",
        "xrightharpoonup" => "⇀",
        "xrightharpoondown" => "⇁",
        "xleftharpoonup" => "↼",
        "xleftharpoondown" => "↽",
        "xrightleftharpoons" => "⇌",
        "xleftrightharpoons" => "⇋",
        "xtwoheadrightarrow" => "↠",
        "xlongequal" => "=",
        _ => return None,
    })
}

/// Horizontal space as a Unicode space; empty for negative space.
pub fn space(name: &str) -> Option<&'static str> {
    Some(match name {
        "," | "thinspace" => "\u{2009}",
        ":" | ">" | "medspace" => "\u{205F}",
        ";" | "thickspace" => "\u{2004}",
        " " | "space" | "nobreakspace" => "\u{A0}",
        "enspace" | "enskip" => "\u{2002}",
        "quad" => "\u{2003}",
        "qquad" => "\u{2003}\u{2003}",
        "!" | "negthinspace" | "negmedspace" | "negthickspace" => "",
        _ => return None,
    })
}

/// The precomposed character for `\not` followed by `symbol`.
pub fn negated(symbol: &str) -> Option<&'static str> {
    #[rustfmt::skip]
    const PAIRS: &[(&str, &str)] = &[
        ("=", "≠"), ("∈", "∉"), ("∋", "∌"), ("<", "≮"), (">", "≯"), ("≤", "≰"), ("≥", "≱"), ("∃", "∄"),
        ("≡", "≢"), ("∼", "≁"), ("≃", "≄"), ("≈", "≉"), ("≅", "≇"), ("⊂", "⊄"), ("⊃", "⊅"), ("⊆", "⊈"),
        ("⊇", "⊉"), ("∣", "∤"), ("∥", "∦"), ("≺", "⊀"), ("≻", "⊁"), ("⊢", "⊬"), ("⊨", "⊭"), ("→", "↛"),
        ("←", "↚"), ("↔", "↮"), ("⇒", "⇏"), ("⇐", "⇍"), ("⇔", "⇎"), ("⊲", "⋪"), ("⊳", "⋫"),
    ];
    PAIRS.iter().find(|(s, _)| *s == symbol).map(|(_, n)| *n)
}

/// Font of a math alphabet command.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Font {
    #[default]
    Normal,
    Roman,
    Bold,
    BoldItalic,
    Sans,
    Mono,
    DoubleStruck,
    Script,
    Fraktur,
}

pub fn alphabet(name: &str) -> Option<Font> {
    Some(match name {
        "mathrm" | "rm" | "mathup" | "textup" => Font::Roman,
        "mathnormal" | "mathit" | "it" => Font::Normal,
        "mathbf" | "bf" | "mathbfup" => Font::Bold,
        "boldsymbol" | "bm" | "pmb" | "mathbfit" | "symbf" => Font::BoldItalic,
        "mathsf" | "sf" => Font::Sans,
        "mathtt" | "tt" => Font::Mono,
        "mathbb" | "Bbb" | "mathds" | "mathbbm" => Font::DoubleStruck,
        "mathcal" | "cal" | "mathscr" | "scr" => Font::Script,
        "mathfrak" | "frak" => Font::Fraktur,
        _ => return None,
    })
}

/// Mathematical alphanumeric symbol for a letter or digit, if the font has one.
pub fn styled_letter(c: char, font: Font) -> Option<char> {
    // Letters that were in Unicode before the block at U+1D400 was added.
    let hole = match (font, c) {
        (Font::DoubleStruck, 'C') => 'ℂ',
        (Font::DoubleStruck, 'H') => 'ℍ',
        (Font::DoubleStruck, 'N') => 'ℕ',
        (Font::DoubleStruck, 'P') => 'ℙ',
        (Font::DoubleStruck, 'Q') => 'ℚ',
        (Font::DoubleStruck, 'R') => 'ℝ',
        (Font::DoubleStruck, 'Z') => 'ℤ',
        (Font::Script, 'B') => 'ℬ',
        (Font::Script, 'E') => 'ℰ',
        (Font::Script, 'F') => 'ℱ',
        (Font::Script, 'H') => 'ℋ',
        (Font::Script, 'I') => 'ℐ',
        (Font::Script, 'L') => 'ℒ',
        (Font::Script, 'M') => 'ℳ',
        (Font::Script, 'R') => 'ℛ',
        (Font::Script, 'e') => 'ℯ',
        (Font::Script, 'g') => 'ℊ',
        (Font::Script, 'o') => 'ℴ',
        (Font::Fraktur, 'C') => 'ℭ',
        (Font::Fraktur, 'H') => 'ℌ',
        (Font::Fraktur, 'I') => 'ℑ',
        (Font::Fraktur, 'R') => 'ℜ',
        (Font::Fraktur, 'Z') => 'ℨ',
        _ => '\0',
    };
    if hole != '\0' {
        return Some(hole);
    }
    let (letters, digits) = match font {
        Font::DoubleStruck => (0x1D538, Some(0x1D7D8)),
        Font::Script => (0x1D49C, None),
        Font::Fraktur => (0x1D504, None),
        Font::Sans => (0x1D5A0, Some(0x1D7E2)),
        Font::Mono => (0x1D670, Some(0x1D7F6)),
        _ => return None,
    };
    let code = match c {
        'A'..='Z' => letters + (c as u32 - 'A' as u32),
        'a'..='z' => letters + 26 + (c as u32 - 'a' as u32),
        '0'..='9' => digits? + (c as u32 - '0' as u32),
        _ => return None,
    };
    char::from_u32(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_pairs() {
        for list in [ORD, OP, REL, OPEN, CLOSE] {
            assert_eq!(list.split_whitespace().count() % 2, 0, "{list}");
            for pair in list.split_whitespace().collect::<Vec<_>>().chunks(2) {
                assert_eq!(pair[1].chars().count(), 1, "{pair:?}");
            }
        }
        assert_eq!(symbol("varOmega"), Some(("Ω", Class::Ord)));
        assert_eq!(symbol("Vert"), Some(("‖", Class::Ord)));
        assert_eq!(symbol("vcentcolon"), Some(("∶", Class::Rel)));
    }

    #[test]
    fn alphabets_respect_the_bmp_holes() {
        assert_eq!(styled_letter('R', Font::DoubleStruck), Some('ℝ'));
        assert_eq!(styled_letter('A', Font::DoubleStruck), Some('𝔸'));
        assert_eq!(styled_letter('L', Font::Script), Some('ℒ'));
        assert_eq!(styled_letter('A', Font::Script), Some('𝒜'));
        assert_eq!(styled_letter('g', Font::Fraktur), Some('𝔤'));
        assert_eq!(styled_letter('1', Font::DoubleStruck), Some('𝟙'));
        assert_eq!(styled_letter('α', Font::Script), None);
    }
}
