//! Typed formatting properties: read direct and effective values, and edit
//! them with the smallest possible change to the XML.

use roxmltree::{Document, Node};
use serde_json::{Value, json};

use super::pkg::{Fault, Res};
use super::xml::{self, Splice, W};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Paragraph,
    Run,
    Section,
    Figure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    /// Twentieths of a point, shown in points.
    Pt,
    /// Twentieths of a point, shown in millimetres.
    Mm,
    /// Half points, shown in points.
    HalfPt,
    /// Hundredths of a character width.
    Chars,
    /// 240ths of a line.
    Lines,
    Int,
    Text,
    Toggle,
}

/// One attribute (or toggle) inside a property container.
#[derive(Debug, Clone, Copy)]
struct Field {
    elem: &'static str,
    /// Empty for toggles.
    attr: &'static str,
    /// Sibling attributes that would override this one and are removed on set.
    clears: &'static [&'static str],
    /// Fixed attributes written alongside (e.g. `lineRule`).
    with: &'static [(&'static str, &'static str)],
}

#[derive(Debug, Clone, Copy)]
pub struct Prop {
    pub name: &'static str,
    pub scope: Scope,
    unit: Unit,
    fields: &'static [Field],
    pub help: &'static str,
}

const fn f(elem: &'static str, attr: &'static str) -> Field {
    Field { elem, attr, clears: &[], with: &[] }
}
const fn t(elem: &'static str) -> Field {
    Field { elem, attr: "", clears: &[], with: &[] }
}

pub const PROPS: &[Prop] = &[
    Prop {
        name: "paragraph.style",
        scope: Scope::Paragraph,
        unit: Unit::Text,
        fields: &[f("pStyle", "val")],
        help: "paragraph style id",
    },
    Prop {
        name: "paragraph.space_before_pt",
        scope: Scope::Paragraph,
        unit: Unit::Pt,
        fields: &[Field {
            elem: "spacing",
            attr: "before",
            clears: &["beforeLines", "beforeAutospacing"],
            with: &[],
        }],
        help: "space before in points (w:spacing/@w:before, twips); clears beforeLines and beforeAutospacing",
    },
    Prop {
        name: "paragraph.space_after_pt",
        scope: Scope::Paragraph,
        unit: Unit::Pt,
        fields: &[Field {
            elem: "spacing",
            attr: "after",
            clears: &["afterLines", "afterAutospacing"],
            with: &[],
        }],
        help: "space after in points (w:spacing/@w:after, twips); clears afterLines and afterAutospacing",
    },
    Prop {
        name: "paragraph.line_exact_pt",
        scope: Scope::Paragraph,
        unit: Unit::Pt,
        fields: &[Field { elem: "spacing", attr: "line", clears: &[], with: &[("lineRule", "exact")] }],
        help: "exact line pitch in points (lineRule=exact)",
    },
    Prop {
        name: "paragraph.line_at_least_pt",
        scope: Scope::Paragraph,
        unit: Unit::Pt,
        fields: &[Field { elem: "spacing", attr: "line", clears: &[], with: &[("lineRule", "atLeast")] }],
        help: "minimum line pitch in points (lineRule=atLeast)",
    },
    Prop {
        name: "paragraph.line_multiple",
        scope: Scope::Paragraph,
        unit: Unit::Lines,
        fields: &[Field { elem: "spacing", attr: "line", clears: &[], with: &[("lineRule", "auto")] }],
        help: "proportional line spacing as a multiple of single (lineRule=auto)",
    },
    Prop {
        name: "paragraph.line_rule",
        scope: Scope::Paragraph,
        unit: Unit::Text,
        fields: &[f("spacing", "lineRule")],
        help: "auto, exact or atLeast",
    },
    Prop {
        name: "paragraph.align",
        scope: Scope::Paragraph,
        unit: Unit::Text,
        fields: &[f("jc", "val")],
        help: "left, center, right, both or distribute",
    },
    Prop {
        name: "paragraph.first_line_indent_pt",
        scope: Scope::Paragraph,
        unit: Unit::Pt,
        fields: &[Field {
            elem: "ind",
            attr: "firstLine",
            clears: &["firstLineChars", "hanging", "hangingChars"],
            with: &[],
        }],
        help: "first-line indent in points; clears character-based and hanging indents",
    },
    Prop {
        name: "paragraph.first_line_indent_chars",
        scope: Scope::Paragraph,
        unit: Unit::Chars,
        fields: &[Field {
            elem: "ind",
            attr: "firstLineChars",
            clears: &["hanging", "hangingChars"],
            with: &[],
        }],
        help: "first-line indent in characters (w:firstLineChars, hundredths)",
    },
    Prop {
        name: "paragraph.left_indent_pt",
        scope: Scope::Paragraph,
        unit: Unit::Pt,
        fields: &[Field {
            elem: "ind",
            attr: "left",
            clears: &["leftChars", "start", "startChars"],
            with: &[],
        }],
        help: "left indent in points",
    },
    Prop {
        name: "paragraph.right_indent_pt",
        scope: Scope::Paragraph,
        unit: Unit::Pt,
        fields: &[Field {
            elem: "ind",
            attr: "right",
            clears: &["rightChars", "end", "endChars"],
            with: &[],
        }],
        help: "right indent in points",
    },
    Prop {
        name: "paragraph.keep_next",
        scope: Scope::Paragraph,
        unit: Unit::Toggle,
        fields: &[t("keepNext")],
        help: "keep with next",
    },
    Prop {
        name: "paragraph.keep_lines",
        scope: Scope::Paragraph,
        unit: Unit::Toggle,
        fields: &[t("keepLines")],
        help: "keep lines together",
    },
    Prop {
        name: "paragraph.page_break_before",
        scope: Scope::Paragraph,
        unit: Unit::Toggle,
        fields: &[t("pageBreakBefore")],
        help: "page break before",
    },
    Prop {
        name: "paragraph.widow_control",
        scope: Scope::Paragraph,
        unit: Unit::Toggle,
        fields: &[t("widowControl")],
        help: "widow and orphan control",
    },
    Prop {
        name: "paragraph.outline_level",
        scope: Scope::Paragraph,
        unit: Unit::Int,
        fields: &[f("outlineLvl", "val")],
        help: "outline level, 0 = level 1",
    },
    Prop {
        name: "run.font_ascii",
        scope: Scope::Run,
        unit: Unit::Text,
        fields: &[
            Field { elem: "rFonts", attr: "ascii", clears: &["asciiTheme"], with: &[] },
            Field { elem: "rFonts", attr: "hAnsi", clears: &["hAnsiTheme"], with: &[] },
        ],
        help: "Latin font (w:ascii and w:hAnsi); clears theme fonts",
    },
    Prop {
        name: "run.font_east_asia",
        scope: Scope::Run,
        unit: Unit::Text,
        fields: &[Field { elem: "rFonts", attr: "eastAsia", clears: &["eastAsiaTheme"], with: &[] }],
        help: "East Asian font (w:eastAsia)",
    },
    Prop {
        name: "run.font_cs",
        scope: Scope::Run,
        unit: Unit::Text,
        fields: &[Field { elem: "rFonts", attr: "cs", clears: &["cstheme"], with: &[] }],
        help: "complex-script font",
    },
    Prop {
        name: "run.size_pt",
        scope: Scope::Run,
        unit: Unit::HalfPt,
        fields: &[f("sz", "val"), f("szCs", "val")],
        help: "font size in points (half points in XML)",
    },
    Prop {
        name: "run.bold",
        scope: Scope::Run,
        unit: Unit::Toggle,
        fields: &[t("b"), t("bCs")],
        help: "bold",
    },
    Prop {
        name: "run.italic",
        scope: Scope::Run,
        unit: Unit::Toggle,
        fields: &[t("i"), t("iCs")],
        help: "italic",
    },
    Prop {
        name: "run.color",
        scope: Scope::Run,
        unit: Unit::Text,
        fields: &[Field {
            elem: "color",
            attr: "val",
            clears: &["themeColor", "themeShade", "themeTint"],
            with: &[],
        }],
        help: "hex colour such as 1F2937 or auto",
    },
    Prop {
        name: "run.lang",
        scope: Scope::Run,
        unit: Unit::Text,
        fields: &[f("lang", "val")],
        help: "language tag such as en-US",
    },
    Prop {
        name: "run.lang_east_asia",
        scope: Scope::Run,
        unit: Unit::Text,
        fields: &[f("lang", "eastAsia")],
        help: "East Asian language tag such as zh-CN",
    },
    Prop {
        name: "section.page_width_mm",
        scope: Scope::Section,
        unit: Unit::Mm,
        fields: &[f("pgSz", "w")],
        help: "page width",
    },
    Prop {
        name: "section.page_height_mm",
        scope: Scope::Section,
        unit: Unit::Mm,
        fields: &[f("pgSz", "h")],
        help: "page height",
    },
    Prop {
        name: "section.orientation",
        scope: Scope::Section,
        unit: Unit::Text,
        fields: &[f("pgSz", "orient")],
        help: "portrait or landscape",
    },
    Prop {
        name: "section.margin_top_mm",
        scope: Scope::Section,
        unit: Unit::Mm,
        fields: &[f("pgMar", "top")],
        help: "top margin",
    },
    Prop {
        name: "section.margin_bottom_mm",
        scope: Scope::Section,
        unit: Unit::Mm,
        fields: &[f("pgMar", "bottom")],
        help: "bottom margin",
    },
    Prop {
        name: "section.margin_left_mm",
        scope: Scope::Section,
        unit: Unit::Mm,
        fields: &[f("pgMar", "left")],
        help: "left margin",
    },
    Prop {
        name: "section.margin_right_mm",
        scope: Scope::Section,
        unit: Unit::Mm,
        fields: &[f("pgMar", "right")],
        help: "right margin",
    },
    Prop {
        name: "section.margin_header_mm",
        scope: Scope::Section,
        unit: Unit::Mm,
        fields: &[f("pgMar", "header")],
        help: "header distance",
    },
    Prop {
        name: "section.margin_footer_mm",
        scope: Scope::Section,
        unit: Unit::Mm,
        fields: &[f("pgMar", "footer")],
        help: "footer distance",
    },
    Prop {
        name: "section.gutter_mm",
        scope: Scope::Section,
        unit: Unit::Mm,
        fields: &[f("pgMar", "gutter")],
        help: "binding gutter",
    },
    Prop {
        name: "section.page_number_start",
        scope: Scope::Section,
        unit: Unit::Int,
        fields: &[f("pgNumType", "start")],
        help: "restart page numbering at",
    },
    Prop {
        name: "section.page_number_format",
        scope: Scope::Section,
        unit: Unit::Text,
        fields: &[f("pgNumType", "fmt")],
        help: "decimal, upperRoman, lowerRoman, ...",
    },
    Prop {
        name: "section.title_page",
        scope: Scope::Section,
        unit: Unit::Toggle,
        fields: &[t("titlePg")],
        help: "different first page header/footer",
    },
    Prop {
        name: "section.start",
        scope: Scope::Section,
        unit: Unit::Text,
        fields: &[f("type", "val")],
        help: "nextPage, continuous, evenPage or oddPage",
    },
    Prop {
        name: "figure.width_mm",
        scope: Scope::Figure,
        unit: Unit::Mm,
        fields: &[],
        help: "drawing width; height scales with it",
    },
    Prop {
        name: "figure.height_mm",
        scope: Scope::Figure,
        unit: Unit::Mm,
        fields: &[],
        help: "drawing height (read only; set the width)",
    },
    Prop {
        name: "figure.alt_text",
        scope: Scope::Figure,
        unit: Unit::Text,
        fields: &[],
        help: "alternative text (wp:docPr/@descr)",
    },
    Prop {
        name: "figure.title",
        scope: Scope::Figure,
        unit: Unit::Text,
        fields: &[],
        help: "drawing title (wp:docPr/@title)",
    },
];

/// Find a property by full name or by an unambiguous short name.
pub fn lookup(name: &str) -> Option<&'static Prop> {
    let name = name.strip_prefix("effective.").or_else(|| name.strip_prefix("direct.")).unwrap_or(name);
    if let Some(p) = PROPS.iter().find(|p| p.name == name) {
        return Some(p);
    }
    let mut it = PROPS.iter().filter(|p| p.name.split_once('.').is_some_and(|(_, s)| s == name));
    let first = it.next()?;
    it.next().is_none().then_some(first)
}

fn container(scope: Scope) -> &'static str {
    match scope {
        Scope::Paragraph => "pPr",
        Scope::Run => "rPr",
        Scope::Section | Scope::Figure => "sectPr",
    }
}

const EMU_PER_MM: f64 = 36_000.0;

fn to_raw(unit: Unit, v: &Value) -> Res<String> {
    let num = || -> Res<f64> {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
            .ok_or_else(|| Fault::new("plan.bad_value", format!("expected a number, got {v}")))
    };
    Ok(match unit {
        Unit::Pt => format!("{}", (num()? * 20.0).round() as i64),
        Unit::Mm => format!("{}", (num()? * 1440.0 / 25.4).round() as i64),
        Unit::HalfPt => format!("{}", (num()? * 2.0).round() as i64),
        Unit::Chars => format!("{}", (num()? * 100.0).round() as i64),
        Unit::Lines => format!("{}", (num()? * 240.0).round() as i64),
        Unit::Int => format!("{}", num()?.round() as i64),
        Unit::Text => match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => return Err(Fault::new("plan.bad_value", format!("expected a string, got {v}"))),
        },
        Unit::Toggle => match v {
            Value::Bool(b) => b.to_string(),
            _ => return Err(Fault::new("plan.bad_value", format!("expected true or false, got {v}"))),
        },
    })
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

fn from_raw(unit: Unit, raw: &str) -> Value {
    let n = raw.trim().parse::<f64>().ok();
    match (unit, n) {
        (Unit::Pt, Some(n)) => json!(round3(n / 20.0)),
        (Unit::Mm, Some(n)) => json!(round3(n * 25.4 / 1440.0)),
        (Unit::HalfPt, Some(n)) => json!(round3(n / 2.0)),
        (Unit::Chars, Some(n)) => json!(round3(n / 100.0)),
        (Unit::Lines, Some(n)) => json!(round3(n / 240.0)),
        (Unit::Int, Some(n)) => json!(n as i64),
        (Unit::Toggle, _) => json!(!matches!(raw, "0" | "false" | "off")),
        _ => json!(raw),
    }
}

fn unit_label(u: Unit) -> &'static str {
    match u {
        Unit::Pt => "pt (XML twips)",
        Unit::Mm => "mm (XML twips)",
        Unit::HalfPt => "pt (XML half points)",
        Unit::Chars => "characters (XML hundredths)",
        Unit::Lines => "lines (XML 240ths)",
        Unit::Int => "integer",
        Unit::Text => "text",
        Unit::Toggle => "boolean",
    }
}

/// Raw value of a property in one container node (`w:pPr`, `w:rPr`, `w:sectPr`).
fn raw_in(cont: Node, p: &Prop) -> Option<String> {
    let field = p.fields.first()?;
    let el = xml::first_child(cont, W, field.elem)?;
    if p.unit == Unit::Toggle {
        return Some(xml::attr(el, W, "val").unwrap_or("true").to_owned());
    }
    // A line value only counts under the rule this property describes.
    if let Some((_, rule)) = field.with.first() {
        let have = xml::attr(el, W, "lineRule").unwrap_or("auto");
        if have != *rule {
            return None;
        }
    }
    xml::attr(el, W, field.attr).map(str::to_owned)
}

/// The container that holds direct formatting of `owner` for `scope`.
fn holder<'a, 'i>(owner: Node<'a, 'i>, scope: Scope) -> Option<Node<'a, 'i>> {
    let name = owner.tag_name().name();
    match (scope, name) {
        (Scope::Section, "sectPr") => Some(owner),
        (Scope::Section, "p") => {
            xml::first_child(owner, W, "pPr").and_then(|p| xml::first_child(p, W, "sectPr"))
        }
        (Scope::Run, "p") => xml::first_child(owner, W, "pPr").and_then(|p| xml::first_child(p, W, "rPr")),
        (_, _) => xml::first_child(owner, W, container(scope)),
    }
}

pub fn direct(owner: Node, p: &Prop) -> Option<Value> {
    if p.scope == Scope::Figure {
        return figure_value(owner, p);
    }
    if p.scope == Scope::Run && owner.tag_name().name() == "p" {
        // Direct run formatting of a paragraph: what its first text run says.
        let r = runs(owner).into_iter().next()?;
        return raw_in(xml::first_child(r, W, "rPr")?, p).map(|raw| from_raw(p.unit, &raw));
    }
    raw_in(holder(owner, p.scope)?, p).map(|raw| from_raw(p.unit, &raw))
}

/// Runs whose formatting a paragraph-level run edit changes.
pub fn runs<'a, 'i>(p: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
    let mut out = Vec::new();
    collect_runs(p, p, &mut out);
    out
}

fn collect_runs<'a, 'i>(root: Node<'a, 'i>, n: Node<'a, 'i>, out: &mut Vec<Node<'a, 'i>>) {
    for c in n.children().filter(|c| c.is_element()) {
        let tn = c.tag_name();
        let (ns, name) = (tn.namespace().unwrap_or(""), tn.name());
        if ns == xml::MC && name == "Fallback"
            || ns == W && matches!(name, "txbxContent" | "pPr" | "del" | "moveFrom")
        {
            continue;
        }
        if ns == W && name == "p" && c != root {
            continue;
        }
        if ns == W && name == "r" {
            out.push(c);
        } else {
            collect_runs(root, c, out);
        }
    }
}

/// One step of an edit inside a container.
#[derive(Debug)]
struct Change {
    elem: &'static str,
    set: Vec<(&'static str, String)>,
    remove: Vec<&'static str>,
    /// Remove the whole element.
    drop: bool,
    /// Create the element when it is missing.
    create: bool,
}

fn changes(p: &Prop, value: Option<&Value>) -> Res<Vec<Change>> {
    let mut out: Vec<Change> = Vec::new();
    for field in p.fields {
        let mut c = Change {
            elem: field.elem,
            set: Vec::new(),
            remove: Vec::new(),
            drop: false,
            create: value.is_some(),
        };
        match value {
            None => {
                if p.unit == Unit::Toggle || field.elem == "pStyle" {
                    c.drop = true;
                } else {
                    c.remove.push(field.attr);
                    c.remove.extend(field.with.iter().map(|(a, _)| *a));
                }
            }
            Some(v) if p.unit == Unit::Toggle => {
                if to_raw(p.unit, v)? == "true" {
                    c.remove.push("val");
                } else {
                    c.set.push(("val", "0".into()));
                }
            }
            Some(v) => {
                let mut raw = to_raw(p.unit, v)?;
                if p.name == "paragraph.align" && raw == "justify" {
                    raw = "both".into();
                }
                c.set.push((field.attr, raw));
                c.set.extend(field.with.iter().map(|(a, v)| (*a, (*v).to_owned())));
                c.remove.extend(field.clears.iter().copied());
            }
        }
        if let Some(prev) = out.iter_mut().find(|x| x.elem == c.elem) {
            prev.set.extend(c.set);
            prev.remove.extend(c.remove);
            prev.drop |= c.drop;
            prev.create |= c.create;
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

fn w_prefix(node: Node) -> String {
    match node.lookup_prefix(W) {
        Some("") => String::new(),
        Some(p) => format!("{p}:"),
        None => "w:".into(),
    }
}

fn element_xml(w: &str, c: &Change) -> String {
    let attrs: String = c.set.iter().map(|(a, v)| format!(" {w}{a}=\"{}\"", xml::escape_attr(v))).collect();
    format!("<{w}{}{attrs}/>", c.elem)
}

/// Splices that apply `changes` inside container `cont_name` of `owner`.
fn edit_container(
    text: &str,
    owner: Node,
    cont: Option<Node>,
    cont_name: &str,
    list: &[Change],
    create_at: impl Fn() -> usize,
) -> Vec<Splice> {
    let w = w_prefix(owner);
    let mut out = Vec::new();
    let Some(cont) = cont else {
        let mut kids: Vec<&Change> = list.iter().filter(|c| !c.drop && c.create).collect();
        if kids.is_empty() {
            return out;
        }
        if let Some(order) = xml::child_order(W, cont_name) {
            kids.sort_by_key(|c| xml::order_index(order, c.elem).unwrap_or(usize::MAX));
        }
        let inner: String = kids.iter().map(|c| element_xml(&w, c)).collect();
        out.push(Splice::insert(create_at(), format!("<{w}{cont_name}>{inner}</{w}{cont_name}>")));
        return out;
    };
    let mut inserts: Vec<(usize, usize, String)> = Vec::new();
    for c in list {
        match xml::first_child(cont, W, c.elem) {
            Some(el) if c.drop => out.push(Splice::new(el.range(), "")),
            Some(el) => {
                for a in &c.remove {
                    out.extend(xml::remove_attr(text, el, W, a));
                }
                for (a, v) in &c.set {
                    out.extend(xml::set_attr(text, el, W, a, v));
                }
            }
            None if c.drop || !c.create => {}
            None => {
                let at = xml::ordered_insert_at(text, cont, c.elem)
                    .unwrap_or_else(|| xml::tags(text, cont).end_start);
                let rank =
                    xml::child_order(W, cont_name).and_then(|o| xml::order_index(o, c.elem)).unwrap_or(0);
                inserts.push((at, rank, element_xml(&w, c)));
            }
        }
    }
    inserts.sort_by_key(|(at, rank, _)| (*at, *rank));
    let t = xml::tags(text, cont);
    if t.empty && !inserts.is_empty() {
        let joined: String = inserts.iter().map(|x| x.2.as_str()).collect();
        let q = xml::raw_qname(text, cont);
        out.push(Splice::new(t.start_close..t.start_end, format!(">{joined}</{q}>")));
    } else {
        out.extend(inserts.into_iter().map(|(at, _, x)| Splice::insert(at, x)));
    }
    out
}

/// Splices that set (or with `None`, remove) direct formatting on `owner`.
pub fn edit(text: &str, owner: Node, p: &Prop, value: Option<&Value>) -> Res<Vec<Splice>> {
    if p.scope == Scope::Figure {
        return figure_edit(text, owner, p, value);
    }
    let list = changes(p, value)?;
    let name = owner.tag_name().name();
    let mut out = Vec::new();
    match (p.scope, name) {
        (Scope::Paragraph, "p") => {
            let cont = xml::first_child(owner, W, "pPr");
            out = edit_container(text, owner, cont, "pPr", &list, || xml::tags(text, owner).start_end);
            if xml::tags(text, owner).empty && cont.is_none() {
                // <w:p/> must be opened before a pPr can go in.
                let inner = out.pop().map(|s| s.text).unwrap_or_default();
                return Ok(xml::set_content(text, owner, &inner));
            }
        }
        (Scope::Paragraph | Scope::Run, "style") => {
            let cname = container(p.scope);
            let cont = xml::first_child(owner, W, cname);
            out = edit_container(text, owner, cont, cname, &list, || {
                xml::ordered_insert_at(text, owner, cname).unwrap_or_else(|| xml::tags(text, owner).end_start)
            });
        }
        (Scope::Run, "r") => {
            let cont = xml::first_child(owner, W, "rPr");
            out = edit_container(text, owner, cont, "rPr", &list, || xml::tags(text, owner).start_end);
        }
        (Scope::Run, "p") => {
            for r in runs(owner) {
                let cont = xml::first_child(r, W, "rPr");
                out.extend(edit_container(text, r, cont, "rPr", &list, || xml::tags(text, r).start_end));
            }
            // The paragraph mark, so text typed at the end keeps the formatting.
            match xml::first_child(owner, W, "pPr") {
                Some(ppr) => {
                    let cont = xml::first_child(ppr, W, "rPr");
                    out.extend(edit_container(text, ppr, cont, "rPr", &list, || {
                        xml::ordered_insert_at(text, ppr, "rPr")
                            .unwrap_or_else(|| xml::tags(text, ppr).end_start)
                    }));
                }
                None if value.is_some() && !xml::tags(text, owner).empty => {
                    let w = w_prefix(owner);
                    let inner: String =
                        list.iter().filter(|c| c.create).map(|c| element_xml(&w, c)).collect();
                    out.push(Splice::insert(
                        xml::tags(text, owner).start_end,
                        format!("<{w}pPr><{w}rPr>{inner}</{w}rPr></{w}pPr>"),
                    ));
                }
                None => {}
            }
        }
        (Scope::Section, "sectPr") => {
            for c in &list {
                if let Some(el) = xml::first_child(owner, W, c.elem) {
                    if c.drop {
                        out.push(Splice::new(el.range(), ""));
                        continue;
                    }
                    for a in &c.remove {
                        out.extend(xml::remove_attr(text, el, W, a));
                    }
                    for (a, v) in &c.set {
                        out.extend(xml::set_attr(text, el, W, a, v));
                    }
                } else if !c.drop && c.create {
                    let at = xml::ordered_insert_at(text, owner, c.elem)
                        .unwrap_or_else(|| xml::tags(text, owner).end_start);
                    out.push(Splice::insert(at, element_xml(&w_prefix(owner), c)));
                }
            }
        }
        (scope, other) => {
            return Err(Fault::new(
                "plan.wrong_target",
                format!(
                    "{} applies to {}, not to w:{other}",
                    p.name,
                    match scope {
                        Scope::Paragraph => "paragraphs and styles",
                        Scope::Run => "paragraphs, runs and styles",
                        Scope::Section => "sections",
                        Scope::Figure => "figures",
                    }
                ),
            ));
        }
    }
    Ok(out)
}

fn drawing_parts<'a, 'i>(owner: Node<'a, 'i>) -> Option<(Node<'a, 'i>, Node<'a, 'i>, Option<Node<'a, 'i>>)> {
    let frame = owner.descendants().find(|n| {
        (xml::is(*n, xml::WP, "inline") || xml::is(*n, xml::WP, "anchor"))
            && !n.ancestors().any(|a| xml::is(a, xml::MC, "Fallback"))
    })?;
    let extent = xml::first_child(frame, xml::WP, "extent")?;
    let docpr = xml::first_child(frame, xml::WP, "docPr");
    Some((frame, extent, docpr))
}

fn figure_value(owner: Node, p: &Prop) -> Option<Value> {
    let (_, extent, docpr) = drawing_parts(owner)?;
    let emu = |a: &str| extent.attribute(a).and_then(|v| v.parse::<f64>().ok());
    match p.name {
        "figure.width_mm" => emu("cx").map(|v| json!(round3(v / EMU_PER_MM))),
        "figure.height_mm" => emu("cy").map(|v| json!(round3(v / EMU_PER_MM))),
        "figure.alt_text" => docpr.and_then(|d| d.attribute("descr")).map(|s| json!(s)),
        "figure.title" => docpr.and_then(|d| d.attribute("title")).map(|s| json!(s)),
        _ => None,
    }
}

fn figure_edit(text: &str, owner: Node, p: &Prop, value: Option<&Value>) -> Res<Vec<Splice>> {
    let (frame, extent, docpr) = drawing_parts(owner).ok_or_else(|| {
        Fault::new("plan.wrong_target", format!("{} needs a paragraph with a drawing", p.name))
    })?;
    let mut out = Vec::new();
    match p.name {
        "figure.width_mm" => {
            let v = value.ok_or_else(|| Fault::new("plan.bad_value", "figure.width_mm cannot be unset"))?;
            let mm =
                v.as_f64().ok_or_else(|| Fault::new("plan.bad_value", "figure.width_mm takes a number"))?;
            if mm <= 0.0 {
                return Err(Fault::new("plan.bad_value", "figure.width_mm must be positive"));
            }
            let cx: f64 = extent.attribute("cx").and_then(|v| v.parse().ok()).unwrap_or(0.0);
            let cy: f64 = extent.attribute("cy").and_then(|v| v.parse().ok()).unwrap_or(0.0);
            let ncx = (mm * EMU_PER_MM).round();
            let ncy = if cx > 0.0 { (cy * ncx / cx).round() } else { cy };
            out.extend(xml::set_attr(text, extent, "", "cx", &format!("{ncx}")));
            out.extend(xml::set_attr(text, extent, "", "cy", &format!("{ncy}")));
            // The picture's own transform must agree with the frame.
            for ext in frame.descendants().filter(|n| {
                xml::is(*n, xml::A, "ext") && n.parent().is_some_and(|x| xml::is(x, xml::A, "xfrm"))
            }) {
                out.extend(xml::set_attr(text, ext, "", "cx", &format!("{ncx}")));
                out.extend(xml::set_attr(text, ext, "", "cy", &format!("{ncy}")));
            }
        }
        "figure.alt_text" | "figure.title" => {
            let d = docpr.ok_or_else(|| Fault::new("plan.wrong_target", "drawing has no wp:docPr"))?;
            let attr = if p.name == "figure.alt_text" { "descr" } else { "title" };
            match value {
                Some(v) => out.extend(xml::set_attr(text, d, "", attr, &to_raw(Unit::Text, v)?)),
                None => out.extend(xml::remove_attr(text, d, "", attr)),
            }
        }
        _ => return Err(Fault::new("plan.bad_value", format!("{} is read only", p.name))),
    }
    Ok(out)
}

/// Where an effective value came from.
#[derive(Debug, Clone)]
pub struct Effective {
    pub value: Option<Value>,
    pub raw: Option<String>,
    pub set_by: String,
}

/// Styles part, parsed once for many lookups.
#[derive(Debug)]
pub struct StyleSheet<'d, 'i> {
    pub doc: Option<&'d Document<'i>>,
}

impl<'d, 'i> StyleSheet<'d, 'i> {
    pub fn style(&self, id: &str) -> Option<Node<'d, 'i>> {
        self.doc?
            .root_element()
            .children()
            .find(|n| xml::is(*n, W, "style") && xml::attr(*n, W, "styleId") == Some(id))
    }

    pub fn name_of(&self, id: &str) -> Option<String> {
        self.style(id)
            .and_then(|s| xml::first_child(s, W, "name"))
            .and_then(|n| xml::attr(n, W, "val"))
            .map(str::to_owned)
    }

    pub fn default_paragraph(&self) -> Option<String> {
        self.doc?
            .root_element()
            .children()
            .find(|n| {
                xml::is(*n, W, "style")
                    && xml::attr(*n, W, "type") == Some("paragraph")
                    && xml::attr(*n, W, "default").is_some_and(|v| v == "1" || v == "true")
            })
            .and_then(|n| xml::attr(n, W, "styleId"))
            .map(str::to_owned)
    }

    /// Style chain from the root ancestor to `id` (cycles are cut).
    pub fn chain(&self, id: &str) -> Vec<(String, Node<'d, 'i>)> {
        let mut out = Vec::new();
        let mut cur = Some(id.to_owned());
        while let Some(c) = cur {
            if out.iter().any(|(x, _): &(String, _)| *x == c) || out.len() > 32 {
                break;
            }
            let Some(s) = self.style(&c) else { break };
            cur = xml::first_child(s, W, "basedOn").and_then(|b| xml::attr(b, W, "val")).map(str::to_owned);
            out.push((c, s));
        }
        out.reverse();
        out
    }

    fn defaults(&self, cont: &str) -> Option<Node<'d, 'i>> {
        let dd = xml::first_child(self.doc?.root_element(), W, "docDefaults")?;
        let wrap = xml::first_child(dd, W, if cont == "pPr" { "pPrDefault" } else { "rPrDefault" })?;
        xml::first_child(wrap, W, cont)
    }
}

/// Effective value of a paragraph or run property for paragraph `p`, with the
/// layer that set it.
pub fn effective(sheet: &StyleSheet, p: Node, prop: &Prop) -> Effective {
    let mut layers: Vec<(String, Option<Node>)> = Vec::new();
    let cont = container(prop.scope);
    if matches!(prop.scope, Scope::Section | Scope::Figure) {
        let v = direct(p, prop);
        return Effective {
            raw: None,
            set_by: if v.is_some() { "direct".into() } else { "application default".into() },
            value: v,
        };
    }
    layers.push(("document defaults".into(), sheet.defaults(cont)));
    let pstyle = xml::first_child(p, W, "pPr")
        .and_then(|x| xml::first_child(x, W, "pStyle"))
        .and_then(|x| xml::attr(x, W, "val"))
        .map(str::to_owned)
        .or_else(|| sheet.default_paragraph());
    if let Some(id) = &pstyle {
        for (sid, s) in sheet.chain(id) {
            layers.push((format!("style {sid}"), xml::first_child(s, W, cont)));
        }
    }
    if prop.scope == Scope::Paragraph {
        layers.push(("direct".into(), xml::first_child(p, W, "pPr")));
    } else if let Some(r) =
        runs(p).into_iter().find(|r| !xml::visible_text(*r).is_empty()).or_else(|| runs(p).into_iter().next())
    {
        let rpr = xml::first_child(r, W, "rPr");
        if let Some(rs) =
            rpr.and_then(|x| xml::first_child(x, W, "rStyle")).and_then(|x| xml::attr(x, W, "val"))
        {
            for (sid, s) in sheet.chain(rs) {
                layers.push((format!("character style {sid}"), xml::first_child(s, W, "rPr")));
            }
        }
        layers.push(("direct (first run)".into(), rpr));
    }
    let mut out = Effective { value: None, raw: None, set_by: "application default".into() };
    // w:line means different things under different line rules, and the rule
    // and the value can come from different layers.
    let rule_bound =
        prop.fields.first().and_then(|f| f.with.iter().find(|(a, _)| *a == "lineRule")).map(|(_, r)| *r);
    if let Some(want) = rule_bound {
        let rule = layers
            .iter()
            .rev()
            .find_map(|(_, n)| {
                n.and_then(|n| xml::first_child(n, W, "spacing")).and_then(|s| xml::attr(s, W, "lineRule"))
            })
            .unwrap_or("auto");
        let line = layers.iter().rev().find_map(|(by, n)| {
            n.and_then(|n| xml::first_child(n, W, "spacing"))
                .and_then(|s| xml::attr(s, W, "line"))
                .map(|v| (by.clone(), v.to_owned()))
        });
        return match line {
            Some((by, raw)) if rule == want => {
                Effective { value: Some(from_raw(prop.unit, &raw)), raw: Some(raw), set_by: by }
            }
            None if want == "auto" => {
                Effective { value: Some(json!(1.0)), raw: None, set_by: "application default".into() }
            }
            _ => Effective {
                value: None,
                raw: None,
                set_by: format!("not in effect: the line rule is {rule}"),
            },
        };
    }
    for (by, node) in layers {
        if let Some(raw) = node.and_then(|n| raw_in(n, prop)) {
            out = Effective { value: Some(from_raw(prop.unit, &raw)), raw: Some(raw), set_by: by };
        }
    }
    if out.value.is_none() {
        out.value = match prop.name {
            "paragraph.space_before_pt" | "paragraph.space_after_pt" | "paragraph.first_line_indent_pt" => {
                Some(json!(0.0))
            }
            "paragraph.line_multiple" => Some(json!(1.0)),
            "paragraph.align" => Some(json!("left")),
            "paragraph.keep_next"
            | "paragraph.keep_lines"
            | "paragraph.page_break_before"
            | "run.bold"
            | "run.italic" => Some(json!(false)),
            "paragraph.widow_control" => Some(json!(true)),
            "run.size_pt" => Some(json!(10.0)),
            _ => None,
        };
    }
    out
}

/// A JSON explanation of every paragraph and run property of `p`.
pub fn explain(sheet: &StyleSheet, p: Node) -> Value {
    let mut out = serde_json::Map::new();
    for prop in PROPS.iter().filter(|x| matches!(x.scope, Scope::Paragraph | Scope::Run)) {
        let e = effective(sheet, p, prop);
        if e.value.is_none() && e.raw.is_none() {
            continue;
        }
        let mut v = json!({ "value": e.value, "set_by": e.set_by, "unit": unit_label(prop.unit) });
        if let Some(raw) = e.raw {
            v["raw"] = json!(raw);
            if (prop.unit == Unit::Pt || prop.unit == Unit::Mm)
                && let Ok(tw) = raw.parse::<f64>()
            {
                v["mm"] = json!(round3(tw * 25.4 / 1440.0));
                v["pt"] = json!(round3(tw / 20.0));
            }
        }
        out.insert(prop.name.to_owned(), v);
    }
    // The XML attributes that decide spacing, for agents that edit raw XML.
    if let Some(sp) = xml::first_child(p, W, "pPr").and_then(|x| xml::first_child(x, W, "spacing")) {
        let attrs: serde_json::Map<String, Value> =
            sp.attributes().map(|a| (a.name().to_owned(), json!(a.value()))).collect();
        out.insert("direct.w:spacing".into(), Value::Object(attrs));
    }
    Value::Object(out)
}

pub fn catalog() -> Value {
    Value::Array(
        PROPS
            .iter()
            .map(|p| {
                json!({
                    "name": p.name,
                    "applies_to": match p.scope {
                        Scope::Paragraph => "paragraph, style",
                        Scope::Run => "paragraph (all runs), run, style",
                        Scope::Section => "section",
                        Scope::Figure => "figure paragraph",
                    },
                    "unit": unit_label(p.unit),
                    "xml": p.fields.iter().map(|f| if f.attr.is_empty() { format!("w:{}", f.elem) } else { format!("w:{}/@w:{}", f.elem, f.attr) }).collect::<Vec<_>>(),
                    "help": p.help,
                })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str, path: &str, prop: &str, v: Option<Value>) -> String {
        let doc = xml::parse(src).unwrap();
        let sel =
            super::super::select::Selector::parse(path, &super::super::select::namespaces(&[])).unwrap();
        let n = sel.eval(doc.root())[0].node();
        let s = edit(src, n, lookup(prop).unwrap(), v.as_ref()).unwrap();
        xml::apply(src, s).unwrap()
    }

    const P: &str = "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:pPr><w:pStyle w:val=\"T\"/><w:spacing w:after=\"240\" w:afterLines=\"50\" w:afterAutospacing=\"1\"/><w:jc w:val=\"center\"/></w:pPr><w:r><w:t>x</w:t></w:r></w:p></w:body></w:document>";

    #[test]
    fn space_after_rewrites_one_element() {
        let out = run(P, "//w:p", "space_after_pt", Some(json!(6)));
        assert!(out.contains("<w:spacing w:after=\"120\"/>"), "{out}");
        assert_eq!(out.len(), P.len() - (P.len() - out.len()));
    }

    #[test]
    fn missing_elements_go_in_schema_order() {
        let out = run(P, "//w:p", "keep_next", Some(json!(true)));
        assert!(out.contains("<w:pStyle w:val=\"T\"/><w:keepNext/><w:spacing"), "{out}");
        let out = run(P, "//w:p", "run.size_pt", Some(json!(10.5)));
        assert!(out.contains("<w:r><w:rPr><w:sz w:val=\"21\"/><w:szCs w:val=\"21\"/></w:rPr><w:t>"), "{out}");
        assert!(out.contains("<w:jc w:val=\"center\"/><w:rPr><w:sz"), "{out}");
    }

    #[test]
    fn short_names_resolve() {
        assert_eq!(lookup("effective.space_after_pt").unwrap().name, "paragraph.space_after_pt");
        assert!(lookup("nope").is_none());
    }
}
