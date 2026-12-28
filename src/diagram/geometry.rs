//! What a drawing shows, measured with the fonts it is drawn with: nodes, edges
//! and labels with their boxes, and labels that do not fit inside their shape.
//!
//! Merman marks the parts of a diagram with `data-et` (node, edge, participant,
//! message, cluster ...) and `data-id`. Those marks name the parts; `usvg` lays
//! out the text and gives the boxes. Families that carry no marks (pie, Gantt,
//! charts) still report their labels, but no nodes or edges.

use std::collections::HashMap;

use resvg::usvg::{self, Node};

/// Box in SVG canvas units (CSS px, origin top-left): x, y, width, height.
pub type Box4 = [f32; 4];

/// Slack for rounding in the layout and in font metrics.
const TOLERANCE: f32 = 1.0;

#[derive(Debug, Clone)]
pub struct Element {
    /// `node`, `edge`, `participant`, `message`, `cluster`, `note` ...
    pub kind: String,
    /// The diagram's own name for it (`data-id`), such as `A` in `A --> B`.
    pub id: String,
    pub from: Option<String>,
    pub to: Option<String>,
    /// Text inside it, as written in the markup.
    pub text: String,
    pub bbox: Option<Box4>,
    /// Outline of the shape itself, without its text.
    pub shape: Option<Box4>,
}

#[derive(Debug, Clone)]
pub struct Label {
    pub text: String,
    pub bbox: Box4,
    /// Index into [`Geometry::elements`].
    pub owner: Option<usize>,
    /// Wider or taller than the shape that holds it.
    pub clipped: bool,
    /// Past the edge of the drawing.
    pub outside: bool,
}

#[derive(Debug, Clone)]
pub struct Geometry {
    pub family: String,
    pub width: f32,
    pub height: f32,
    pub elements: Vec<Element>,
    pub labels: Vec<Label>,
}

impl Geometry {
    pub fn nodes(&self) -> impl Iterator<Item = &Element> {
        self.elements.iter().filter(|e| !is_edge(&e.kind) && e.kind != "label")
    }

    pub fn edges(&self) -> impl Iterator<Item = &Element> {
        self.elements.iter().filter(|e| is_edge(&e.kind))
    }

    /// Does an edge join `a` to `b`? Each end may be a name or a node's text.
    pub fn joins(&self, a: &str, b: &str) -> bool {
        let names = |end: &str| -> Vec<String> {
            let mut v = vec![end.to_owned()];
            v.extend(self.nodes().filter(|n| n.text == end).map(|n| n.id.clone()));
            v
        };
        let (a, b) = (names(a), names(b));
        self.edges().any(|e| {
            e.from.as_ref().is_some_and(|f| a.contains(f)) && e.to.as_ref().is_some_and(|t| b.contains(t))
        })
    }

    pub fn has_label(&self, text: &str) -> bool {
        self.labels.iter().any(|l| l.text == text || l.text.contains(text))
            || self.elements.iter().any(|e| e.text == text)
    }
}

fn is_edge(kind: &str) -> bool {
    matches!(kind, "edge" | "message")
}

/// Measures SVG markup, normally Merman's output.
pub fn measure(markup: &str) -> Result<Geometry, String> {
    let (marked, mut elements, ids, family) = mark(markup)?;
    let tree = crate::picture::svg_tree(marked.as_bytes())?;
    let mut labels = Vec::new();
    walk(tree.root(), None, &ids, &mut elements, &mut labels);
    let (width, height) = (tree.size().width(), tree.size().height());
    resolve_ends(&mut elements);
    // The words drawn are the ones that count; the markup may hold others.
    for (i, e) in elements.iter_mut().enumerate() {
        let drawn: Vec<&str> =
            labels.iter().filter(|l| l.owner == Some(i)).map(|l| l.text.as_str()).collect();
        if !drawn.is_empty() {
            e.text = drawn.join(" ");
        }
    }
    for l in &mut labels {
        let [x, y, w, h] = l.bbox;
        l.outside =
            x < -TOLERANCE || y < -TOLERANCE || x + w > width + TOLERANCE || y + h > height + TOLERANCE;
        if let Some(s) = l.owner.and_then(|i| elements[i].shape).filter(|_| {
            l.owner.is_some_and(|i| matches!(elements[i].kind.as_str(), "node" | "participant" | "note"))
        }) {
            // A caption beside or under its shape (an actor's name, an icon's
            // title) is placed there on purpose; only text centred in it must fit.
            let (cx, cy) = (l.bbox[0] + l.bbox[2] / 2.0, l.bbox[1] + l.bbox[3] / 2.0);
            let centred = cx >= s[0] && cx <= s[0] + s[2] && cy >= s[1] && cy <= s[1] + s[3];
            l.clipped = centred && !inside(l.bbox, s);
        }
    }
    Ok(Geometry { family, width, height, elements, labels })
}

/// Some layouts put a label partly past the edge of the drawing (the top tick
/// of a chart axis). The drawing would cut it, so the canvas grows to hold every
/// label, with a little margin. `None` when everything already fits, or when
/// the root's view box is not drawn at its own size.
pub fn contain_labels(markup: &str) -> Option<String> {
    const MARGIN: f32 = 2.0;
    let g = measure(markup).ok()?;
    if !g.labels.iter().any(|l| l.outside) {
        return None;
    }
    let start = markup.find("<svg")?;
    let end = start + markup[start..].find('>')?;
    let tag = &markup[start..end];
    let vb_at = tag.find("viewBox=\"")? + "viewBox=\"".len();
    let vb_end = vb_at + tag[vb_at..].find('"')?;
    let vb: Vec<f32> = tag[vb_at..vb_end]
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().ok())
        .collect::<Option<_>>()?;
    let [vx, vy, vw, vh] = vb[..] else { return None };
    if (vw - g.width).abs() > 0.5 || (vh - g.height).abs() > 0.5 {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (0f32, 0f32, g.width, g.height);
    for l in &g.labels {
        let [x, y, w, h] = l.bbox;
        x0 = x0.min(x - MARGIN);
        y0 = y0.min(y - MARGIN);
        x1 = x1.max(x + w + MARGIN);
        y1 = y1.max(y + h + MARGIN);
    }
    let fmt = |v: f32| {
        let r = (v * 100.0).round() / 100.0;
        if r.fract() == 0.0 { format!("{r:.0}") } else { format!("{r}") }
    };
    let (w, h) = (x1 - x0, y1 - y0);
    let mut new_tag = format!(
        "{}viewBox=\"{} {} {} {}\"{}",
        &tag[..vb_at - "viewBox=\"".len()],
        fmt(vx + x0),
        fmt(vy + y0),
        fmt(w),
        fmt(h),
        &tag[vb_end + 1..]
    );
    for (attr, old, new) in [("width", vw, w), ("height", vh, h)] {
        let pat = format!(" {attr}=\"{}\"", fmt(old));
        new_tag = new_tag.replacen(&pat, &format!(" {attr}=\"{}\"", fmt(new)), 1);
    }
    new_tag = new_tag.replacen(&format!("max-width:{}px", fmt(vw)), &format!("max-width:{}px", fmt(w)), 1);
    let out = format!("{}{new_tag}{}", &markup[..start], &markup[end..]);
    // Only keep the change when it did what it was for.
    let after = measure(&out).ok()?;
    (!after.labels.iter().any(|l| l.outside)).then_some(out)
}

/// Text sits in its shape: always across, and down to a third of a line,
/// since the text box includes the font's ascent and descent.
fn inside(t: Box4, s: Box4) -> bool {
    let slack = TOLERANCE.max(t[3] / 3.0);
    t[0] >= s[0] - TOLERANCE
        && t[0] + t[2] <= s[0] + s[2] + TOLERANCE
        && t[1] >= s[1] - slack
        && t[1] + t[3] <= s[1] + s[3] + slack
}

type Marked = (String, Vec<Element>, HashMap<String, usize>, String);

/// Gives every marked element an `id` that survives `usvg`, and records it.
fn mark(markup: &str) -> Result<Marked, String> {
    let opts = roxmltree::ParsingOptions { allow_dtd: false, ..roxmltree::ParsingOptions::default() };
    let doc =
        roxmltree::Document::parse_with_options(markup, opts).map_err(|e| format!("cannot read SVG: {e}"))?;
    let root = doc.root_element();
    let family =
        root.attribute("aria-roledescription").or_else(|| root.attribute("id")).unwrap_or("svg").to_owned();
    let mut elements = Vec::new();
    let mut ids = HashMap::new();
    let mut inserts: Vec<(usize, String)> = Vec::new();
    for n in doc.descendants().filter(roxmltree::Node::is_element) {
        let kind = match (n.attribute("data-et"), n.attribute("data-id")) {
            (Some(k), _) => k,
            (None, Some(_)) if n.has_tag_name("g") => "label",
            _ => continue,
        };
        let svg_id = match n.attribute("id") {
            Some(id) if !ids.contains_key(id) => id.to_owned(),
            Some(_) => continue,
            None => {
                let id = format!("mdpack-{}", elements.len());
                let at = n.range().start + 1 + n.tag_name().name().len();
                inserts.push((at, format!(" id=\"{id}\"")));
                id
            }
        };
        let text = n
            .descendants()
            .filter(|d| d.is_text() && !d.ancestors().any(|a| a.has_tag_name("style")))
            .filter_map(|d| d.text())
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        ids.insert(svg_id, elements.len());
        elements.push(Element {
            kind: kind.to_owned(),
            id: n.attribute("data-id").unwrap_or("").to_owned(),
            from: n.attribute("data-source").or_else(|| n.attribute("data-from")).map(str::to_owned),
            to: n.attribute("data-target").or_else(|| n.attribute("data-to")).map(str::to_owned),
            text,
            bbox: None,
            shape: None,
        });
    }
    let mut marked = markup.to_owned();
    inserts.sort_by_key(|i| std::cmp::Reverse(i.0));
    for (at, attr) in inserts {
        marked.insert_str(at, &attr);
    }
    Ok((marked, elements, ids, family))
}

fn walk(
    g: &usvg::Group,
    owner: Option<usize>,
    ids: &HashMap<String, usize>,
    elements: &mut [Element],
    labels: &mut Vec<Label>,
) {
    for child in g.children() {
        let own = ids.get(child.id()).copied();
        if let (Some(i), Some(r)) = (own, child.abs_bounding_box()) {
            elements[i].bbox = join(elements[i].bbox, rect(r));
        }
        match child {
            Node::Group(sub) => walk(sub, own.or(owner), ids, elements, labels),
            Node::Path(p) => {
                if let (Some(i), Some(r)) = (own.or(owner).filter(|_| p.is_visible()), p.abs_bounding_box()) {
                    elements[i].shape = join(elements[i].shape, rect(r));
                }
            }
            Node::Text(t) => {
                let text: String = t.chunks().iter().map(|c| c.text()).collect::<String>().trim().to_owned();
                if !text.is_empty() {
                    let owner = own.or(owner);
                    labels.push(Label {
                        text,
                        bbox: rect(t.abs_bounding_box()),
                        owner,
                        clipped: false,
                        outside: false,
                    });
                }
            }
            Node::Image(_) => {}
        }
    }
}

fn rect(r: usvg::Rect) -> Box4 {
    [r.x(), r.y(), r.width(), r.height()]
}

fn join(a: Option<Box4>, b: Box4) -> Option<Box4> {
    Some(match a {
        None => b,
        Some(a) => {
            let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
            let (x1, y1) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
            [x0, y0, x1 - x0, y1 - y0]
        }
    })
}

/// Flowchart edges carry only `L_<from>_<to>_<n>`; split it on known node names.
fn resolve_ends(elements: &mut [Element]) {
    let names: Vec<String> =
        elements.iter().filter(|e| !is_edge(&e.kind) && !e.id.is_empty()).map(|e| e.id.clone()).collect();
    for e in elements.iter_mut().filter(|e| is_edge(&e.kind) && e.from.is_none()) {
        let Some(body) = e.id.strip_prefix("L_") else { continue };
        let body = body
            .rsplit_once('_')
            .filter(|(_, n)| n.chars().all(|c| c.is_ascii_digit()))
            .map_or(body, |(b, _)| b);
        let split = body
            .match_indices('_')
            .map(|(i, _)| (&body[..i], &body[i + 1..]))
            .find(|(a, b)| names.iter().any(|n| n == a) && names.iter().any(|n| n == b));
        if let Some((a, b)) = split {
            e.from = Some(a.to_owned());
            e.to = Some(b.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="80" viewBox="0 0 200 80">
<g data-et="node" data-id="A" transform="translate(10,20)"><rect width="40" height="30" fill="none" stroke="black"/>
<text x="20" y="20" text-anchor="middle" font-size="14">A very long label that cannot fit</text></g>
<g data-et="node" data-id="B" transform="translate(120,20)"><rect width="60" height="30" fill="none" stroke="black"/>
<text x="30" y="20" text-anchor="middle" font-size="14">B</text></g>
<path data-et="edge" data-id="L_A_B_0" d="M50,35L120,35" stroke="black"/>
</svg>"#;

    #[test]
    fn finds_clipped_text_and_edges() {
        let g = measure(SVG).unwrap();
        assert_eq!(g.nodes().count(), 2);
        assert!(g.joins("A", "B") && !g.joins("B", "A"));
        let a = g.labels.iter().find(|l| l.text.starts_with("A very")).unwrap();
        assert!(a.clipped, "{a:?}");
        let b = g.labels.iter().find(|l| l.text == "B").unwrap();
        assert!(!b.clipped && !b.outside, "{b:?}");
    }

    #[test]
    fn labels_past_the_edge_grow_the_canvas() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100%" viewBox="0 0 200 80" style="max-width:200px">
<text x="10" y="4" font-size="14">10</text><text x="100" y="50" font-size="14">in</text></svg>"#;
        assert!(measure(svg).unwrap().labels.iter().any(|l| l.outside));
        let grown = contain_labels(svg).expect("grown");
        let g = measure(&grown).unwrap();
        assert!(g.labels.iter().all(|l| !l.outside), "{grown}");
        assert!(g.height > 80.0 && grown.contains("max-width:"), "{grown}");
        assert!(contain_labels(&grown).is_none());
    }
}
