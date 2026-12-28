//! Tolerant recursive-descent parser for TeX math.
//!
//! It accepts any input: what it does not understand stays visible as text and is
//! reported. Recursion passes through [`Parser::atom`], which stops nesting at
//! [`MAX_DEPTH`]; macro expansion has a fixed budget.

use std::collections::HashMap;

use super::chem;
use super::lexer::{Token, source, tokenize};
use super::symbols::{self, Class, Font};
use crate::text::is_cjk;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Letter {
    /// Italic letters, upright digits: Word's default.
    Default,
    Upright,
    Bold,
    BoldItalic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Symbol {
        text: String,
        letter: Letter,
        class: Class,
    },
    /// `\text{…}`: prose, not math.
    Text {
        text: String,
        bold: bool,
        italic: bool,
    },
    Space(&'static str),
    Row(Vec<Node>),
    Fraction {
        num: Box<Node>,
        den: Box<Node>,
        bar: bool,
    },
    Root {
        degree: Option<Box<Node>>,
        body: Box<Node>,
    },
    Script {
        base: Box<Node>,
        sub: Option<Box<Node>>,
        sup: Option<Box<Node>>,
        limits: Option<bool>,
    },
    PreScript {
        sub: Option<Box<Node>>,
        sup: Option<Box<Node>>,
        body: Box<Node>,
    },
    /// A large operator still without its operand.
    BigOperator {
        symbol: &'static str,
        limits: bool,
    },
    Nary {
        symbol: &'static str,
        limits: bool,
        sub: Option<Box<Node>>,
        sup: Option<Box<Node>>,
        body: Box<Node>,
    },
    /// A function name still without its argument.
    Function {
        name: Box<Node>,
        limits: bool,
    },
    Apply {
        name: Box<Node>,
        argument: Box<Node>,
    },
    Accent {
        mark: char,
        body: Box<Node>,
    },
    /// `\overline`, `\underline`.
    Bar {
        top: bool,
        body: Box<Node>,
    },
    /// Horizontal brace or bracket.
    Brace {
        symbol: char,
        top: bool,
        body: Box<Node>,
    },
    Arrow {
        symbol: &'static str,
        above: Box<Node>,
        below: Option<Box<Node>>,
    },
    Limit {
        upper: bool,
        base: Box<Node>,
        limit: Box<Node>,
    },
    /// `\big(` and relatives before they are paired.
    BigDelimiter {
        symbol: String,
        side: Option<Class>,
    },
    Fence {
        open: String,
        close: String,
        separator: String,
        parts: Vec<Node>,
    },
    Matrix {
        rows: Vec<Vec<Node>>,
        columns: Vec<ColumnAlign>,
    },
    /// Lines aligned at `&`.
    Lines(Vec<Vec<Node>>),
    Boxed(Box<Node>),
    /// Strike-out lines: rising, falling, horizontal.
    Strike {
        rising: bool,
        falling: bool,
        horizontal: bool,
        body: Box<Node>,
    },
    Phantom {
        width: bool,
        height: bool,
        body: Box<Node>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Macro {
    params: u8,
    default: Option<Vec<Token>>,
    body: Vec<Token>,
}

/// Definitions that outlive a formula.
#[derive(Debug, Clone, Default)]
pub struct Definitions {
    pub macros: HashMap<String, Macro>,
    /// `\label` to `\tag`.
    pub labels: HashMap<String, String>,
}

/// Nested groups, scripts and arguments beyond this depth are flattened.
const MAX_DEPTH: usize = 40;
/// Large operators and functions nested through their operands.
const MAX_CHAIN: u8 = 12;
/// How far to look for a closing bracket; keeps malformed input linear.
const MAX_SCAN: usize = 2_000;
/// Tokens that macros may produce in one formula.
const MACRO_BUDGET: usize = 50_000;

#[derive(Debug)]
pub struct Parser<'d> {
    /// Remaining tokens, next one last.
    tokens: Vec<Token>,
    defs: &'d mut Definitions,
    font: Font,
    depth: usize,
    budget: usize,
    pub tag: Option<String>,
    pub label: Option<String>,
    pub problems: Vec<String>,
    pub physics: bool,
}

type Args = Vec<Vec<Token>>;

impl<'d> Parser<'d> {
    pub fn new(tex: &str, defs: &'d mut Definitions) -> Self {
        let mut tokens = tokenize(tex);
        tokens.reverse();
        Self {
            tokens,
            defs,
            font: Font::Normal,
            depth: 0,
            budget: MACRO_BUDGET,
            tag: None,
            label: None,
            problems: Vec::new(),
            physics: false,
        }
    }

    /// Parse the whole formula. Top-level `&` and `\\` work without an environment.
    pub fn parse(&mut self) -> Node {
        let mut rows = Vec::new();
        loop {
            rows.append(&mut self.rows());
            match self.next() {
                // Something closed that was never opened: skip it and go on.
                Some(Token::Command(c)) if c == "end" => {
                    let name = self.raw_argument();
                    self.problem(format!("\\end{{{}}} without \\begin", source(&name)));
                }
                Some(Token::Command(c)) if c == "right" => {
                    self.delimiter();
                }
                Some(_) => {}
                None => break,
            }
        }
        if let (Some(label), Some(tag)) = (&self.label, &self.tag) {
            self.defs.labels.insert(label.clone(), tag.clone());
        }
        lines_or_row(rows)
    }

    fn problem(&mut self, message: impl Into<String>) {
        let message = message.into();
        if self.problems.len() < 20 && !self.problems.contains(&message) {
            self.problems.push(message);
        }
    }

    // --- token access -----------------------------------------------------

    fn next(&mut self) -> Option<Token> {
        self.tokens.pop()
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.last()
    }

    fn skip_spaces(&mut self) {
        while self.peek() == Some(&Token::Space) {
            self.next();
        }
    }

    fn next_is_command(&self, name: &str) -> bool {
        matches!(self.peek(), Some(Token::Command(c)) if c == name)
    }

    fn push_back(&mut self, tokens: Vec<Token>) {
        self.tokens.extend(tokens.into_iter().rev());
    }

    /// The next argument as raw tokens: a braced group without its braces, or one token.
    fn raw_argument(&mut self) -> Vec<Token> {
        self.skip_spaces();
        match self.next() {
            Some(Token::Open) => {
                let mut depth = 1usize;
                let mut out = Vec::new();
                while let Some(t) = self.next() {
                    match t {
                        Token::Open => depth += 1,
                        Token::Close => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    out.push(t);
                }
                out
            }
            Some(Token::Close) => {
                self.tokens.push(Token::Close);
                Vec::new()
            }
            Some(t) => vec![t],
            None => Vec::new(),
        }
    }

    /// `[…]` if present.
    fn optional_argument(&mut self) -> Option<Vec<Token>> {
        let spaces = self.tokens.iter().rev().take_while(|t| **t == Token::Space).count();
        let at = self.tokens.len().checked_sub(spaces + 1)?;
        if self.tokens[at] != Token::Char('[') {
            return None;
        }
        // Look for the end first, so that a lone `[` stays an ordinary bracket.
        let mut depth = 0usize;
        let mut end = None;
        for i in (at.saturating_sub(MAX_SCAN)..at).rev() {
            match self.tokens[i] {
                Token::Open => depth += 1,
                Token::Close if depth == 0 => break,
                Token::Close => depth -= 1,
                Token::Char(']') if depth == 0 => {
                    end = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let end = end?;
        let mut arg = self.tokens.split_off(end + 1);
        self.tokens.pop();
        arg.truncate(arg.len() - spaces - 1);
        arg.reverse();
        Some(arg)
    }

    // --- macros -----------------------------------------------------------

    fn define(&mut self, command: &str) {
        let name = match command {
            "def" | "gdef" => match self.next_command_name() {
                Some(n) => n,
                None => return,
            },
            _ => {
                let arg = self.raw_argument();
                match arg.into_iter().find(|t| *t != Token::Space) {
                    Some(Token::Command(n)) => n,
                    _ => return self.problem(format!("\\{command} without a name")),
                }
            }
        };
        let (params, default) = match command {
            "def" | "gdef" => {
                let mut n = 0;
                while let Some(Token::Param(p)) = self.peek() {
                    n = *p;
                    self.next();
                }
                (n, None)
            }
            c if c.starts_with("DeclareMathOperator") => (0, None),
            _ => {
                let n = self
                    .optional_argument()
                    .and_then(|a| source(&a).trim().parse().ok())
                    .unwrap_or(0u8)
                    .min(9);
                (n, if n > 0 { self.optional_argument() } else { None })
            }
        };
        let mut body = self.raw_argument();
        if let Some(star) = command.strip_prefix("DeclareMathOperator") {
            body.insert(0, Token::Open);
            body.push(Token::Close);
            body.insert(0, Token::Command(format!("operatorname{star}")));
        }
        self.defs.macros.insert(name, Macro { params, default, body });
    }

    fn next_command_name(&mut self) -> Option<String> {
        self.skip_spaces();
        match self.next()? {
            Token::Command(n) => Some(n),
            t => {
                self.tokens.push(t);
                None
            }
        }
    }

    /// Replace a macro call by its expansion. False if `name` is no macro.
    fn expand(&mut self, name: &str) -> bool {
        let Some(m) = self.defs.macros.get(name) else { return false };
        let (params, body, default) = (m.params, m.body.clone(), m.default.clone());
        if self.budget < body.len() + 1 {
            self.problem(format!("\\{name} expands without end"));
            return false;
        }
        let mut args: Args = Vec::new();
        if let Some(default) = default {
            args.push(self.optional_argument().unwrap_or(default));
        }
        while args.len() < usize::from(params) {
            args.push(self.raw_argument());
        }
        let mut out = Vec::with_capacity(body.len());
        for t in body {
            match t {
                Token::Param(n) => {
                    let arg = args.get(usize::from(n) - 1);
                    if out.len() + arg.map_or(0, Vec::len) > self.budget {
                        break;
                    }
                    out.extend(arg.into_iter().flatten().cloned());
                }
                t => out.push(t),
            }
        }
        self.budget = self.budget.saturating_sub(out.len() + 1);
        self.push_back(out);
        true
    }

    // --- structure --------------------------------------------------------

    /// Rows of cells up to `\end`, `\right`, an unmatched `}` or the end of input.
    fn rows(&mut self) -> Vec<Vec<Node>> {
        let mut rows = Vec::new();
        let mut row = Vec::new();
        loop {
            row.push(self.row());
            if self.next_is_command("\\") || self.next_is_command("cr") || self.next_is_command("newline") {
                self.next();
                // `\\[2ex]` asks for extra space; a bracket after `\\` may also be math.
                if self.peek() == Some(&Token::Char('[')) {
                    let saved = self.tokens.len();
                    if let Some(arg) = self.optional_argument()
                        && !is_dimension(&source(&arg))
                    {
                        self.push_back(vec![Token::Char(']')]);
                        self.push_back(arg);
                        self.push_back(vec![Token::Char('[')]);
                        debug_assert_eq!(self.tokens.len(), saved);
                    }
                }
                rows.push(std::mem::take(&mut row));
            } else if self.peek() == Some(&Token::Align) {
                self.next();
            } else {
                break;
            }
        }
        // A trailing `\\` does not start another line.
        if rows.is_empty() || row.len() > 1 || !is_empty(&row[0]) {
            rows.push(row);
        }
        rows
    }

    /// Everything up to a token that belongs to the caller, which is left in place.
    fn row(&mut self) -> Node {
        self.row_with(true)
    }

    /// `over`: whether `\over` may still split this row; TeX allows it once.
    fn row_with(&mut self, over: bool) -> Node {
        let font = self.font;
        let mut nodes = Vec::new();
        while let Some(t) = self.peek() {
            match t {
                Token::Close | Token::Align => break,
                Token::Space => {
                    self.next();
                    continue;
                }
                Token::Command(c) => match c.as_str() {
                    "\\" | "cr" | "newline" | "end" | "right" | "middle" => break,
                    "over" | "atop" | "choose" | "above" => {
                        let kind = c.clone();
                        self.next();
                        if !over {
                            self.problem(format!("\\{kind} used twice in one group"));
                            continue;
                        }
                        let num = Box::new(finish_row(std::mem::take(&mut nodes)));
                        let den = self.row_with(false);
                        let f = Node::Fraction {
                            num,
                            den: Box::new(den),
                            bar: kind != "atop" && kind != "choose",
                        };
                        nodes.push(if kind == "choose" { fence("(", ")", f) } else { f });
                        continue;
                    }
                    _ => {}
                },
                _ => {}
            }
            if let Some(n) = self.scripted_atom() {
                push_atom(&mut nodes, n);
            }
        }
        self.font = font;
        finish_row(nodes)
    }

    /// An atom with its scripts, primes and `\limits`.
    fn scripted_atom(&mut self) -> Option<Node> {
        let mut base = if matches!(self.peek(), Some(Token::Sup | Token::Sub | Token::Prime)) {
            Some(Node::Row(Vec::new()))
        } else {
            self.atom()
        };
        // Digits belong together: the base of `10^2` is 10.
        if let Some(Node::Symbol { text, .. }) = &mut base
            && text.len() == 1
            && text.as_bytes()[0].is_ascii_digit()
        {
            loop {
                match self.tokens.as_slice() {
                    [.., Token::Char(d)] if d.is_ascii_digit() => text.push(*d),
                    [.., Token::Char(d), Token::Char('.')] if d.is_ascii_digit() => text.push('.'),
                    _ => break,
                }
                self.next();
            }
        }
        let (mut sub, mut sup): (Vec<Node>, Vec<Node>) = (Vec::new(), Vec::new());
        let mut limits = None;
        loop {
            self.skip_spaces();
            match self.peek() {
                Some(Token::Sup) => {
                    self.next();
                    let n = self.argument();
                    sup.push(n);
                }
                Some(Token::Sub) => {
                    self.next();
                    let n = self.argument();
                    sub.push(n);
                }
                Some(Token::Prime) => {
                    let mut n = 0;
                    while self.peek() == Some(&Token::Prime) {
                        self.next();
                        n += 1;
                    }
                    let text = match n {
                        2 => "″".into(),
                        3 => "‴".into(),
                        n => "′".repeat(n),
                    };
                    sup.push(symbol(text, Class::Ord));
                }
                Some(Token::Command(c)) if c == "limits" || c == "nolimits" || c == "displaylimits" => {
                    limits = match c.as_str() {
                        "limits" => Some(true),
                        "nolimits" => Some(false),
                        _ => None,
                    };
                    self.next();
                }
                _ => break,
            }
        }
        let join = |mut v: Vec<Node>| match v.len() {
            0 => None,
            1 => v.pop().map(Box::new),
            _ => Some(Box::new(Node::Row(v))),
        };
        let (sub, sup) = (join(sub), join(sup));
        if sub.is_none() && sup.is_none() {
            return match (base, limits) {
                (Some(Node::BigOperator { symbol, .. }), Some(limits)) => {
                    Some(Node::BigOperator { symbol, limits })
                }
                (base, _) => base,
            };
        }
        let base = Box::new(base.unwrap_or(Node::Row(Vec::new())));
        // Labels of braces sit above or below, never at the corner.
        if matches!(*base, Node::Brace { .. }) || (limits == Some(true) && !is_operator(&base)) {
            let mut n = base;
            if let Some(limit) = sub {
                n = Box::new(Node::Limit { upper: false, base: n, limit });
            }
            if let Some(limit) = sup {
                n = Box::new(Node::Limit { upper: true, base: n, limit });
            }
            return Some(*n);
        }
        Some(Node::Script { base, sub, sup, limits })
    }

    /// One argument: a group or a single atom.
    fn argument(&mut self) -> Node {
        self.skip_spaces();
        match self.peek() {
            None | Some(Token::Close | Token::Align | Token::Sup | Token::Sub) => Node::Row(Vec::new()),
            Some(Token::Command(c)) if matches!(c.as_str(), "\\" | "end" | "right" | "middle") => {
                Node::Row(Vec::new())
            }
            _ => self.atom().unwrap_or(Node::Row(Vec::new())),
        }
    }

    fn boxed_argument(&mut self) -> Box<Node> {
        Box::new(self.argument())
    }

    /// Parse separate tokens with the current definitions.
    fn sub_parse(&mut self, mut tokens: Vec<Token>) -> Node {
        tokens.reverse();
        let saved = std::mem::replace(&mut self.tokens, tokens);
        let mut parts = Vec::new();
        while !self.tokens.is_empty() {
            parts.push(self.row());
            // `row` stops at tokens that have no meaning here.
            self.next();
        }
        self.tokens = saved;
        if parts.len() == 1 { parts.remove(0) } else { Node::Row(parts) }
    }

    fn atom(&mut self) -> Option<Node> {
        if self.depth >= MAX_DEPTH {
            let t = self.next()?;
            self.problem("nested too deeply, inner structure was flattened");
            return match t {
                Token::Open | Token::Close | Token::Space => None,
                t => Some(symbol(source(&[t]), Class::Ord)),
            };
        }
        self.depth += 1;
        let n = self.atom_inner();
        self.depth -= 1;
        n
    }

    fn atom_inner(&mut self) -> Option<Node> {
        Some(match self.next()? {
            Token::Open => {
                let n = self.group();
                // Braces make an ordinary atom, but `{}` alone is only a base for scripts.
                if is_empty(&n) { Node::Row(Vec::new()) } else { n }
            }
            Token::Char(c) => self.character(c),
            Token::Command(name) => return self.command(name),
            Token::Param(n) => symbol(format!("#{n}"), Class::Ord),
            Token::Prime => symbol("′", Class::Ord),
            Token::Space | Token::Close | Token::Align | Token::Sup | Token::Sub => return None,
        })
    }

    /// The rest of a `{…}` group. Line breaks inside are allowed.
    fn group(&mut self) -> Node {
        let mut rows = Vec::new();
        loop {
            rows.append(&mut self.rows());
            match self.next() {
                Some(Token::Close) | None => break,
                Some(Token::Command(c)) if c == "right" => {
                    self.delimiter();
                }
                Some(Token::Command(c)) if c == "end" => {
                    // The group was not closed before the environment ended.
                    self.tokens.push(Token::Command(c));
                    break;
                }
                Some(_) => {}
            }
        }
        lines_or_row(rows)
    }

    fn character(&self, c: char) -> Node {
        let (text, class) = match c {
            '-' => ("−", Class::Op),
            '*' => ("∗", Class::Op),
            '+' | '±' | '×' | '÷' | '·' => return symbol(c, Class::Op),
            '=' | '<' | '>' | ':' | '≤' | '≥' | '≠' | '≈' | '→' | '∈' => {
                return symbol(c, Class::Rel);
            }
            '(' | '[' => return symbol(c, Class::Open),
            ')' | ']' => return symbol(c, Class::Close),
            ',' | ';' => return symbol(c, Class::Punct),
            c if is_cjk(c) => return Node::Text { text: c.into(), bold: false, italic: false },
            c if c.is_alphanumeric() => return self.letter(c),
            c => return symbol(c, Class::Ord),
        };
        symbol(text, class)
    }

    /// A letter or digit in the current font.
    fn letter(&self, c: char) -> Node {
        let upper_greek = matches!(c, 'Α'..='Ω');
        let (c, letter) = match self.font {
            Font::Normal if upper_greek => (c, Letter::Upright),
            Font::Normal => (c, Letter::Default),
            Font::Roman => (c, Letter::Upright),
            Font::Bold => (c, Letter::Bold),
            Font::BoldItalic if c.is_ascii_digit() || upper_greek => (c, Letter::Bold),
            Font::BoldItalic => (c, Letter::BoldItalic),
            font => (symbols::styled_letter(c, font).unwrap_or(c), Letter::Upright),
        };
        Node::Symbol { text: c.into(), letter, class: Class::Ord }
    }

    fn with_font(&mut self, font: Font) -> Node {
        let saved = std::mem::replace(&mut self.font, font);
        let n = self.argument();
        self.font = saved;
        n
    }

    fn command(&mut self, name: String) -> Option<Node> {
        let n = name.as_str();
        if self.expand(n) {
            return self.scripted_expansion();
        }
        if self.physics {
            match n {
                "dd" => return Some(upright("d")),
                "qty" | "pqty" => return Some(fence("(", ")", self.argument())),
                "bqty" => return Some(fence("[", "]", self.argument())),
                "Bqty" => return Some(fence("{", "}", self.argument())),
                "abs" | "vqty" => return Some(fence("|", "|", self.argument())),
                "norm" => return Some(fence("‖", "‖", self.argument())),
                "bra" => return Some(fence("⟨", "|", self.argument())),
                "ket" => return Some(fence("|", "⟩", self.argument())),
                "braket" => {
                    let left = self.argument();
                    let right = self.argument();
                    return Some(fence("⟨", "⟩", Node::Row(vec![left, upright("|"), right])));
                }
                "dv" | "pdv" => {
                    let degree = self.optional_argument().map(|ts| self.sub_parse(ts));
                    let what = self.argument();
                    let variable = self.argument();
                    let d = if n == "pdv" { "∂" } else { "d" };
                    let raised = |base: Node| match degree.clone() {
                        Some(exp) => Node::Script {
                            base: Box::new(base),
                            sub: None,
                            sup: Some(Box::new(exp)),
                            limits: None,
                        },
                        None => base,
                    };
                    return Some(Node::Fraction {
                        num: Box::new(Node::Row(vec![raised(upright(d)), what])),
                        den: Box::new(Node::Row(vec![upright(d), raised(variable)])),
                        bar: true,
                    });
                }
                _ => {}
            }
        }
        if let Some((s, class)) = symbols::symbol(n) {
            let c = s.chars().next().unwrap_or(' ');
            return Some(
                if c.is_alphabetic()
                    && matches!(c, 'α'..='ω' | 'Α'..='Ω' | 'ϑ' | 'ϕ' | 'ϖ' | 'ϰ' | 'ϱ' | 'ϵ' | 'ı' | 'ȷ')
                {
                    self.letter(c)
                } else if matches!(self.font, Font::Bold | Font::BoldItalic) {
                    Node::Symbol { text: s.into(), letter: Letter::Bold, class }
                } else {
                    symbol(s, class)
                },
            );
        }
        if let Some(s) = symbols::space(n) {
            return (!s.is_empty()).then_some(Node::Space(s));
        }
        if let Some((symbol, limits)) = symbols::big_operator(n) {
            return Some(Node::BigOperator { symbol, limits });
        }
        if let Some((name, limits)) = symbols::function(n) {
            return Some(Node::Function { name: Box::new(upright(name)), limits });
        }
        if let Some(mark) = symbols::accent(n) {
            return Some(Node::Accent { mark, body: self.boxed_argument() });
        }
        if let Some(symbol) = symbols::extensible_arrow(n) {
            let below = self.optional_argument().map(|t| Box::new(self.sub_parse(t)));
            return Some(Node::Arrow { symbol, above: self.boxed_argument(), below });
        }
        if let Some(font) = symbols::alphabet(n) {
            if n.len() <= 4 && !matches!(n, "Bbb" | "pmb" | "bm") {
                self.font = font; // `{\bf x}`: until the group ends
                return None;
            }
            return Some(self.with_font(font));
        }
        Some(match n {
            "frac" | "dfrac" | "tfrac" | "cfrac" | "nicefrac" | "sfrac" => {
                if n == "cfrac" {
                    self.optional_argument();
                }
                Node::Fraction { num: self.boxed_argument(), den: self.boxed_argument(), bar: true }
            }
            "binom" | "dbinom" | "tbinom" => {
                let f = Node::Fraction { num: self.boxed_argument(), den: self.boxed_argument(), bar: false };
                fence("(", ")", f)
            }
            "genfrac" => {
                let (open, close) = (self.delimiter_argument(), self.delimiter_argument());
                let rule = source(&self.raw_argument());
                self.raw_argument();
                let bar = !rule.trim().starts_with('0');
                let f = Node::Fraction { num: self.boxed_argument(), den: self.boxed_argument(), bar };
                if open.is_empty() && close.is_empty() { f } else { fence(&open, &close, f) }
            }
            "sqrt" => {
                let degree = self.optional_argument().map(|t| Box::new(self.sub_parse(t)));
                Node::Root { degree, body: self.boxed_argument() }
            }
            "root" => {
                // Plain TeX: \root 3 \of x
                let mut degree = Vec::new();
                while let Some(t) = self.next() {
                    if t == Token::Command("of".into()) {
                        break;
                    }
                    degree.push(t);
                }
                Node::Root { degree: Some(Box::new(self.sub_parse(degree))), body: self.boxed_argument() }
            }
            "overline" => Node::Bar { top: true, body: self.boxed_argument() },
            "underline" | "underbar" => Node::Bar { top: false, body: self.boxed_argument() },
            "overbrace" => Node::Brace { symbol: '⏞', top: true, body: self.boxed_argument() },
            "underbrace" => Node::Brace { symbol: '⏟', top: false, body: self.boxed_argument() },
            "overbracket" => Node::Brace { symbol: '⎴', top: true, body: self.boxed_argument() },
            "underbracket" => Node::Brace { symbol: '⎵', top: false, body: self.boxed_argument() },
            "overparen" | "wideparen" => {
                Node::Brace { symbol: '⏜', top: true, body: self.boxed_argument() }
            }
            "underparen" => Node::Brace { symbol: '⏝', top: false, body: self.boxed_argument() },
            "underrightarrow" => Node::Brace { symbol: '→', top: false, body: self.boxed_argument() },
            "underleftarrow" => Node::Brace { symbol: '←', top: false, body: self.boxed_argument() },
            "overset" | "stackrel" | "underset" => {
                let limit = self.boxed_argument();
                Node::Limit { upper: n != "underset", limit, base: self.boxed_argument() }
            }
            "left" => self.fence_group(),
            "middle" => symbol(self.delimiter(), Class::Rel),
            "big" | "Big" | "bigg" | "Bigg" => Node::BigDelimiter { symbol: self.delimiter(), side: None },
            "bigl" | "Bigl" | "biggl" | "Biggl" => {
                Node::BigDelimiter { symbol: self.delimiter(), side: Some(Class::Open) }
            }
            "bigr" | "Bigr" | "biggr" | "Biggr" => {
                Node::BigDelimiter { symbol: self.delimiter(), side: Some(Class::Close) }
            }
            "bigm" | "Bigm" | "biggm" | "Biggm" => symbol(self.delimiter(), Class::Rel),
            "begin" => self.environment(),
            "substack" => {
                self.skip_spaces();
                match self.next() {
                    Some(Token::Open) => self.group(),
                    Some(t) => {
                        self.tokens.push(t);
                        self.argument()
                    }
                    None => return None,
                }
            }
            "text" | "textrm" | "textnormal" | "mbox" | "hbox" | "textsf" | "texttt" | "intertext"
            | "shortintertext" | "textmd" => self.text(false, false),
            "textbf" => self.text(true, false),
            "textit" | "emph" | "textsl" => self.text(false, true),
            "operatorname" | "operatorname*" | "mathop" => {
                let name = if n == "mathop" {
                    self.boxed_argument()
                } else {
                    let raw = self.raw_argument();
                    let saved = std::mem::replace(&mut self.font, Font::Roman);
                    let name = self.sub_parse(raw);
                    self.font = saved;
                    Box::new(name)
                };
                if let Node::BigOperator { .. } = *name {
                    return Some(*name);
                }
                Node::Function { name, limits: n != "operatorname" }
            }
            "mathrel" | "mathbin" | "mathord" | "mathopen" | "mathclose" | "mathpunct" | "mathinner"
            | "mathstrut" | "smash" | "mathchoice" | "ensuremath" => {
                let mut arg = if n == "mathstrut" { return None } else { self.argument() };
                if let Node::Symbol { class, .. } = &mut arg {
                    *class = match n {
                        "mathrel" => Class::Rel,
                        "mathbin" => Class::Op,
                        "mathopen" => Class::Open,
                        "mathclose" => Class::Close,
                        "mathpunct" => Class::Punct,
                        _ => Class::Ord,
                    };
                }
                arg
            }
            "not" => {
                self.skip_spaces();
                match self.argument() {
                    Node::Symbol { text, letter, class } => {
                        let text =
                            symbols::negated(&text).map_or_else(|| format!("{text}\u{338}"), str::to_owned);
                        Node::Symbol { text, letter, class }
                    }
                    other => {
                        let strike = Box::new(other);
                        Node::Strike { rising: true, falling: false, horizontal: false, body: strike }
                    }
                }
            }
            "pmod" | "pod" => {
                let mut row = vec![Node::Space("\u{2003}"), symbol("(", Class::Open)];
                if n == "pmod" {
                    row.extend([upright("mod"), Node::Space("\u{2005}")]);
                }
                row.extend([self.argument(), symbol(")", Class::Close)]);
                Node::Row(row)
            }
            "bmod" | "mod" => {
                Node::Row(vec![Node::Space("\u{2005}"), upright("mod"), Node::Space("\u{2005}")])
            }
            "boxed" | "fbox" | "framebox" => Node::Boxed(self.boxed_argument()),
            "cancel" | "bcancel" | "xcancel" | "sout" => Node::Strike {
                rising: n == "cancel" || n == "xcancel",
                falling: n == "bcancel" || n == "xcancel",
                horizontal: n == "sout",
                body: self.boxed_argument(),
            },
            "phantom" => Node::Phantom { width: true, height: true, body: self.boxed_argument() },
            "hphantom" => Node::Phantom { width: true, height: false, body: self.boxed_argument() },
            "vphantom" => Node::Phantom { width: false, height: true, body: self.boxed_argument() },
            "prescript" => {
                let (sup, sub) = (self.boxed_argument(), self.boxed_argument());
                Node::PreScript { sub: Some(sub), sup: Some(sup), body: self.boxed_argument() }
            }
            "ce" | "cee" => {
                let tex = chem::to_latex(&source(&self.raw_argument()));
                let saved = std::mem::replace(&mut self.font, Font::Normal);
                let n = self.sub_parse(tokenize(&tex));
                self.font = saved;
                n
            }
            "tag" | "tag*" => {
                let arg = self.raw_argument();
                self.tag = Some(source(&arg).replace('$', "").trim().to_owned());
                return None;
            }
            "label" => {
                self.label = Some(source(&self.raw_argument()));
                return None;
            }
            "eqref" | "ref" => {
                let label = source(&self.raw_argument());
                let shown = self.defs.labels.get(&label).cloned();
                if shown.is_none() {
                    self.problem(format!("\\{n}{{{label}}}: no earlier \\tag with this label"));
                }
                let shown = shown.unwrap_or(label);
                let text = if n == "eqref" { format!("({shown})") } else { shown };
                Node::Text { text, bold: false, italic: false }
            }
            "newcommand"
            | "newcommand*"
            | "renewcommand"
            | "providecommand"
            | "def"
            | "gdef"
            | "DeclareMathOperator"
            | "DeclareMathOperator*" => {
                self.define(n);
                return None;
            }
            // One argument that only affects colour, style or behaviour.
            "color" | "textcolor" | "colorbox" | "class" | "cssId" | "style" | "href" | "vspace"
            | "vspace*" | "enclose" | "htmlClass" | "htmlId" => {
                self.optional_argument();
                self.raw_argument();
                return None;
            }
            "hspace" | "hspace*" | "mspace" | "hskip" | "mskip" | "kern" | "mkern" => {
                let arg = if self.peek() == Some(&Token::Open) || n.starts_with("hspace") || n == "mspace" {
                    source(&self.raw_argument())
                } else {
                    self.bare_dimension()
                };
                let s = space_of(&arg);
                return (!s.is_empty()).then_some(Node::Space(s));
            }
            "hline" | "cline" | "hdashline" | "toprule" | "midrule" | "bottomrule" => {
                if n == "cline" {
                    self.raw_argument();
                }
                self.problem("rules inside arrays are not supported");
                return None;
            }
            // Meaningless in Word or implied by it.
            "displaystyle" | "textstyle" | "scriptstyle" | "scriptscriptstyle" | "limits" | "nolimits"
            | "nonumber" | "notag" | "strut" | "relax" | "allowbreak" | "nobreak" | "hfill" | "hfil"
            | "null" | "noindent" | "centering" | "tiny" | "small" | "normalsize" | "large" | "Large"
            | "LARGE" | "huge" | "Huge" | "/" | "-" | "mathsurround" | "unicode" => return None,
            "right" | "end" | "\\" | "cr" | "newline" => return None,
            "TeX" | "LaTeX" => upright(n),
            _ => {
                self.problem(format!("unknown command \\{n}"));
                symbol(format!("\\{n}"), Class::Ord).with_letter(Letter::Upright)
            }
        })
    }

    /// First atom of a macro expansion; the rest is read by the caller as usual.
    fn scripted_expansion(&mut self) -> Option<Node> {
        while self.peek() == Some(&Token::Space) {
            self.next();
        }
        match self.peek() {
            None | Some(Token::Close | Token::Align | Token::Sup | Token::Sub | Token::Prime) => None,
            Some(Token::Command(c)) if matches!(c.as_str(), "\\" | "end" | "right" | "middle") => None,
            _ => self.atom(),
        }
    }

    fn bare_dimension(&mut self) -> String {
        let mut out = String::new();
        self.skip_spaces();
        while let Some(Token::Char(c)) = self.peek() {
            let c = *c;
            let unit_done = out.ends_with(|c: char| c.is_ascii_alphabetic());
            if !(c.is_ascii_digit() || matches!(c, '.' | '-') || (c.is_ascii_lowercase() && out.len() < 12))
                || (unit_done && out.len() >= 2 && out.as_bytes()[out.len() - 2].is_ascii_alphabetic())
            {
                break;
            }
            out.push(c);
            self.next();
        }
        out
    }

    // --- delimiters -------------------------------------------------------

    fn delimiter(&mut self) -> String {
        self.skip_spaces();
        match self.next() {
            Some(Token::Char('.')) | None => String::new(),
            Some(Token::Char('<')) => "⟨".into(),
            Some(Token::Char('>')) => "⟩".into(),
            Some(Token::Char(c)) => c.into(),
            Some(Token::Command(c)) => match symbols::symbol(&c) {
                Some((s, _)) => s.into(),
                None => {
                    self.problem(format!("unknown delimiter \\{c}"));
                    String::new()
                }
            },
            Some(t) => {
                self.tokens.push(t);
                String::new()
            }
        }
    }

    fn delimiter_argument(&mut self) -> String {
        let arg = self.raw_argument();
        if arg.is_empty() {
            return String::new();
        }
        self.push_back(arg);
        self.delimiter()
    }

    fn fence_group(&mut self) -> Node {
        let open = self.delimiter();
        let (mut parts, mut separator) = (Vec::new(), String::new());
        loop {
            parts.push(lines_or_row(self.rows()));
            match self.next() {
                Some(Token::Command(c)) if c == "middle" => {
                    let s = self.delimiter();
                    if separator.is_empty() {
                        separator = s;
                    }
                }
                Some(Token::Command(c)) if c == "right" => {
                    let close = self.delimiter();
                    return Node::Fence { open, close, separator, parts };
                }
                t => {
                    // Closed by something else: keep what there is.
                    self.tokens.extend(t);
                    self.problem("\\left without \\right");
                    return Node::Fence { open, close: String::new(), separator, parts };
                }
            }
        }
    }

    // --- environments -----------------------------------------------------

    fn environment(&mut self) -> Node {
        let full = source(&self.raw_argument());
        let name = full.trim().trim_end_matches('*');
        let mut columns = Vec::new();
        match name {
            "array" | "tabular" | "subarray" | "darray" => {
                self.optional_argument();
                let spec = source(&self.raw_argument());
                let mut braces = 0;
                for c in spec.chars() {
                    match c {
                        '{' => braces += 1,
                        '}' => braces -= 1,
                        'l' if braces == 0 => columns.push(ColumnAlign::Left),
                        'c' if braces == 0 => columns.push(ColumnAlign::Center),
                        'r' if braces == 0 => columns.push(ColumnAlign::Right),
                        '|' if braces == 0 => self.problem("rules inside arrays are not supported"),
                        _ => {}
                    }
                }
            }
            "alignat" | "alignedat" | "xalignat" | "xxalignat" => {
                self.raw_argument();
            }
            "aligned" | "gathered" | "split" | "matrix" | "pmatrix" | "bmatrix" | "Bmatrix" | "vmatrix"
            | "Vmatrix" => {
                self.optional_argument();
            }
            _ => {}
        }
        let font = self.font;
        let mut rows = Vec::new();
        loop {
            rows.append(&mut self.rows());
            match self.next() {
                Some(Token::Command(c)) if c == "end" => {
                    self.raw_argument();
                    break;
                }
                Some(Token::Command(c)) if c == "right" => {
                    // `\right` before `\end`: leave it to the enclosing `\left`.
                    self.tokens.push(Token::Command(c));
                    self.problem(format!("\\begin{{{full}}} without \\end"));
                    break;
                }
                Some(Token::Command(c)) if c == "middle" => {
                    self.delimiter();
                }
                Some(_) => {}
                None => {
                    self.problem(format!("\\begin{{{full}}} without \\end"));
                    break;
                }
            }
        }
        self.font = font;
        let matrix = |rows, columns| Node::Matrix { rows, columns };
        let brace = |open: &str, close: &str, rows| fence(open, close, matrix(rows, Vec::new()));
        match name {
            "matrix" | "smallmatrix" => matrix(rows, columns),
            "array" | "tabular" | "darray" => matrix(rows, columns),
            "pmatrix" | "psmallmatrix" => brace("(", ")", rows),
            "bmatrix" | "bsmallmatrix" => brace("[", "]", rows),
            "Bmatrix" | "Bsmallmatrix" => brace("{", "}", rows),
            "vmatrix" | "vsmallmatrix" => brace("|", "|", rows),
            "Vmatrix" | "Vsmallmatrix" => brace("‖", "‖", rows),
            "cases" | "dcases" => fence("{", "", matrix(rows, vec![ColumnAlign::Left; 2])),
            "rcases" | "drcases" => fence("", "}", matrix(rows, vec![ColumnAlign::Left; 2])),
            "eqnarray" => {
                // Three columns around the relation; `aligned` wants one mark before it.
                let rows =
                    rows.into_iter().map(|r| if r.len() == 3 { merge_eqnarray(r) } else { r }).collect();
                lines_or_row(rows)
            }
            "align" | "aligned" | "alignat" | "alignedat" | "xalignat" | "xxalignat" | "flalign"
            | "split" | "gather" | "gathered" | "multline" | "multlined" | "equation" | "displaymath"
            | "math" | "subarray" | "subequations" | "dmath" => lines_or_row(rows),
            _ => {
                self.problem(format!("unknown environment {full}"));
                lines_or_row(rows)
            }
        }
    }

    // --- text -------------------------------------------------------------

    /// `\text{…}` with nested `$…$`.
    fn text(&mut self, bold: bool, italic: bool) -> Node {
        let raw = self.raw_argument();
        let mut nodes = Vec::new();
        let mut text = String::new();
        let mut tokens = raw.into_iter();
        while let Some(t) = tokens.next() {
            match t {
                Token::Char('$') => {
                    if !text.is_empty() {
                        nodes.push(Node::Text { text: std::mem::take(&mut text), bold, italic });
                    }
                    let math: Vec<_> = tokens.by_ref().take_while(|t| *t != Token::Char('$')).collect();
                    nodes.push(self.sub_parse(math));
                }
                Token::Open | Token::Close => {}
                Token::Prime => text.push('’'),
                Token::Command(c) => {
                    if let Some(s) = symbols::space(&c) {
                        text.push_str(if s == "\u{A0}" { " " } else { s });
                    } else if let Some((s, _)) = symbols::symbol(&c) {
                        text.push_str(s);
                    } else if !matches!(
                        c.as_str(),
                        "text"
                            | "textrm"
                            | "textbf"
                            | "textit"
                            | "textsf"
                            | "texttt"
                            | "rm"
                            | "bf"
                            | "it"
                            | "mathrm"
                            | "-"
                            | "/"
                    ) {
                        self.problem(format!("unknown command \\{c}"));
                        text.push('\\');
                        text.push_str(&c);
                    }
                }
                t => text.push_str(&source(&[t])),
            }
        }
        if !text.is_empty() || nodes.is_empty() {
            nodes.push(Node::Text { text, bold, italic });
        }
        if nodes.len() == 1 { nodes.remove(0) } else { Node::Row(nodes) }
    }
}

impl Node {
    fn with_letter(mut self, to: Letter) -> Self {
        if let Node::Symbol { letter, .. } = &mut self {
            *letter = to;
        }
        self
    }
}

fn symbol(text: impl Into<String>, class: Class) -> Node {
    Node::Symbol { text: text.into(), letter: Letter::Default, class }
}

fn upright(text: &str) -> Node {
    symbol(text, Class::Ord).with_letter(Letter::Upright)
}

fn fence(open: &str, close: &str, body: Node) -> Node {
    Node::Fence { open: open.into(), close: close.into(), separator: String::new(), parts: vec![body] }
}

pub fn is_empty(n: &Node) -> bool {
    matches!(n, Node::Row(v) if v.is_empty())
}

fn is_operator(n: &Node) -> bool {
    matches!(n, Node::BigOperator { .. } | Node::Function { .. })
}

fn lines_or_row(mut rows: Vec<Vec<Node>>) -> Node {
    if rows.len() == 1 {
        let mut cells = rows.remove(0);
        return if cells.len() == 1 { cells.remove(0) } else { Node::Row(cells) };
    }
    Node::Lines(rows)
}

fn merge_eqnarray(mut row: Vec<Node>) -> Vec<Node> {
    let right = row.pop();
    let relation = row.pop();
    row.push(Node::Row(relation.into_iter().chain(right).collect()));
    row
}

fn is_dimension(s: &str) -> bool {
    let s = s.trim().trim_start_matches('-');
    let unit = s.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.').trim();
    unit.len() < s.len()
        && matches!(unit, "em" | "ex" | "pt" | "px" | "mm" | "cm" | "in" | "mu" | "bp" | "pc")
        || unit.starts_with('\\') && s.len() < 24
}

/// The nearest Unicode space for a TeX length.
fn space_of(dimension: &str) -> &'static str {
    let s = dimension.trim();
    let split = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let value: f32 = s[..split].trim().parse().unwrap_or(0.0);
    let em = value
        * match s[split..].trim() {
            "mu" => 1.0 / 18.0,
            "ex" => 0.45,
            "pt" | "px" | "bp" => 0.1,
            "mm" => 0.28,
            "cm" => 2.8,
            "in" => 7.2,
            _ => 1.0,
        };
    match em {
        e if e < 0.08 => "",
        e if e < 0.21 => "\u{2009}",
        e if e < 0.4 => "\u{2004}",
        e if e < 0.75 => "\u{2002}",
        e if e < 1.5 => "\u{2003}",
        _ => "\u{2003}\u{2003}",
    }
}

/// Append an atom; an empty script base takes the following atom as its body.
fn push_atom(nodes: &mut Vec<Node>, n: Node) {
    if let Some(Node::Script { base, .. }) = nodes.last()
        && is_empty(base)
        && !matches!(n, Node::Space(_))
        && (matches!(n, Node::Script { .. }) || class(&n) == Some(Class::Ord))
        && let Some(Node::Script { sub, sup, .. }) = nodes.pop()
    {
        // `{}^{14}C`, and also `{}^{14}C_2`.
        nodes.push(Node::PreScript { sub, sup, body: Box::new(n) });
        return;
    }
    nodes.push(n);
}

/// How a node behaves next to others; `None` for spaces.
fn class(n: &Node) -> Option<Class> {
    match n {
        Node::Symbol { class, .. } => Some(*class),
        Node::Space(_) => None,
        Node::Script { base, .. } | Node::Limit { base, .. } => class(base),
        Node::BigDelimiter { side, .. } => Some(side.unwrap_or(Class::Ord)),
        Node::Arrow { .. } => Some(Class::Rel),
        _ => Some(Class::Ord),
    }
}

/// Pair `\big` delimiters, then give operators and functions their operands.
fn finish_row(nodes: Vec<Node>) -> Node {
    let nodes = if nodes.iter().any(|n| big_delimiter(n).is_some()) { pair_delimiters(nodes) } else { nodes };
    let nodes = if nodes.iter().any(|n| bar(n).is_some()) { pair_bars(nodes) } else { nodes };
    let mut nodes = capture_operands(nodes);
    if nodes.len() == 1 && !matches!(nodes[0], Node::Symbol { .. }) {
        nodes.remove(0)
    } else {
        Node::Row(nodes)
    }
}

/// `\big` delimiter, possibly with scripts.
fn big_delimiter(n: &Node) -> Option<(&str, Option<Class>)> {
    match n {
        Node::BigDelimiter { symbol, side } => Some((symbol, *side)),
        Node::Script { base, .. } => match &**base {
            Node::BigDelimiter { symbol, side } => Some((symbol, *side)),
            _ => None,
        },
        _ => None,
    }
}

fn pair_delimiters(nodes: Vec<Node>) -> Vec<Node> {
    const LIMIT: usize = 12;
    let mut out: Vec<Node> = Vec::with_capacity(nodes.len());
    let mut open: Vec<(usize, String)> = Vec::new();
    for n in nodes {
        let Some((s, side)) = big_delimiter(&n) else {
            out.push(n);
            continue;
        };
        let closes = match side {
            Some(side) => side == Class::Close,
            None => match s {
                ")" | "]" | "}" | "⟩" | "⌋" | "⌉" => true,
                "|" | "‖" => open.last().is_some_and(|(_, o)| o == s),
                _ => false,
            },
        };
        let bare = matches!(n, Node::BigDelimiter { .. });
        if closes && let Some((at, left)) = open.pop() {
            let inner = capture_operands(out.split_off(at + 1));
            out.pop();
            let pair = |right: String| fence(&left, &right, Node::Row(inner));
            out.push(match n {
                Node::Script { base, sub, sup, limits } => {
                    let Node::BigDelimiter { symbol, .. } = *base else { unreachable!("checked above") };
                    Node::Script { base: Box::new(pair(symbol)), sub, sup, limits }
                }
                Node::BigDelimiter { symbol, .. } => pair(symbol),
                _ => unreachable!("checked above"),
            });
            continue;
        }
        if !closes && bare && open.len() < LIMIT && !matches!(s, "/" | "\\" | "") {
            open.push((out.len(), s.to_owned()));
        }
        out.push(n);
    }
    out
}

/// A vertical bar, possibly with scripts: its character and explicit side, if any.
fn bar(n: &Node) -> Option<(&str, Option<Class>)> {
    match n {
        Node::Symbol { text, class, .. } if text == "|" || text == "‖" => {
            Some((text, Some(*class).filter(|c| matches!(c, Class::Open | Class::Close))))
        }
        Node::Script { base, .. } if matches!(**base, Node::Symbol { .. }) => bar(base),
        _ => None,
    }
}

/// Turn `|x|` and `‖x‖` into fences; other bars, as in `p(x|y)`, become relations.
fn pair_bars(nodes: Vec<Node>) -> Vec<Node> {
    const LIMIT: usize = 12;
    // Bars pair only within the same brackets: number those, and count their bars.
    let mut groups = vec![0usize];
    let mut remaining = vec![[0usize; 2]];
    let kind = |s: &str| usize::from(s == "‖");
    let mut level_of = Vec::with_capacity(nodes.len());
    for n in &nodes {
        let level = *groups.last().unwrap_or(&0);
        level_of.push(level);
        match (bar(n), class(n)) {
            (Some((s, _)), _) => remaining[level][kind(s)] += 1,
            (None, Some(Class::Open)) => {
                groups.push(remaining.len());
                remaining.push([0; 2]);
            }
            (None, Some(Class::Close)) if groups.len() > 1 => {
                groups.pop();
            }
            _ => {}
        }
    }
    let mut out: Vec<Node> = Vec::with_capacity(nodes.len());
    let mut open: Vec<(usize, String, usize)> = Vec::new();
    // Whether the previous node can end an expression.
    let mut after_operand = false;
    for (n, level) in nodes.into_iter().zip(level_of) {
        let Some((s, side)) = bar(&n) else {
            if let Some(c) = class(&n) {
                after_operand = matches!(c, Class::Ord | Class::Close);
            }
            out.push(n);
            continue;
        };
        let left = remaining[level][kind(s)];
        remaining[level][kind(s)] -= 1;
        while open.last().is_some_and(|(_, _, l)| *l > level) {
            open.pop(); // its brackets were closed before it was
        }
        let matching = open.last().is_some_and(|(_, o, l)| o == s && *l == level);
        let closes = matching && side.map_or(after_operand, |side| side == Class::Close);
        if closes {
            let (at, symbol, _) = open.pop().unwrap_or_default();
            let inner = capture_operands(out.split_off(at + 1));
            out.pop();
            let pair = fence(&symbol, &symbol, Node::Row(inner));
            out.push(match n {
                Node::Script { sub, sup, limits, .. } => {
                    Node::Script { base: Box::new(pair), sub, sup, limits }
                }
                _ => pair,
            });
            after_operand = true;
            continue;
        }
        let bare = matches!(n, Node::Symbol { .. });
        let opens = match side {
            Some(side) => side == Class::Open,
            // After an operand (`a|b|`) only if the bars of this level come out even.
            None => left > 1 && (!after_operand || left.is_multiple_of(2)),
        };
        if opens && bare && open.len() < LIMIT {
            open.push((out.len(), s.to_owned(), level));
        }
        after_operand = false;
        out.push(n);
    }
    // What is left is a relation or a mark such as `f|_{x=0}`.
    for n in &mut out {
        let symbol = match n {
            Node::Script { base, .. } => &mut **base,
            n => n,
        };
        if let Node::Symbol { text, class, .. } = symbol {
            match text.as_str() {
                "|" => (*text, *class) = ("∣".into(), Class::Rel),
                "‖" => (*text, *class) = ("∥".into(), Class::Rel),
                _ => {}
            }
        }
    }
    out
}

/// Works from right to left, so that an operand already contains its own operators.
fn capture_operands(nodes: Vec<Node>) -> Vec<Node> {
    if !nodes.iter().any(|n| is_operator(n) || matches!(n, Node::Script { base, .. } if is_operator(base))) {
        return nodes;
    }
    // Nodes to the right in reverse order, each with the length of its operator chain.
    let mut right: Vec<(Node, u8)> = Vec::with_capacity(nodes.len());
    for n in nodes.into_iter().rev() {
        let (base, sub, sup, limits) = match n {
            Node::Script { base, sub, sup, limits } if is_operator(&base) => (*base, sub, sup, limits),
            n if is_operator(&n) => (n, None, None, None),
            n => {
                right.push((n, 0));
                continue;
            }
        };
        match base {
            Node::BigOperator { symbol, limits: default } => {
                let (operand, chain) = take_operand(&mut right);
                let body = Box::new(Node::Row(operand));
                right.push((Node::Nary { symbol, limits: limits.unwrap_or(default), sub, sup, body }, chain));
            }
            Node::Function { name, limits: default } => {
                let mut name = name;
                if limits.unwrap_or(default) {
                    if let Some(limit) = sub {
                        name = Box::new(Node::Limit { upper: false, base: name, limit });
                    }
                    if let Some(limit) = sup {
                        // `\max^2` is a power, `\operatorname*{X}^n` with \limits a limit.
                        name = Box::new(if limits == Some(true) {
                            Node::Limit { upper: true, base: name, limit }
                        } else {
                            Node::Script { base: name, sub: None, sup: Some(limit), limits: None }
                        });
                    }
                } else if sub.is_some() || sup.is_some() {
                    name = Box::new(Node::Script { base: name, sub, sup, limits: None });
                }
                let (argument, chain) = take_argument(&mut right);
                right.push(match argument {
                    Some(a) => (Node::Apply { name, argument: Box::new(a) }, chain),
                    None => (*name, 0),
                });
            }
            _ => unreachable!("is_operator"),
        }
    }
    right.reverse();
    right.into_iter().map(|(n, _)| n).collect()
}

/// The operand of a large operator: everything up to a relation, a sum, a comma
/// or an unmatched closing bracket.
fn take_operand(right: &mut Vec<(Node, u8)>) -> (Vec<Node>, u8) {
    let mut depth = 0usize;
    let mut unary = true;
    let mut count = 0;
    let mut chain = 0;
    let mut end = 0; // without trailing operators and spaces
    for (n, c) in right.iter().rev() {
        let kind = class(n);
        if count >= MAX_SCAN || *c >= MAX_CHAIN {
            break;
        }
        if depth == 0 {
            let additive = matches!(n, Node::Symbol { text, .. } if matches!(text.as_str(), "+" | "−" | "±" | "∓" | "∪" | "∧" | "∨"));
            let stop = match kind {
                Some(Class::Rel | Class::Punct | Class::Close) => true,
                Some(Class::Op) => additive && !unary,
                None => matches!(n, Node::Space(s) if s.starts_with('\u{2003}')),
                _ => false,
            };
            if stop {
                break;
            }
        }
        match kind {
            Some(Class::Open) => depth += 1,
            Some(Class::Close) => depth = depth.saturating_sub(1),
            _ => {}
        }
        chain = chain.max(*c);
        count += 1;
        if kind.is_some() {
            unary = matches!(kind, Some(Class::Op | Class::Open | Class::Rel));
            end = count;
        }
    }
    // An unmatched `(`: end before it rather than swallow the rest of the row.
    if depth > 0 {
        let mut level = 0usize;
        for (i, (n, _)) in right.iter().rev().take(end).enumerate().collect::<Vec<_>>().into_iter().rev() {
            match class(n) {
                Some(Class::Close) => level += 1,
                Some(Class::Open) if level == 0 => {
                    end = i;
                }
                Some(Class::Open) => level -= 1,
                _ => {}
            }
        }
    }
    let taken = right.split_off(right.len() - end);
    (taken.into_iter().rev().map(|(n, _)| n).collect(), chain + 1)
}

/// The argument of a function: a bracketed expression or the next atom.
fn take_argument(right: &mut Vec<(Node, u8)>) -> (Option<Node>, u8) {
    let Some((first, chain)) = right.last() else { return (None, 0) };
    if *chain >= MAX_CHAIN {
        return (None, 0);
    }
    let mut chain = *chain;
    match class(first) {
        Some(Class::Ord) => {}
        Some(Class::Open) => {
            let mut depth = 0usize;
            let mut len = None;
            for (i, (n, c)) in right.iter().rev().take(MAX_SCAN).enumerate() {
                chain = chain.max(*c);
                match class(n) {
                    Some(Class::Open) => depth += 1,
                    Some(Class::Close) => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            len = Some(i + 1);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let (Some(len), true) = (len, chain < MAX_CHAIN) else { return (None, 0) };
            let taken = right.split_off(right.len() - len);
            return (Some(Node::Row(taken.into_iter().rev().map(|(n, _)| n).collect())), chain + 1);
        }
        _ => return (None, 0),
    }
    (right.pop().map(|(n, _)| n), chain + 1)
}
