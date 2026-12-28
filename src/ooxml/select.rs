//! A namespace-aware structural selector language (a small XPath subset).
//!
//! ```text
//! /w:document/w:body/w:p[3]
//! //w:p[w:pPr/w:pStyle/@w:val='Heading1']
//! //w:p[contains(., 'threat model')][1]
//! //w:sectPr[last()]/w:pgMar/@w:top
//! ```
//!
//! Prefixes are resolved through the caller's map (the well-known OOXML
//! prefixes by default), never through the document, so a part written with
//! `<ns0:p>` matches `w:p`. Positions count within the result of one step for
//! one context node, in document order; `//w:p[2]` is the second paragraph in
//! the whole part, not the second child of each parent.

use roxmltree::Node;

use super::xml;

#[derive(Debug, Clone, PartialEq)]
pub struct Selector {
    absolute: bool,
    steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
struct Step {
    deep: bool,
    test: Test,
    preds: Vec<Pred>,
}

#[derive(Debug, Clone, PartialEq)]
enum Test {
    SelfNode,
    Parent,
    Text,
    Attr(Name),
    Elem(Name),
}

#[derive(Debug, Clone, PartialEq)]
enum Name {
    Any,
    AnyIn(String),
    Exact(Option<String>, String),
}

#[derive(Debug, Clone, PartialEq)]
enum Pred {
    Index(usize),
    Last,
    Expr(Expr),
}

#[derive(Debug, Clone, PartialEq)]
enum Expr {
    Or(Vec<Expr>),
    And(Vec<Expr>),
    Not(Box<Expr>),
    Exists(Selector),
    Cmp(Selector, bool, String),
    Func(Func, Selector, String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Func {
    Contains,
    StartsWith,
    EndsWith,
}

/// What a selector found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit<'a, 'i> {
    Element(Node<'a, 'i>),
    Attribute(Node<'a, 'i>, &'a str, Option<&'a str>),
    Text(Node<'a, 'i>),
}

impl<'a, 'i> Hit<'a, 'i> {
    pub fn node(&self) -> Node<'a, 'i> {
        match *self {
            Hit::Element(n) | Hit::Attribute(n, ..) | Hit::Text(n) => n,
        }
    }

    pub fn value(&self) -> String {
        match *self {
            Hit::Element(n) => string_value(n),
            Hit::Attribute(n, local, ns) => attr_value(n, local, ns).unwrap_or_default().to_owned(),
            Hit::Text(n) => n.text().unwrap_or("").to_owned(),
        }
    }
}

fn attr_value<'a>(n: Node<'a, '_>, local: &str, ns: Option<&str>) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == local && a.namespace() == ns).map(|a| a.value())
}

/// Visible text for WordprocessingML and math, all text otherwise.
pub fn string_value(n: Node) -> String {
    let ns = n.tag_name().namespace();
    if ns == Some(xml::W) || ns == Some(xml::M) {
        xml::visible_text(n)
    } else {
        n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect()
    }
}

/// Prefix bindings for selectors: the known ones plus the caller's.
pub fn namespaces(extra: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> =
        xml::KNOWN.iter().map(|(p, u)| ((*p).to_owned(), (*u).to_owned())).collect();
    for (p, u) in extra {
        out.retain(|(q, _)| q != p);
        out.push((p.clone(), u.clone()));
    }
    out
}

impl Selector {
    pub fn parse(src: &str, ns: &[(String, String)]) -> Result<Self, String> {
        let mut p = Parser { s: src.as_bytes(), src, i: 0, ns };
        let sel = p.selector()?;
        p.ws();
        if p.i != p.s.len() {
            return Err(format!("unexpected {:?} at offset {} in selector", &src[p.i..], p.i));
        }
        if sel.steps.is_empty() {
            return Err("empty selector".into());
        }
        Ok(sel)
    }

    /// Evaluate against a context node (the document root for absolute paths).
    pub fn eval<'a, 'i>(&self, ctx: Node<'a, 'i>) -> Vec<Hit<'a, 'i>> {
        let start = if self.absolute { ctx.document().root() } else { ctx };
        let mut current = vec![Hit::Element(start)];
        for (k, step) in self.steps.iter().enumerate() {
            let mut next: Vec<Hit> = Vec::new();
            for h in &current {
                let Hit::Element(n) = *h else { continue };
                let mut found = step.candidates(n);
                for p in &step.preds {
                    found = p.filter(found);
                }
                for f in found {
                    if !next.contains(&f) {
                        next.push(f);
                    }
                }
            }
            if k + 1 < self.steps.len() {
                next.retain(|h| matches!(h, Hit::Element(_)));
            }
            current = next;
        }
        // Absolute paths never return the document root itself.
        current.retain(|h| !matches!(h, Hit::Element(n) if n.is_root()));
        current
    }
}

impl Step {
    fn candidates<'a, 'i>(&self, n: Node<'a, 'i>) -> Vec<Hit<'a, 'i>> {
        match &self.test {
            Test::SelfNode => vec![Hit::Element(n)],
            Test::Parent => n.parent().map(Hit::Element).into_iter().collect(),
            Test::Text => {
                let it: Box<dyn Iterator<Item = Node>> =
                    if self.deep { Box::new(n.descendants().skip(1)) } else { Box::new(n.children()) };
                it.filter(|c| c.is_text()).map(Hit::Text).collect()
            }
            Test::Attr(name) => {
                let owners: Vec<Node> =
                    if self.deep { n.descendants().filter(|d| d.is_element()).collect() } else { vec![n] };
                let mut out = Vec::new();
                for o in owners {
                    for a in o.attributes() {
                        if name.matches(a.namespace(), a.name()) {
                            out.push(Hit::Attribute(o, a.name(), a.namespace()));
                        }
                    }
                }
                out
            }
            Test::Elem(name) => {
                let it: Box<dyn Iterator<Item = Node>> =
                    if self.deep { Box::new(n.descendants().skip(1)) } else { Box::new(n.children()) };
                it.filter(|c| c.is_element() && name.matches(c.tag_name().namespace(), c.tag_name().name()))
                    .map(Hit::Element)
                    .collect()
            }
        }
    }
}

impl Name {
    fn matches(&self, ns: Option<&str>, local: &str) -> bool {
        match self {
            Name::Any => true,
            Name::AnyIn(u) => ns == Some(u.as_str()),
            Name::Exact(u, l) => l == local && ns == u.as_deref(),
        }
    }
}

impl Pred {
    fn filter<'a, 'i>(&self, found: Vec<Hit<'a, 'i>>) -> Vec<Hit<'a, 'i>> {
        match self {
            Pred::Index(i) => found.get(i - 1).copied().into_iter().collect(),
            Pred::Last => found.last().copied().into_iter().collect(),
            Pred::Expr(e) => found.into_iter().filter(|h| e.test(*h)).collect(),
        }
    }
}

impl Expr {
    fn test(&self, h: Hit) -> bool {
        let ctx = h.node();
        match self {
            Expr::Or(v) => v.iter().any(|e| e.test(h)),
            Expr::And(v) => v.iter().all(|e| e.test(h)),
            Expr::Not(e) => !e.test(h),
            Expr::Exists(s) => !values(s, h, ctx).is_empty(),
            Expr::Cmp(s, eq, lit) => {
                let vals = values(s, h, ctx);
                if *eq { vals.iter().any(|v| v == lit) } else { vals.iter().any(|v| v != lit) }
            }
            Expr::Func(f, s, lit) => values(s, h, ctx).iter().any(|v| match f {
                Func::Contains => v.contains(lit.as_str()),
                Func::StartsWith => v.starts_with(lit.as_str()),
                Func::EndsWith => v.ends_with(lit.as_str()),
            }),
        }
    }
}

fn values(s: &Selector, h: Hit, ctx: Node) -> Vec<String> {
    if s.steps.len() == 1 && s.steps[0].test == Test::SelfNode && s.steps[0].preds.is_empty() {
        return vec![h.value()];
    }
    s.eval(ctx).iter().map(Hit::value).collect()
}

struct Parser<'s> {
    s: &'s [u8],
    src: &'s str,
    i: usize,
    ns: &'s [(String, String)],
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn eat(&mut self, t: &str) -> bool {
        self.ws();
        if self.src[self.i..].starts_with(t) {
            self.i += t.len();
            true
        } else {
            false
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn selector(&mut self) -> Result<Selector, String> {
        self.ws();
        let mut steps = Vec::new();
        let mut absolute = false;
        let mut deep = false;
        if self.eat("//") {
            absolute = true;
            deep = true;
        } else if self.eat("/") {
            absolute = true;
        }
        loop {
            let mut step = self.step()?;
            step.deep = deep;
            steps.push(step);
            self.ws();
            if self.src[self.i..].starts_with("//") {
                self.i += 2;
                deep = true;
            } else if self.peek() == Some(b'/') {
                self.i += 1;
                deep = false;
            } else {
                break;
            }
        }
        Ok(Selector { absolute, steps })
    }

    fn step(&mut self) -> Result<Step, String> {
        self.ws();
        let test = if self.eat("..") {
            Test::Parent
        } else if self.eat(".") {
            Test::SelfNode
        } else if self.eat("text()") {
            Test::Text
        } else if self.eat("@") {
            Test::Attr(self.name(true)?)
        } else {
            Test::Elem(self.name(false)?)
        };
        let mut preds = Vec::new();
        while self.eat("[") {
            preds.push(self.pred()?);
            if !self.eat("]") {
                return Err(format!("expected ] at offset {}", self.i));
            }
        }
        Ok(Step { deep: false, test, preds })
    }

    fn ident(&mut self) -> String {
        let start = self.i;
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_alphanumeric() || matches!(self.s[self.i], b'_' | b'-' | b'.'))
        {
            self.i += 1;
        }
        self.src[start..self.i].to_owned()
    }

    fn name(&mut self, attr: bool) -> Result<Name, String> {
        self.ws();
        if self.eat("*") {
            return Ok(Name::Any);
        }
        if self.src[self.i..].starts_with("Q{") {
            let close = self.src[self.i..].find('}').ok_or("unterminated Q{")? + self.i;
            let uri = self.src[self.i + 2..close].to_owned();
            self.i = close + 1;
            if self.eat("*") {
                return Ok(Name::AnyIn(uri));
            }
            return Ok(Name::Exact(Some(uri), self.ident()));
        }
        let first = self.ident();
        if first.is_empty() {
            return Err(format!("expected a name at offset {}", self.i));
        }
        if self.peek() == Some(b':') {
            self.i += 1;
            let uri = self
                .ns
                .iter()
                .find(|(p, _)| *p == first)
                .map(|(_, u)| u.clone())
                .ok_or_else(|| format!("unbound prefix {first:?} in selector"))?;
            if self.eat("*") {
                return Ok(Name::AnyIn(uri));
            }
            let local = self.ident();
            return Ok(Name::Exact(Some(uri), local));
        }
        // Unprefixed element names are in no namespace, like XPath 1.0.
        let _ = attr;
        Ok(Name::Exact(None, first))
    }

    fn pred(&mut self) -> Result<Pred, String> {
        self.ws();
        if self.eat("last()") {
            return Ok(Pred::Last);
        }
        if self.peek().is_some_and(|c| c.is_ascii_digit()) {
            let n = self.ident();
            let n: usize = n.parse().map_err(|_| format!("bad position {n}"))?;
            if n == 0 {
                return Err("positions start at 1".into());
            }
            return Ok(Pred::Index(n));
        }
        Ok(Pred::Expr(self.or()?))
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut v = vec![self.and()?];
        while self.keyword("or") {
            v.push(self.and()?);
        }
        Ok(if v.len() == 1 { v.pop().unwrap_or(Expr::And(Vec::new())) } else { Expr::Or(v) })
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut v = vec![self.unary()?];
        while self.keyword("and") {
            v.push(self.unary()?);
        }
        Ok(if v.len() == 1 { v.pop().unwrap_or(Expr::And(Vec::new())) } else { Expr::And(v) })
    }

    fn keyword(&mut self, k: &str) -> bool {
        self.ws();
        let rest = &self.src[self.i..];
        if rest.starts_with(k)
            && rest[k.len()..]
                .starts_with(|c: char| c.is_whitespace() || c == '(' || c == '.' || c == '@' || c == '\'')
        {
            self.i += k.len();
            true
        } else {
            false
        }
    }

    fn unary(&mut self) -> Result<Expr, String> {
        self.ws();
        if self.eat("not(") {
            let e = self.or()?;
            if !self.eat(")") {
                return Err("expected ) after not(".into());
            }
            return Ok(Expr::Not(Box::new(e)));
        }
        for (name, f) in [
            ("contains(", Func::Contains),
            ("starts-with(", Func::StartsWith),
            ("ends-with(", Func::EndsWith),
        ] {
            if self.eat(name) {
                let s = self.selector()?;
                if !self.eat(",") {
                    return Err(format!("expected , in {name}"));
                }
                let lit = self.literal()?;
                if !self.eat(")") {
                    return Err(format!("expected ) to close {name}"));
                }
                return Ok(Expr::Func(f, s, lit));
            }
        }
        if self.eat("(") {
            let e = self.or()?;
            if !self.eat(")") {
                return Err("expected )".into());
            }
            return Ok(e);
        }
        let s = self.selector()?;
        if self.eat("!=") {
            return Ok(Expr::Cmp(s, false, self.literal()?));
        }
        if self.eat("=") {
            return Ok(Expr::Cmp(s, true, self.literal()?));
        }
        Ok(Expr::Exists(s))
    }

    fn literal(&mut self) -> Result<String, String> {
        self.ws();
        match self.peek() {
            Some(q @ (b'\'' | b'"')) => {
                let close = self.src[self.i + 1..].find(q as char).ok_or("unterminated string")? + self.i + 1;
                let v = self.src[self.i + 1..close].to_owned();
                self.i = close + 1;
                Ok(v)
            }
            Some(c) if c.is_ascii_digit() || c == b'-' => {
                let start = self.i;
                self.i += 1;
                while self.peek().is_some_and(|c| c.is_ascii_digit() || c == b'.') {
                    self.i += 1;
                }
                Ok(self.src[start..self.i].to_owned())
            }
            _ => Err(format!("expected a quoted string at offset {}", self.i)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ns() -> Vec<(String, String)> {
        namespaces(&[])
    }

    const DOC: &str = r#"<z:document xmlns:z="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><z:body>
<z:p><z:pPr><z:pStyle z:val="Heading1"/></z:pPr><z:r><z:t>Intro</z:t></z:r></z:p>
<z:p><z:r><z:t>Threat </z:t></z:r><z:r><z:t>model</z:t></z:r></z:p>
<z:p><z:pPr><z:pStyle z:val="Heading1"/></z:pPr><z:r><z:t>Method</z:t></z:r></z:p>
<z:sectPr><z:pgMar z:top="1440"/></z:sectPr></z:body></z:document>"#;

    #[test]
    fn renamed_prefixes_match_by_uri() {
        let doc = xml::parse(DOC).unwrap();
        let s = Selector::parse("//w:p[w:pPr/w:pStyle/@w:val='Heading1']", &ns()).unwrap();
        let hits = s.eval(doc.root());
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[1].value(), "Method");
    }

    #[test]
    fn text_across_runs_and_positions() {
        let doc = xml::parse(DOC).unwrap();
        let s = Selector::parse("//w:p[contains(., 'Threat model')]", &ns()).unwrap();
        assert_eq!(s.eval(doc.root()).len(), 1);
        let s = Selector::parse("/w:document/w:body/w:p[last()]", &ns()).unwrap();
        assert_eq!(s.eval(doc.root())[0].value(), "Method");
        let s = Selector::parse("//w:sectPr/w:pgMar/@w:top", &ns()).unwrap();
        assert_eq!(s.eval(doc.root())[0].value(), "1440");
        let s = Selector::parse("//w:p[not(w:pPr)]", &ns()).unwrap();
        assert_eq!(s.eval(doc.root()).len(), 1);
    }

    #[test]
    fn unbound_prefixes_are_errors() {
        assert!(Selector::parse("//foo:p", &ns()).is_err());
        assert!(Selector::parse("//w:p[0]", &ns()).is_err());
    }
}
