//! The everyday part of mhchem's `\ce{…}`, translated to ordinary LaTeX.

/// `H2SO4`, `SO4^2-`, `^{14}_{6}C`, `2 H2 + O2 ->[\Delta] 2 H2O`, `CaCO3 v` …
pub fn to_latex(src: &str) -> String {
    let c: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len() * 4);
    let mut i = 0;
    // Whether a digit now would be a count (subscript) rather than a coefficient.
    let mut after_atom = false;
    let starts = |i: usize, s: &str| s.chars().enumerate().all(|(k, ch)| c.get(i + k) == Some(&ch));
    while i < c.len() {
        let arrow = [
            ("<=>", "xrightleftharpoons"),
            ("<->", "xleftrightarrow"),
            ("->", "xrightarrow"),
            ("<-", "xleftarrow"),
        ]
        .into_iter()
        .find(|(s, _)| starts(i, s));
        if let Some((s, name)) = arrow {
            i += s.len();
            let mut labels = Vec::new();
            while labels.len() < 2 && c.get(i) == Some(&'[') {
                let end = balanced(&c, i, '[', ']');
                labels.push(c[i + 1..end].iter().collect::<String>());
                i = end + 1;
            }
            let label = |s: Option<&String>| match s {
                Some(s) if s.starts_with('$') || s.starts_with('\\') => s.trim_matches('$').to_owned(),
                Some(s) => to_latex(s),
                None => String::new(),
            };
            out.push_str(&format!("\\{name}"));
            if labels.len() == 2 {
                out.push_str(&format!("[{}]", label(labels.get(1))));
            }
            out.push_str(&format!("{{{}}}", label(labels.first())));
            after_atom = false;
            continue;
        }
        match c[i] {
            '$' => {
                let end = (i + 1..c.len()).find(|&k| c[k] == '$').unwrap_or(c.len());
                out.extend(&c[i + 1..end]);
                i = end + 1;
                continue;
            }
            '\\' => {
                // Leave LaTeX commands and their arguments alone.
                out.push('\\');
                i += 1;
                if i < c.len() && !c[i].is_ascii_alphabetic() {
                    out.push(c[i]);
                    i += 1;
                }
                while i < c.len() && c[i].is_ascii_alphabetic() {
                    out.push(c[i]);
                    i += 1;
                }
                while c.get(i) == Some(&'{') {
                    let end = balanced(&c, i, '{', '}');
                    out.extend(&c[i..end]);
                    out.push('}');
                    i = end + 1;
                }
                out.push(' ');
                continue;
            }
            m @ ('^' | '_') => {
                let alone = |k: usize| c.get(k).is_none_or(|c| c.is_whitespace());
                if m == '^' && alone(i + 1) {
                    out.push_str("\\uparrow ");
                    i += 1;
                    continue;
                }
                if !after_atom {
                    out.push_str("{}");
                }
                out.push(m);
                i += 1;
                let content: String = if c.get(i) == Some(&'{') {
                    let end = balanced(&c, i, '{', '}');
                    let s = c[i + 1..end].iter().collect();
                    i = end + 1;
                    s
                } else {
                    let start = i;
                    while i < c.len() && (c[i].is_ascii_digit() || matches!(c[i], '+' | '-')) {
                        i += 1;
                    }
                    if i == start && i < c.len() {
                        i += 1;
                    }
                    c[start..i].iter().collect()
                };
                out.push_str(&format!("{{\\text{{{}}}}}", content.replace('-', "−")));
                continue;
            }
            d if d.is_ascii_digit() => {
                let start = i;
                while i < c.len() && (c[i].is_ascii_digit() || (!after_atom && matches!(c[i], '.' | '/'))) {
                    i += 1;
                }
                let n: String = c[start..i].iter().collect();
                if after_atom {
                    out.push_str(&format!("_{{{n}}}"));
                } else {
                    out.push_str(&format!("{n}\\,"));
                }
                continue;
            }
            s @ ('+' | '-') => {
                let spaced = i == 0 || c[i - 1].is_whitespace();
                let at_end = c.get(i + 1).is_none_or(|c| c.is_whitespace() || matches!(c, ')' | ']'));
                if after_atom && !spaced && at_end {
                    out.push_str(&format!("^{{{s}}}"));
                } else if s == '-' && after_atom {
                    out.push_str("\\text{–}");
                } else {
                    out.push(s);
                    after_atom = false;
                }
            }
            '=' => out.push_str("\\text{=}"),
            '#' => out.push('≡'),
            '.' | '*' => {
                out.push_str("\\cdot ");
                after_atom = false;
            }
            'v' if c.get(i + 1).is_none_or(|c| c.is_whitespace()) && (i == 0 || c[i - 1].is_whitespace()) => {
                out.push_str("\\downarrow ");
            }
            l if l.is_alphabetic() => {
                let start = i;
                while i < c.len() && c[i].is_alphabetic() {
                    i += 1;
                }
                let name: String = c[start..i].iter().collect();
                out.push_str(&format!("\\text{{{name}}}"));
                after_atom = true;
                continue;
            }
            s if s.is_whitespace() => {
                out.push(' ');
                after_atom = false;
            }
            b @ ('(' | '[') => {
                out.push(b);
                after_atom = false;
            }
            b @ (')' | ']') => {
                out.push(b);
                after_atom = true;
            }
            '{' | '}' => {}
            other => out.push(other),
        }
        i += 1;
    }
    out
}

/// Index of the bracket closing the one at `open`, or the length if there is none.
fn balanced(c: &[char], open: usize, left: char, right: char) -> usize {
    let mut depth = 0usize;
    for (i, &ch) in c.iter().enumerate().skip(open) {
        if ch == left {
            depth += 1;
        } else if ch == right {
            depth -= 1;
            if depth == 0 {
                return i;
            }
        }
    }
    c.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulas_and_reactions() {
        assert_eq!(to_latex("H2O"), "\\text{H}_{2}\\text{O}");
        assert_eq!(to_latex("SO4^2-"), "\\text{SO}_{4}^{\\text{2−}}");
        assert_eq!(to_latex("Na+"), "\\text{Na}^{+}");
        assert!(to_latex("2H2 + O2 -> 2H2O").contains("\\xrightarrow{}"));
        assert!(to_latex("A ->[x][y] B").contains("\\xrightarrow[\\text{y}]{\\text{x}}"));
        for s in ["->[", "^", "_{", "\\", "$x", "{", "^{"] {
            to_latex(s);
        }
    }
}
