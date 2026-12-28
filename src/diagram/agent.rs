//! `mdpack diagram`: one diagram from a file or stdin to SVG or PNG, with a
//! report of what the drawing shows and where.
//!
//! ```text
//! mdpack diagram flow.mmd -o flow.svg --expect-label "Start" --expect-edge "A->B" --json
//! printf 'pie\n "a": 1\n' | mdpack diagram - --lang mermaid --format png -o pie.png --json
//! ```

#[cfg(feature = "diagrams")]
use std::path::Path;

#[cfg(feature = "diagrams")]
use serde_json::{Value, json};

#[cfg(feature = "diagrams")]
use crate::agent::cli::read_input;
use crate::agent::cli::{Args, Failure};
use crate::agent::{Diagnostic, Envelope, exit};

#[cfg(not(feature = "diagrams"))]
pub fn run(_: &Args) -> Result<Envelope, Failure> {
    Err(Failure::Diag(
        Diagnostic::error(
            "diagram.unsupported",
            "this build of mdpack cannot draw diagrams (cargo feature `diagrams`)",
        ),
        exit::FAILED,
    ))
}

#[cfg(feature = "diagrams")]
pub fn run(a: &Args) -> Result<Envelope, Failure> {
    use super::geometry::{Element, measure};
    use crate::config::Config;

    a.known(&["lang", "o", "output", "format", "expect-label", "expect-edge", "force"])
        .map_err(Failure::Usage)?;
    let input = match a.positional.as_slice() {
        [] => "-",
        [one] => one.as_str(),
        _ => return Err(Failure::Usage("diagram takes one source file, or - for stdin".into())),
    };
    let lang = match a.get("lang") {
        Some(l) => l.to_ascii_lowercase(),
        None => lang_of(input).to_owned(),
    };
    if !(crate::diagram::is_diagram(&lang) || lang == "svg") {
        return Err(Failure::Usage(format!("--lang {lang}: use mermaid, flow, sequence or svg")));
    }
    let out = a.get("o").or_else(|| a.get("output"));
    let format = match (a.get("format"), out.and_then(|o| Path::new(o).extension()).and_then(|e| e.to_str()))
    {
        (Some(f), _) => f.to_ascii_lowercase(),
        (None, Some(e)) => e.to_ascii_lowercase(),
        (None, None) => "svg".to_owned(),
    };
    if !matches!(format.as_str(), "svg" | "png") {
        return Err(Failure::Usage(format!("--format {format}: use svg or png")));
    }
    let source = String::from_utf8(read_input(input)?).map_err(|_| {
        Failure::Diag(Diagnostic::error("input.encoding", "the source is not UTF-8"), exit::USAGE)
    })?;

    let drawn = if lang == "svg" {
        crate::picture::from_svg(source.as_bytes(), None).map(|p| (p, source.clone()))
    } else {
        crate::diagram::render_markup(&lang, &source, &Config::default())
    };
    let (picture, markup) = match drawn {
        Ok(d) => d,
        Err(message) => {
            let line =
                message.strip_prefix("line ").and_then(|r| r.split(':').next()).and_then(|n| n.parse().ok());
            let mut d = Diagnostic::error("diagram.invalid", message.clone())
                .repair("fix the diagram source at the reported line", "source");
            if input != "-" {
                d = d.source(input.to_owned(), line);
            }
            return Ok(Envelope::new("diagram", json!({ "lang": lang, "drawn": false }), vec![d])
                .with_exit(exit::FAILED));
        }
    };
    let g =
        measure(&markup).map_err(|e| Failure::Diag(Diagnostic::error("diagram.measure", e), exit::FAILED))?;

    let mut d = Vec::new();
    let bbox = |b: [f32; 4]| json!(b.map(|v| (v * 10.0).round() / 10.0));
    for l in &g.labels {
        let owner = l.owner.map(|i| &g.elements[i]);
        let name = owner.map_or(String::new(), |o| o.id.clone());
        if l.clipped {
            let shape = owner.and_then(|o| o.shape).map(bbox);
            d.push(
                Diagnostic::error(
                    "diagram.text_clipped",
                    format!("label {:?} does not fit inside {name}", l.text),
                )
                .id(name.clone())
                .expected(json!({ "inside": shape }))
                .observed(json!({ "text": l.text, "bbox": bbox(l.bbox) }))
                .repair("shorten the label, break it with <br/>, or give the node a wider shape", "source"),
            );
        }
        if l.outside {
            d.push(
                Diagnostic::error(
                    "diagram.text_outside",
                    format!("label {:?} runs past the edge of the drawing", l.text),
                )
                .id(name)
                .expected(json!({ "canvas": [0.0, 0.0, g.width, g.height] }))
                .observed(json!({ "text": l.text, "bbox": bbox(l.bbox) })),
            );
        }
    }
    for want in a.all("expect-label") {
        if !g.has_label(want) {
            d.push(
                Diagnostic::error("diagram.label_missing", format!("no label reads {want:?}")).expected(want),
            );
        }
    }
    let edges_named = g.edges().any(|e| e.from.is_some());
    for want in a.all("expect-edge") {
        let Some((x, y)) = want.split_once("->") else {
            return Err(Failure::Usage(format!("--expect-edge {want:?}: write FROM->TO")));
        };
        let (x, y) = (x.trim(), y.trim());
        if !edges_named {
            d.push(
                Diagnostic::unverified(
                    "diagram.edges_unmeasured",
                    format!("this {} drawing names no edge ends, so {want} is not checked", g.family),
                )
                .expected(want),
            );
        } else if !g.joins(x, y) {
            d.push(
                Diagnostic::error("diagram.edge_missing", format!("no edge joins {x} to {y}")).expected(want),
            );
        }
    }

    let mut written = Value::Null;
    if let Some(out) = out {
        let (bytes, text) = match (format.as_str(), &picture.svg) {
            ("png", _) => (bytes_of(&picture.data), "raster"),
            (_, Some(svg)) => (bytes_of(svg), "outlines"),
            _ => (markup.clone().into_bytes(), "text"),
        };
        crate::ooxml::agent::publish(Path::new(out), &bytes, a.flag("force"))?;
        written = json!({
            "path": out,
            "format": format,
            "bytes": bytes.len(),
            "sha256": crate::ooxml::digest(&bytes),
            "text": text,
        });
    }
    let element = |e: &Element| {
        json!({
            "id": e.id, "kind": e.kind, "text": e.text,
            "from": e.from, "to": e.to,
            "bbox": e.bbox.map(bbox), "shape": e.shape.map(bbox),
        })
    };
    let data = json!({
        "lang": lang,
        "drawn": true,
        "family": g.family,
        "engine": if lang == "svg" { "usvg (in-process)" } else { "merman 0.13.1 (in-process)" },
        "units": "px",
        "origin": "top-left",
        "canvas": { "width": g.width, "height": g.height },
        "size_pt": { "width": picture.width, "height": picture.height },
        "nodes": g.nodes().map(element).collect::<Vec<_>>(),
        "edges": g.edges().map(element).collect::<Vec<_>>(),
        "labels": g.labels.iter().map(|l| json!({
            "text": l.text,
            "bbox": bbox(l.bbox),
            "owner": l.owner.map(|i| g.elements[i].id.clone()),
            "fits": !l.clipped && !l.outside,
        })).collect::<Vec<_>>(),
        "counts": {
            "nodes": g.nodes().count(),
            "edges": g.edges().count(),
            "labels": g.labels.len(),
            "clipped": g.labels.iter().filter(|l| l.clipped).count(),
            "outside": g.labels.iter().filter(|l| l.outside).count(),
        },
        "edges_named": edges_named,
        "output": written,
    });
    let e = Envelope::new("diagram", data, d);
    Ok(if e.tally.errors > 0 { e.with_exit(exit::FAILED) } else { e })
}

#[cfg(feature = "diagrams")]
fn bytes_of(b: &crate::picture::Bytes) -> Vec<u8> {
    match b {
        crate::picture::Bytes::Memory(v) => v.clone(),
        crate::picture::Bytes::File(p) => std::fs::read(p).unwrap_or_default(),
    }
}

#[cfg(feature = "diagrams")]
fn lang_of(input: &str) -> &'static str {
    match Path::new(input).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("svg") => "svg",
        Some("flow" | "flowchart") => "flow",
        Some("sequence" | "seq") => "sequence",
        _ => "mermaid",
    }
}
