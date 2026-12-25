//! js-sequence-diagrams (Typora's `sequence` blocks) to Mermaid.
//!
//! ```text
//! Title: Greeting
//! participant Alice as A
//! A->Bob: Hello
//! Note right of Bob: thinks
//! Bob-->>A: Hi
//! ```

use std::fmt::Write;

use super::label;

pub(super) fn to_mermaid(source: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut title = None;
    let mut actors = Actors::default();
    let mut body = String::new();

    for (n, line) in source.lines().enumerate() {
        let line = line.trim();
        let fail = || format!("line {}: {line:?} is not understood", n + 1);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = keyword(line, "title") {
            title = Some(rest.trim_start_matches(':').trim());
        } else if let Some(rest) = keyword(line, "participant") {
            let (name, alias) = split_alias(rest);
            actors.declare(alias.unwrap_or(name), name);
        } else if let Some(rest) = keyword(line, "note") {
            let (place, text) = rest.split_once(':').ok_or_else(fail)?;
            let place = place.trim();
            let (side, who) = ["left of", "right of", "over"]
                .iter()
                .find_map(|side| Some((*side, keyword(place, side)?)))
                .ok_or_else(fail)?;
            let ids: Vec<String> = who.split(',').map(|name| actors.id(unquote(name))).collect();
            let _ = writeln!(body, "  Note {side} {}: {}", ids.join(","), label(text));
        } else {
            let (from, arrow, rest) = split_arrow(line).ok_or_else(fail)?;
            let (to, text) = rest.split_once(':').unwrap_or((rest, ""));
            if from.trim().is_empty() || to.trim().is_empty() {
                return Err(fail());
            }
            let (from, to) = (actors.id(unquote(from)), actors.id(unquote(to)));
            let _ = writeln!(body, "  {from}{arrow}{to}: {}", label(text));
        }
    }
    if actors.0.is_empty() {
        return Err("no participants found".into());
    }

    if let Some(title) = title {
        let _ = write!(out, "---\ntitle: \"{}\"\n---\n", title.replace(['"', '\\'], "'"));
    }
    out.push_str("sequenceDiagram\n");
    for (i, (_, shown)) in actors.0.iter().enumerate() {
        let _ = writeln!(out, "  participant p{i} as {}", label(shown));
    }
    out.push_str(&body);
    Ok(out)
}

/// Participants in order of appearance: the name used in the source and the one shown.
#[derive(Default)]
struct Actors(Vec<(String, String)>);

impl Actors {
    fn declare(&mut self, name: &str, shown: &str) -> usize {
        self.0.iter().position(|(n, _)| n == name).unwrap_or_else(|| {
            self.0.push((name.to_owned(), shown.to_owned()));
            self.0.len() - 1
        })
    }

    /// Names may contain spaces or be keywords, so participants are numbered.
    fn id(&mut self, name: &str) -> String {
        format!("p{}", self.declare(name, name))
    }
}

/// The rest of the line if it starts with the word, whatever its case.
fn keyword<'a>(line: &'a str, word: &str) -> Option<&'a str> {
    let head = line.get(..word.len())?;
    let rest = &line[word.len()..];
    (head.eq_ignore_ascii_case(word) && rest.starts_with([' ', '\t', ':'])).then(|| rest.trim_start())
}

/// `Long name as L`
fn split_alias(rest: &str) -> (&str, Option<&str>) {
    match rest.rsplit_once(" as ") {
        Some((name, alias)) => (unquote(name), Some(unquote(alias))),
        None => (unquote(rest), None),
    }
}

fn unquote(name: &str) -> &str {
    name.trim().trim_matches('"').trim()
}

/// Splits at the first arrow outside quotes; solid or dashed, filled or open head.
fn split_arrow(line: &str) -> Option<(&str, &'static str, &str)> {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ':' if !quoted => return None,
            '-' if !quoted => {
                // Mermaid calls the filled head `>>` and the open one `)`.
                for (theirs, ours) in [("-->>", "--)"), ("->>", "-)"), ("-->", "-->>"), ("->", "->>")] {
                    if let Some(rest) = line[i..].strip_prefix(theirs) {
                        return Some((&line[..i], ours, rest));
                    }
                }
                for (theirs, ours) in [("--", "-->"), ("-", "->")] {
                    if let Some(rest) = line[i..].strip_prefix(theirs) {
                        let ends_name = i > 0 && rest.contains(':') && !rest.contains("->");
                        if ends_name {
                            return Some((&line[..i], ours, rest));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_elements() {
        let m = to_mermaid(
            "Title: 问候\nparticipant 小明 as M\nM->\"李 华\": 你好; hi\nNote right of 李 华: 思考\\n片刻\n\
             李 华-->>M: 好\nnote over M,李 华: 同时\n李 华->>M: a\nM-->M: b\n",
        )
        .unwrap();
        assert_eq!(
            m,
            "---\ntitle: \"问候\"\n---\nsequenceDiagram\n  participant p0 as 小明\n  participant p1 as 李 华\n  \
             p0->>p1: 你好#59; hi\n  Note right of p1: 思考<br/>片刻\n  p1--)p0: 好\n  Note over p0,p1: 同时\n  \
             p1-)p0: a\n  p0-->>p0: b\n"
        );
    }

    #[test]
    fn mistakes_name_the_line() {
        assert!(to_mermaid("A->B: x\nwhat\n").unwrap_err().starts_with("line 2:"));
        assert!(to_mermaid("Note beside A: x\n").is_err());
        assert!(to_mermaid("").is_err());
    }
}
