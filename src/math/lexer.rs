//! Splits TeX source into tokens.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    /// `\name` or `\` plus one other character, without the backslash.
    Command(String),
    Char(char),
    Open,
    Close,
    Sup,
    Sub,
    Align,
    Prime,
    Space,
    /// `#1` in a macro body.
    Param(u8),
}

pub fn tokenize(src: &str) -> Vec<Token> {
    let mut out = Vec::with_capacity(src.len());
    let mut chars = src.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next() {
                Some(l) if l.is_ascii_alphabetic() => {
                    let mut name = String::from(l);
                    while let Some(l) = chars.next_if(char::is_ascii_alphabetic) {
                        name.push(l);
                    }
                    if let Some(star) = chars.next_if(|&c| c == '*' && has_starred_form(&name)) {
                        name.push(star);
                    }
                    // Kept as a token for `\text`; math mode skips it.
                    Token::Command(name)
                }
                Some(l) if l.is_whitespace() => Token::Command(" ".into()),
                Some(l) => Token::Command(l.into()),
                None => Token::Char('\\'),
            },
            '{' => Token::Open,
            '}' => Token::Close,
            '^' => Token::Sup,
            '_' => Token::Sub,
            '&' => Token::Align,
            '\'' | '’' => Token::Prime,
            '~' => Token::Command(" ".into()),
            '%' => {
                while chars.next().is_some_and(|c| c != '\n') {}
                continue;
            }
            '#' => match chars.peek().and_then(|c| c.to_digit(10)) {
                Some(n @ 1..=9) => {
                    chars.next();
                    Token::Param(n as u8)
                }
                _ => Token::Char('#'),
            },
            c if c.is_whitespace() => {
                if out.last() == Some(&Token::Space) {
                    continue;
                }
                Token::Space
            }
            c => Token::Char(c),
        });
    }
    out
}

fn has_starred_form(name: &str) -> bool {
    matches!(name, "operatorname" | "tag" | "hspace" | "vspace" | "DeclareMathOperator" | "newcommand")
}

/// The source text of tokens, for arguments that are not math.
pub fn source(tokens: &[Token]) -> String {
    let mut out = String::new();
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Token::Command(n) => {
                out.push('\\');
                out.push_str(n);
                let glued = matches!(tokens.get(i + 1), Some(Token::Char(c)) if c.is_ascii_alphabetic());
                if glued && n.ends_with(|c: char| c.is_ascii_alphabetic()) {
                    out.push(' ');
                }
            }
            Token::Char(c) => out.push(*c),
            Token::Open => out.push('{'),
            Token::Close => out.push('}'),
            Token::Sup => out.push('^'),
            Token::Sub => out.push('_'),
            Token::Align => out.push('&'),
            Token::Prime => out.push('\''),
            Token::Space => out.push(' '),
            Token::Param(n) => {
                out.push('#');
                out.push(char::from(b'0' + n));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for s in ["\\alpha x^{2}_1", "\\{a\\} \\, b'", "\\operatorname*{arg}", "#1 & \\\\"] {
            assert_eq!(source(&tokenize(s)), s);
        }
        assert_eq!(source(&tokenize("a  % note\n b")), "a b");
    }
}
