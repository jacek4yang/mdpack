//! flowchart.js (Typora's `flow` blocks) to Mermaid.
//!
//! ```text
//! st=>start: Start:>https://example.com
//! cond=>condition: OK?
//! st->cond
//! cond(yes, right)->e
//! cond(no)->st
//! ```

use std::collections::HashMap;
use std::fmt::Write;

use super::label;

#[derive(Debug, PartialEq)]
struct Node<'a> {
    kind: &'a str,
    text: &'a str,
    link: Option<&'a str>,
}

pub(super) fn to_mermaid(source: &str) -> Result<String, String> {
    let mut names: Vec<&str> = Vec::new();
    let mut nodes: HashMap<&str, Node<'_>> = HashMap::new();
    let mut edges = String::new();
    let mut right = 0;
    let mut below = 0;

    for (n, line) in source.lines().enumerate() {
        let line = line.trim();
        let fail = |what: &str| format!("line {}: {what}", n + 1);
        // `a@>b({...})` only styles an existing edge.
        if line.is_empty() || line.starts_with("//") || line.contains("@>") {
            continue;
        }
        if let Some((name, rest)) = line.split_once("=>") {
            let name = name.trim();
            let (kind, text) = rest.split_once(':').unwrap_or((rest, name));
            let (text, link) = split_link(text);
            // `text|state` picks a style.
            let text = text.rsplit_once('|').map_or(text, |(t, state)| {
                if state.trim().chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                    t
                } else {
                    text
                }
            });
            let node = Node { kind: kind.trim(), text: text.trim(), link };
            if name.is_empty() {
                return Err(fail("a node needs a name"));
            }
            if nodes.insert(name, node).is_none() {
                names.push(name);
            }
            continue;
        }
        let mut stops = line.split("->").map(str::trim).peekable();
        let mut from = stops.next().unwrap_or_default();
        if stops.peek().is_none() {
            return Err(fail("neither a node nor a connection"));
        }
        for to in stops {
            let (name, options) = split_options(from);
            let node = nodes.get(name).ok_or_else(|| fail(&format!("unknown node {name:?}")))?;
            let target = split_options(to).0;
            if !nodes.contains_key(target) {
                return Err(fail(&format!("unknown node {target:?}")));
            }
            let mut text = "";
            for option in options.split(',').map(str::trim) {
                match option {
                    "right" | "left" => right += 1,
                    "bottom" | "top" => below += 1,
                    // Every branch of a condition or parallel is labelled.
                    "yes" => text = "是",
                    "no" => text = "否",
                    other if node.kind == "parallel" && other.starts_with("path") => {}
                    other => text = other,
                }
            }
            // The labels of the original are English; keep them unless the diagram is Chinese.
            let chinese = crate::text::has_cjk(source);
            let text = match text {
                "是" if !chinese => "yes",
                "否" if !chinese => "no",
                t => t,
            };
            let ids = (id(&names, name), id(&names, target));
            let _ = match text {
                "" => writeln!(edges, "  {} --> {}", ids.0, ids.1),
                t => writeln!(edges, "  {} -->|\"{}\"| {}", ids.0, label(t), ids.1),
            };
            from = to;
        }
    }
    if names.is_empty() {
        return Err("no nodes found".into());
    }

    // Charts that mostly go sideways are meant to be wide.
    let mut out = format!("flowchart {}\n", if right > below + names.len() / 2 { "LR" } else { "TB" });
    for name in &names {
        let node = &nodes[name];
        let (open, close) = match node.kind {
            "start" | "end" => ("([", "])"),
            "condition" => ("{", "}"),
            "inputoutput" | "input" | "output" => ("[/", "/]"),
            "subroutine" | "parallel" => ("[[", "]]"),
            _ => ("[", "]"),
        };
        let id = id(&names, name);
        let _ = writeln!(out, "  {id}{open}\"{}\"{close}", label(node.text));
        if let Some(url) = node.link.filter(|u| !u.contains(['"', '\n'])) {
            let _ = writeln!(out, "  click {id} href \"{url}\"");
        }
    }
    out.push_str(&edges);
    Ok(out)
}

/// Names may be Mermaid keywords such as `end`, so nodes are numbered.
fn id(names: &[&str], name: &str) -> String {
    format!("n{}", names.iter().position(|n| *n == name).unwrap_or_default())
}

/// `text:>https://…[blank]`
fn split_link(text: &str) -> (&str, Option<&str>) {
    match text.split_once(":>") {
        Some((text, url)) => (text, Some(url.trim().trim_end_matches("[blank]"))),
        None => (text, None),
    }
}

/// `cond(yes, right)` to `cond` and `yes, right`.
fn split_options(stop: &str) -> (&str, &str) {
    match stop.split_once('(') {
        Some((name, rest)) => (name.trim(), rest.trim_end().trim_end_matches(')')),
        None => (stop.trim(), ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nodes_and_connections() {
        let m = to_mermaid(
            "st=>start: 开始:>http://a.b[blank]\nend=>end: 结束\nop=>operation: 处理 \"x\"|past\ncond=>condition: 成功?\n\
             io=>inputoutput: 输出\n\nst->op->cond\ncond(yes, right)->io->end\ncond(no)->op\n",
        )
        .unwrap();
        assert_eq!(
            m,
            "flowchart TB\n  n0([\"开始\"])\n  click n0 href \"http://a.b\"\n  n1([\"结束\"])\n  \
             n2[\"处理 #quot;x#quot;\"]\n  n3{\"成功?\"}\n  n4[/\"输出\"/]\n  n0 --> n2\n  n2 --> n3\n  \
             n3 -->|\"是\"| n4\n  n4 --> n1\n  n3 -->|\"否\"| n2\n"
        );
    }

    #[test]
    fn mistakes_name_the_line() {
        assert_eq!(to_mermaid("a=>start: A\na->b\n").unwrap_err(), "line 2: unknown node \"b\"");
        assert!(to_mermaid("a=>start: A\nhello\n").unwrap_err().starts_with("line 2"));
        assert!(to_mermaid("\n").is_err());
    }
}
