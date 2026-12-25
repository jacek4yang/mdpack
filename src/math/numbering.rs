//! Numbers and labels of display equations, read from the tokens alone.
//!
//! The same code runs twice: once over the whole document, so that references can
//! point forwards, and once more when each formula is converted.

use std::collections::HashMap;

use super::lexer::{Token, source, tokenize};
use super::symbols;
use crate::config::EquationNumbering;

/// What numbering needs to know about a display equation.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EquationInfo {
    /// The first label and tag of the block.
    pub label: Option<String>,
    pub tag: Option<String>,
    /// Uses an environment that AMS LaTeX numbers.
    pub ams: bool,
    /// Uses a starred environment, which is never numbered automatically.
    starred: bool,
    rows: Vec<Line>,
}

/// A line that can carry a number of its own; `equation` has only one.
#[derive(Debug, Clone, Default, PartialEq)]
struct Line {
    label: Option<String>,
    tag: Option<Tag>,
    /// `\nonumber`, or no equation at all.
    skip: bool,
    filled: bool,
}

/// A number as printed: `(1)`, or bare for `\tag*`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tag {
    pub text: String,
    pub bare: bool,
}

/// Reads labels, tags and the environment without converting the formula.
pub fn equation_info(tex: &str) -> EquationInfo {
    if !tex.contains('\\') {
        return EquationInfo { rows: vec![Line::default()], ..EquationInfo::default() };
    }
    Scanner { tokens: tokenize(tex), at: 0 }.scan()
}

/// Assign one visible tag to a display block. A block has a single Word
/// equation-number position; independent line tags are handled as source labels.
pub fn block_number(info: &EquationInfo, mode: EquationNumbering, counter: &mut u32) -> Option<Tag> {
    if let Some(tag) = info.rows.iter().find_map(|line| line.tag.clone()) {
        return Some(tag);
    }
    let auto = match mode {
        EquationNumbering::None => false,
        EquationNumbering::Ams => info.ams,
        EquationNumbering::All => !info.starred,
    };
    if auto && info.rows.iter().any(|line| !line.skip) {
        *counter += 1;
        Some(Tag { text: counter.to_string(), bare: false })
    } else {
        None
    }
}

pub fn block_labels(info: &EquationInfo, number: Option<&Tag>, labels: &mut HashMap<String, String>) {
    if let Some(number) = number {
        for line in &info.rows {
            if let Some(label) = &line.label {
                labels.entry(label.clone()).or_insert_with(|| number.text.clone());
            }
        }
    }
}

/// The readable text of a `\tag` argument.
pub fn tag_text(tokens: &[Token]) -> String {
    let mut out = String::new();
    for t in tokens {
        match t {
            Token::Open | Token::Close | Token::Char('$') => {}
            Token::Prime => out.push('′'),
            Token::Command(c) => match (symbols::symbol(c), symbols::space(c)) {
                (Some((s, _)), _) => out.push_str(s),
                (_, Some(_)) => out.push(' '),
                _ => {}
            },
            t => out.push_str(&source(std::slice::from_ref(t))),
        }
    }
    out.trim().to_owned()
}

struct Scanner {
    tokens: Vec<Token>,
    at: usize,
}

impl Scanner {
    fn scan(mut self) -> EquationInfo {
        let mut info = EquationInfo::default();
        let mut line = Line::default();
        // Only an environment around the whole formula decides about numbers.
        let mut outer: Option<bool> = None;
        let (mut braces, mut environments) = (0usize, 0usize);
        while let Some(t) = self.tokens.get(self.at) {
            self.at += 1;
            let Token::Command(c) = t else {
                match t {
                    Token::Space => continue,
                    Token::Open => braces += 1,
                    Token::Close => braces = braces.saturating_sub(1),
                    _ => {}
                }
                line.filled = true;
                continue;
            };
            let name = c.clone();
            let own_line = braces == 0 && environments == 1 && outer == Some(true);
            match name.as_str() {
                "begin" => {
                    let env = source(&self.group());
                    environments += 1;
                    if environments == 1 && outer.is_none() && !line.filled {
                        let base = env.trim_end_matches('*');
                        let per_line = matches!(
                            base,
                            "align"
                                | "alignat"
                                | "gather"
                                | "flalign"
                                | "eqnarray"
                                | "xalignat"
                                | "xxalignat"
                        );
                        let numbered = per_line || matches!(base, "equation" | "multline");
                        info.starred = numbered && base.len() < env.len();
                        info.ams = numbered && !info.starred;
                        outer = Some(per_line);
                        if base.contains("alignat") {
                            self.group();
                        }
                    } else {
                        line.filled = true;
                    }
                }
                "end" => {
                    self.group();
                    environments = environments.saturating_sub(1);
                }
                "\\" | "cr" | "newline" if own_line => {
                    self.bracket();
                    line.filled = true;
                    info.rows.push(std::mem::take(&mut line));
                }
                "intertext" | "shortintertext" if own_line && !line.filled => {
                    self.group();
                    info.rows.push(Line { skip: true, filled: true, ..Line::default() });
                }
                "tag" | "tag*" => {
                    let text = tag_text(&self.group());
                    info.tag.get_or_insert_with(|| text.clone());
                    line.tag = Some(Tag { text, bare: name == "tag*" });
                }
                "label" => {
                    let label = source(&self.group());
                    info.label.get_or_insert_with(|| label.clone());
                    line.label = Some(label);
                }
                "nonumber" | "notag" => line.skip = true,
                "newcommand"
                | "newcommand*"
                | "renewcommand"
                | "providecommand"
                | "DeclareMathOperator"
                | "DeclareMathOperator*" => {
                    self.group();
                    self.bracket();
                    self.bracket();
                    self.group();
                }
                "def" | "gdef" => {
                    self.group();
                    while !matches!(self.tokens.get(self.at), None | Some(Token::Open)) {
                        self.at += 1;
                    }
                    self.group();
                }
                "let" => {
                    self.group();
                    if self.tokens.get(self.at) == Some(&Token::Char('=')) {
                        self.at += 1;
                    }
                    self.group();
                }
                _ => line.filled = true,
            }
        }
        let trailing = Line { filled: false, ..line.clone() };
        if line.filled || info.rows.is_empty() {
            // A formula that only defines macros prints nothing and has no number.
            line.skip |= !line.filled && info.rows.is_empty() && outer.is_none();
            info.rows.push(line);
        } else if trailing != Line::default()
            && let Some(last) = info.rows.last_mut()
        {
            // `\\ \label{x}`: belongs to the line before.
            last.label = last.label.take().or(trailing.label);
            last.tag = last.tag.take().or(trailing.tag);
            last.skip |= trailing.skip;
        }
        info
    }

    /// A braced group without its braces, or the next token.
    fn group(&mut self) -> Vec<Token> {
        while self.tokens.get(self.at) == Some(&Token::Space) {
            self.at += 1;
        }
        let start = self.at;
        if self.tokens.get(start) != Some(&Token::Open) {
            self.at = (start + 1).min(self.tokens.len());
            return self.tokens[start..self.at].to_vec();
        }
        let mut depth = 0usize;
        while let Some(t) = self.tokens.get(self.at) {
            self.at += 1;
            match t {
                Token::Open => depth += 1,
                Token::Close => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return self.tokens[start + 1..self.at - 1].to_vec();
            }
        }
        self.tokens[start + 1..].to_vec()
    }

    /// Skip `[…]` if it comes next.
    fn bracket(&mut self) {
        if self.tokens.get(self.at) == Some(&Token::Char('['))
            && let Some(len) = self.tokens[self.at..].iter().take(200).position(|t| *t == Token::Char(']'))
        {
            self.at += len + 1;
        }
    }
}
