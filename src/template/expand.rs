//! Expands template components into a small paragraph tree.
//!
//! Text uses `{path}` or `{path|filter|filter:arg}` variables, resolved
//! against the project values (a TOML tree) and loop variables. Inline
//! markup is limited to `**bold**`, `*italic*`, `^{sup}` and `_{sub}`.
//! Conditions are `path`, `!path`, `path.len OP N` or `path == "text"`.
//! Iteration is bounded by the item's `max`; exceeding it is an error that
//! names the template line, never a silent cut.

use std::collections::BTreeMap;

use serde::Serialize;
use toml::Value;

use super::{Item, Spec, Template};

/// One rendered run of a paragraph.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Run {
    pub text: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bold: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sup: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sub: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Node {
    Para {
        /// Stable semantic id, such as `cover.core_paper.title`.
        id: String,
        role: String,
        style: String,
        runs: Vec<Run>,
    },
    Spacer {
        id: String,
        height_pt: f64,
    },
    /// A named slot the caller fills (for example `toc`).
    Slot {
        name: String,
    },
}

impl Node {
    pub fn id(&self) -> &str {
        match self {
            Node::Para { id, .. } | Node::Spacer { id, .. } => id,
            Node::Slot { name } => name,
        }
    }

    pub fn text(&self) -> String {
        match self {
            Node::Para { runs, .. } => runs.iter().map(|r| r.text.as_str()).collect(),
            _ => String::new(),
        }
    }
}

/// A component expanded for one project.
#[derive(Debug, Clone, Serialize)]
pub struct Expanded {
    pub component: String,
    pub own_page: bool,
    pub max_pages: Option<usize>,
    /// Centred on its page (only with `own_page`).
    pub centered: bool,
    pub nodes: Vec<Node>,
}

/// Expands a component; `values` holds `meta`, `papers` and other project data.
pub fn component(template: &Template, name: &str, values: &Value) -> Result<Option<Expanded>, String> {
    let Some(c) = template.spec.components.get(name) else {
        return Err(format!("unknown component {name}"));
    };
    let scope = Scope { values, locals: BTreeMap::new() };
    if let Some(w) = &c.when
        && !Condition::parse(w)?.eval(&scope)
    {
        return Ok(None);
    }
    let mut out = Vec::new();
    let mut counter = Counter::default();
    items(&template.spec, &c.items, &scope, name, &mut out, &mut counter, 0)?;
    Ok(Some(Expanded {
        component: name.to_owned(),
        own_page: c.own_page,
        max_pages: c.max_pages,
        centered: c.own_page && c.vertical.as_deref() == Some("center"),
        nodes: out,
    }))
}

#[derive(Default)]
struct Counter(BTreeMap<String, usize>);

impl Counter {
    /// Ids are `component.role`, numbered when a role repeats.
    fn id(&mut self, base: &str) -> String {
        let n = self.0.entry(base.to_owned()).or_insert(0);
        *n += 1;
        if *n == 1 { base.to_owned() } else { format!("{base}.{n}") }
    }
}

struct Scope<'a> {
    values: &'a Value,
    locals: BTreeMap<String, Value>,
}

impl Scope<'_> {
    fn lookup(&self, path: &str) -> Option<Value> {
        let mut parts = path.split('.');
        let head = parts.next()?;
        let mut cur = match self.locals.get(head) {
            Some(v) => v.clone(),
            None => self.values.get(head)?.clone(),
        };
        for p in parts {
            cur = match (&cur, p) {
                (Value::Array(a), "len") => Value::Integer(a.len() as i64),
                (Value::String(s), "len") => Value::Integer(s.chars().count() as i64),
                (Value::Array(a), i) if i.parse::<usize>().is_ok() => {
                    a.get(i.parse::<usize>().ok()?)?.clone()
                }
                (Value::Table(t), k) => t.get(k)?.clone(),
                _ => return None,
            };
        }
        Some(cur)
    }
}

const MAX_NODES: usize = 2000;

#[allow(clippy::too_many_arguments)]
fn items(
    spec: &Spec,
    list: &[Item],
    scope: &Scope<'_>,
    prefix: &str,
    out: &mut Vec<Node>,
    counter: &mut Counter,
    depth: usize,
) -> Result<(), String> {
    if depth > 6 {
        return Err(format!("{prefix}: components nest deeper than 6 levels"));
    }
    for item in list {
        if out.len() > MAX_NODES {
            return Err(format!("{prefix}: expansion produced more than {MAX_NODES} paragraphs"));
        }
        if let Some(w) = &item.when
            && !Condition::parse(w)?.eval(scope)
        {
            continue;
        }
        let role = item.role.clone().unwrap_or_else(|| item.kind.clone());
        match item.kind.as_str() {
            "para" => {
                let text = interpolate(item.text.as_deref().unwrap_or(""), scope)?;
                out.push(Node::Para {
                    id: counter.id(&format!("{prefix}.{role}")),
                    role: role.clone(),
                    style: item.style.clone().unwrap_or_else(|| "Normal".into()),
                    runs: markup(&text),
                });
            }
            "fields" => {
                for [label, value] in &item.rows {
                    let value = interpolate(value, scope)?;
                    if value.trim().is_empty() {
                        continue;
                    }
                    let label = interpolate(label, scope)?;
                    let mut runs = markup(&label);
                    runs.extend(markup(&value));
                    out.push(Node::Para {
                        id: counter.id(&format!("{prefix}.{role}")),
                        role: role.clone(),
                        style: item.style.clone().unwrap_or_else(|| "Normal".into()),
                        runs,
                    });
                }
            }
            "spacer" => {
                let h = item.height.map_or(12.0, |l| l.pt(12.0));
                out.push(Node::Spacer { id: counter.id(&format!("{prefix}.spacer")), height_pt: h });
            }
            "slot" => out.push(Node::Slot { name: item.name.clone().unwrap_or_default() }),
            "each" => {
                let over = item.over.as_deref().unwrap_or_default();
                let var = item.var.as_deref().unwrap_or("item");
                let max = item.max.unwrap_or(0);
                let list = match scope.lookup(over) {
                    Some(Value::Array(a)) => a,
                    None => Vec::new(),
                    Some(_) => return Err(format!("{prefix}: {over} is not a list")),
                };
                if list.len() > max {
                    return Err(format!(
                        "{prefix}: {over} has {} entries, the template allows {max}",
                        list.len()
                    ));
                }
                for (i, v) in list.into_iter().enumerate() {
                    let mut locals = scope.locals.clone();
                    locals.insert(var.to_owned(), v);
                    locals.insert("loop".to_owned(), loop_value(i));
                    let inner = Scope { values: scope.values, locals };
                    let p =
                        if role == "each" { format!("{prefix}.{var}") } else { format!("{prefix}.{role}") };
                    let p = if i == 0 { p } else { format!("{p}{}", i + 1) };
                    items(spec, &item.items, &inner, &p, out, counter, depth + 1)?;
                }
            }
            "use" => {
                let name = item.name.as_deref().unwrap_or_default();
                let c = spec.components.get(name).ok_or_else(|| format!("unknown component {name}"))?;
                items(spec, &c.items, scope, prefix, out, counter, depth + 1)?;
            }
            other => return Err(format!("{prefix}: unknown item kind {other}")),
        }
    }
    Ok(())
}

fn loop_value(i: usize) -> Value {
    let mut t = toml::Table::new();
    t.insert("index".into(), Value::Integer(i as i64));
    t.insert("number".into(), Value::Integer(i as i64 + 1));
    t.insert("first".into(), Value::Boolean(i == 0));
    Value::Table(t)
}

/// Replaces `{path|filter}` variables. `{{` and `}}` are literal braces.
/// `^{...}` and `_{...}` are markup and pass through for [`markup`].
fn interpolate(text: &str, scope: &Scope<'_>) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if let Some(t) = tail.strip_prefix("{{") {
            out.push('{');
            rest = t;
            continue;
        }
        if let Some(t) = tail.strip_prefix("}}") {
            out.push('}');
            rest = t;
            continue;
        }
        if tail.starts_with('}') || out.ends_with('^') || out.ends_with('_') {
            // Markup brace or a stray closing brace.
            out.push(tail.as_bytes()[0] as char);
            rest = &tail[1..];
            continue;
        }
        let end = tail.find('}').ok_or_else(|| format!("unclosed variable in {text:?}"))?;
        let expr = &tail[1..end];
        out.push_str(&evaluate(expr, scope)?);
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn evaluate(expr: &str, scope: &Scope<'_>) -> Result<String, String> {
    let mut parts = split_filters(expr).into_iter();
    let path = parts.next().unwrap_or_default();
    let path = path.trim();
    let mut value = if let Some(lit) = path.strip_prefix('"').and_then(|p| p.strip_suffix('"')) {
        Some(Value::String(lit.to_owned()))
    } else {
        scope.lookup(path)
    };
    for filter in parts {
        let filter = filter.trim();
        let (name, arg) = match filter.split_once(':') {
            Some((n, a)) => (n.trim(), Some(unquote(a.trim()))),
            None => (filter, None),
        };
        value = apply(name, arg.as_deref(), value)?;
    }
    Ok(value.map(|v| display(&v)).unwrap_or_default())
}

fn split_filters(expr: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    for c in expr.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                out.last_mut().unwrap().push(c);
            }
            '|' if !quoted => out.push(String::new()),
            _ => out.last_mut().unwrap().push(c),
        }
    }
    out
}

fn unquote(s: &str) -> String {
    s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(s).to_owned()
}

pub fn display(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Integer(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        Value::Boolean(b) => b.to_string(),
        Value::Datetime(d) => d.to_string(),
        Value::Array(a) => a.iter().map(display).collect::<Vec<_>>().join(", "),
        Value::Table(_) => String::new(),
    }
}

fn apply(name: &str, arg: Option<&str>, value: Option<Value>) -> Result<Option<Value>, String> {
    Ok(match name {
        "default" => match value {
            Some(v) if !display(&v).is_empty() => Some(v),
            _ => Some(Value::String(arg.unwrap_or("").to_owned())),
        },
        "upper" => value.map(|v| Value::String(display(&v).to_uppercase())),
        "join" => value.map(|v| match v {
            Value::Array(a) => {
                Value::String(a.iter().map(display).collect::<Vec<_>>().join(arg.unwrap_or(", ")))
            }
            v => v,
        }),
        "prefix" => value.and_then(|v| {
            let s = display(&v);
            (!s.is_empty()).then(|| Value::String(format!("{}{s}", arg.unwrap_or(""))))
        }),
        "suffix" => value.and_then(|v| {
            let s = display(&v);
            (!s.is_empty()).then(|| Value::String(format!("{s}{}", arg.unwrap_or(""))))
        }),
        // Authors with superscript affiliation numbers: `Ada^{1,2}, Bo^{3}`.
        "authors" => value.map(|v| Value::String(authors(&v))),
        // Numbered affiliations: `^{1}Univ A; ^{2}Lab B`.
        "affiliations" => value.map(|v| match v {
            Value::Array(a) => Value::String(
                a.iter()
                    .enumerate()
                    .map(|(i, x)| format!("^{{{}}}{}", i + 1, display(x)))
                    .collect::<Vec<_>>()
                    .join(arg.unwrap_or("; ")),
            ),
            v => v,
        }),
        "gbt" => value.map(|v| Value::String(crate::biblio::gbt_record(&v))),
        other => return Err(format!("unknown filter {other:?}")),
    })
}

fn authors(v: &Value) -> String {
    let Value::Array(list) = v else { return display(v) };
    list.iter()
        .map(|a| match a {
            Value::Table(t) => {
                let name = t.get("name").map(display).unwrap_or_default();
                let aff: Vec<String> = match t.get("affiliations") {
                    Some(Value::Array(x)) => x.iter().map(display).collect(),
                    Some(x) => vec![display(x)],
                    None => vec![],
                };
                let mark =
                    if t.get("corresponding").and_then(Value::as_bool) == Some(true) { "*" } else { "" };
                if aff.is_empty() {
                    format!("{name}{mark}")
                } else {
                    format!("{name}^{{{}{mark}}}", aff.join(","))
                }
            }
            other => display(other),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Splits `**bold**`, `*italic*`, `^{sup}` and `_{sub}` into runs.
pub fn markup(text: &str) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut cur = Run::default();
    let (mut bold, mut italic) = (false, false);
    let mut chars = text.char_indices().peekable();
    let push = |runs: &mut Vec<Run>, cur: &mut Run| {
        if !cur.text.is_empty() {
            runs.push(std::mem::take(cur));
        }
    };
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                if let Some((_, n)) = chars.next() {
                    cur.text.push(n);
                }
            }
            '*' if text[i..].starts_with("**") => {
                chars.next();
                push(&mut runs, &mut cur);
                bold = !bold;
                cur = Run { bold, italic, ..Run::default() };
            }
            '*' => {
                push(&mut runs, &mut cur);
                italic = !italic;
                cur = Run { bold, italic, ..Run::default() };
            }
            '^' | '_' if text[i + 1..].starts_with('{') => {
                if let Some(end) = text[i + 2..].find('}') {
                    push(&mut runs, &mut cur);
                    let inner = &text[i + 2..i + 2 + end];
                    runs.push(Run { text: inner.to_owned(), bold, italic, sup: c == '^', sub: c == '_' });
                    while chars.peek().is_some_and(|(j, _)| *j <= i + 2 + end) {
                        chars.next();
                    }
                    cur = Run { bold, italic, ..Run::default() };
                } else {
                    cur.text.push(c);
                }
            }
            _ => cur.text.push(c),
        }
    }
    push(&mut runs, &mut cur);
    runs
}

/// A template condition.
#[derive(Debug, Clone, PartialEq)]
pub enum Condition {
    Present(String),
    Absent(String),
    Compare { path: String, op: Op, value: CmpValue },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CmpValue {
    Number(f64),
    Text(String),
}

impl Condition {
    pub fn parse(text: &str) -> Result<Self, String> {
        let t = text.trim();
        for (sym, op) in
            [("==", Op::Eq), ("!=", Op::Ne), ("<=", Op::Le), (">=", Op::Ge), ("<", Op::Lt), (">", Op::Gt)]
        {
            if let Some((l, r)) = t.split_once(sym) {
                let path = l.trim().to_owned();
                check_path(&path)?;
                let r = r.trim();
                let value = if let Some(s) = r.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                    CmpValue::Text(s.to_owned())
                } else {
                    CmpValue::Number(
                        r.parse().map_err(|_| format!("{r:?} is neither a number nor a quoted text"))?,
                    )
                };
                return Ok(Self::Compare { path, op, value });
            }
        }
        if let Some(p) = t.strip_prefix('!') {
            check_path(p.trim())?;
            return Ok(Self::Absent(p.trim().to_owned()));
        }
        check_path(t)?;
        Ok(Self::Present(t.to_owned()))
    }

    fn eval(&self, scope: &Scope<'_>) -> bool {
        let present = |p: &str| scope.lookup(p).is_some_and(|v| truthy(&v));
        match self {
            Self::Present(p) => present(p),
            Self::Absent(p) => !present(p),
            Self::Compare { path, op, value } => {
                let v = scope.lookup(path);
                let ord = match (v, value) {
                    (Some(Value::Integer(i)), CmpValue::Number(n)) => (i as f64).partial_cmp(n),
                    (Some(Value::Float(f)), CmpValue::Number(n)) => f.partial_cmp(n),
                    (Some(v), CmpValue::Text(t)) => Some(display(&v).as_str().cmp(t.as_str())),
                    (None, CmpValue::Number(n)) => 0f64.partial_cmp(n),
                    (None, CmpValue::Text(t)) => Some("".cmp(t.as_str())),
                    _ => None,
                };
                let Some(ord) = ord else { return false };
                use std::cmp::Ordering::*;
                match op {
                    Op::Eq => ord == Equal,
                    Op::Ne => ord != Equal,
                    Op::Lt => ord == Less,
                    Op::Le => ord != Greater,
                    Op::Gt => ord == Greater,
                    Op::Ge => ord != Less,
                }
            }
        }
    }
}

fn check_path(p: &str) -> Result<(), String> {
    if !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-') {
        Ok(())
    } else {
        Err(format!("{p:?} is not a value path"))
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::String(s) => !s.trim().is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Boolean(b) => *b,
        Value::Integer(i) => *i != 0,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(v: &Value) -> Scope<'_> {
        Scope { values: v, locals: BTreeMap::new() }
    }

    #[test]
    fn interpolation_filters_and_markup() {
        let v: Value = toml::from_str(
            r#"
            [meta]
            title = "T"
            [[papers]]
            title = "P"
            affiliations = ["A", "B"]
            authors = [{ name = "Ada", affiliations = [1, 2] }, { name = "Bo", affiliations = [2] }]
            "#,
        )
        .unwrap();
        let s = scope(&v);
        assert_eq!(interpolate("{meta.title} / {meta.x|default:\"-\"}", &s).unwrap(), "T / -");
        assert_eq!(interpolate("{papers.0.authors|authors}", &s).unwrap(), "Ada^{1,2}, Bo^{2}");
        let runs = markup("**A**b^{1}");
        assert_eq!(runs.len(), 3);
        assert!(runs[0].bold && runs[2].sup && runs[2].text == "1");
        assert!(!Condition::parse("papers.len > 1").unwrap().eval(&s));
        assert!(Condition::parse("papers.len == 1").unwrap().eval(&s));
        assert!(Condition::parse("!meta.doi").unwrap().eval(&s));
        assert!(Condition::parse("rm -rf").is_err());
    }
}
