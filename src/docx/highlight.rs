//! Monochrome syntax highlighting: bold keywords and muted comments.
//!
//! One table-driven scanner serves all languages. It only has to know enough
//! about strings to not find keywords or comments inside them.

/// How a stretch of code is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Keyword,
    String,
    Number,
    Comment,
}

#[derive(Debug, Default)]
struct Language {
    names: &'static [&'static str],
    /// Space separated, sorted.
    keywords: &'static str,
    ignore_case: bool,
    line_comments: &'static [&'static str],
    block_comments: &'static [(&'static str, &'static str)],
    /// Quotes of strings that end with the line.
    quotes: &'static [u8],
    /// Delimiters of strings that may span lines.
    long_strings: &'static [(&'static str, &'static str)],
    /// `'` starts a literal only in the form `'x'` or `'\…'` (Rust lifetimes).
    char_literals: bool,
    /// `#` starts a comment only after whitespace (shells, YAML).
    spaced_comments: bool,
}

const C_BLOCK: &[(&str, &str)] = &[("/*", "*/")];

#[rustfmt::skip]
const LANGUAGES: &[Language] = &[
    Language { names: &["rust", "rs"], line_comments: &["//"], block_comments: C_BLOCK, quotes: b"", long_strings: &[("r#\"", "\"#"), ("\"", "\"")], char_literals: true, ignore_case: false, spaced_comments: false,
        keywords: "Self as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self static struct super trait true type union unsafe use where while yield" },
    Language { names: &["c", "h"], line_comments: &["//"], block_comments: C_BLOCK, quotes: b"\"'", long_strings: &[], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "auto bool break case char const constexpr continue default do double else enum extern false float for goto if inline int long nullptr register restrict return short signed sizeof static struct switch true typedef typeof union unsigned void volatile while" },
    Language { names: &["cpp", "c++", "cc", "cxx", "hpp", "cuda", "arduino"], line_comments: &["//"], block_comments: C_BLOCK, quotes: b"\"'", long_strings: &[("R\"(", ")\"")], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "alignas alignof auto bool break case catch char class co_await co_return co_yield concept const constexpr const_cast continue decltype default delete do double dynamic_cast else enum explicit export extern false final float for friend goto if inline int long mutable namespace new noexcept nullptr operator override private protected public reinterpret_cast requires return short signed sizeof static static_assert static_cast struct switch template this thread_local throw true try typedef typeid typename union unsigned using virtual void volatile while" },
    Language { names: &["java"], line_comments: &["//"], block_comments: C_BLOCK, quotes: b"\"'", long_strings: &[("\"\"\"", "\"\"\"")], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "abstract assert boolean break byte case catch char class const continue default do double else enum extends false final finally float for if implements import instanceof int interface long native new null package permits private protected public record return sealed short static super switch synchronized this throw throws transient true try var void volatile while yield" },
    Language { names: &["kotlin", "kt", "kts"], line_comments: &["//"], block_comments: C_BLOCK, quotes: b"\"'", long_strings: &[("\"\"\"", "\"\"\"")], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "abstract as break by catch class companion const constructor continue data do else enum false final finally for fun if import in init inline interface internal is lateinit null object open override package private protected public return sealed super suspend this throw true try typealias val var when while" },
    Language { names: &["swift"], line_comments: &["//"], block_comments: C_BLOCK, quotes: b"\"", long_strings: &[("\"\"\"", "\"\"\"")], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "Self actor as async await break case catch class continue default defer deinit do else enum extension fallthrough false fileprivate for func guard if import in init inout internal is let mutating nil open operator override private protocol public repeat required rethrows return self some static struct subscript super switch throw throws true try typealias var weak where while" },
    Language { names: &["go", "golang"], line_comments: &["//"], block_comments: C_BLOCK, quotes: b"\"'", long_strings: &[("`", "`")], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "break case chan const continue default defer else fallthrough false for func go goto if import interface iota map nil package range return select struct switch true type var" },
    Language { names: &["js", "javascript", "jsx", "mjs", "cjs", "node"], line_comments: &["//"], block_comments: C_BLOCK, quotes: b"\"'", long_strings: &[("`", "`")], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "async await break case catch class const continue debugger default delete do else export extends false finally for from function get if import in instanceof let new null of return set static super switch this throw true try typeof undefined var void while with yield" },
    Language { names: &["ts", "typescript", "tsx", "mts", "cts", "vue", "svelte"], line_comments: &["//"], block_comments: C_BLOCK, quotes: b"\"'", long_strings: &[("`", "`")], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "abstract any as async await boolean break case catch class const continue declare default delete do else enum export extends false finally for from function get if implements import in infer instanceof interface is keyof let namespace never new null number of private protected public readonly return satisfies set static string super switch this throw true try type typeof undefined unknown var void while yield" },
    Language { names: &["python", "py", "python3", "pyi", "ipython"], line_comments: &["#"], block_comments: &[], quotes: b"\"'", long_strings: &[("\"\"\"", "\"\"\""), ("'''", "'''")], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "False None True and as assert async await break case class continue def del elif else except finally for from global if import in is lambda match nonlocal not or pass raise return self try while with yield" },
    Language { names: &["ruby", "rb"], line_comments: &["#"], block_comments: &[("=begin", "=end")], quotes: b"\"'", long_strings: &[], char_literals: false, ignore_case: false, spaced_comments: true,
        keywords: "alias and begin break case class def do else elsif end ensure false for if in module next nil not or redo rescue retry return self super then true undef unless until when while yield" },
    Language { names: &["php"], line_comments: &["//", "#"], block_comments: C_BLOCK, quotes: b"\"'", long_strings: &[], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "abstract and array as break case catch class clone const continue declare default do echo else elseif empty enum extends false final finally fn for foreach function global if implements include instanceof interface isset match namespace new null or print private protected public readonly require require_once return static switch throw trait true try unset use var while yield" },
    Language { names: &["csharp", "cs", "c#"], line_comments: &["//"], block_comments: C_BLOCK, quotes: b"\"'", long_strings: &[("\"\"\"", "\"\"\""), ("@\"", "\"")], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "abstract as async await base bool break byte case catch char class const continue decimal default delegate do double else enum event explicit extern false finally fixed float for foreach get if implicit in int interface internal is lock long namespace new null object operator out override params private protected public readonly record ref return sealed set short sizeof static string struct switch this throw true try typeof uint ulong unchecked unsafe using var virtual void volatile when where while yield" },
    Language { names: &["sh", "bash", "shell", "zsh", "fish", "ksh", "console", "dockerfile", "docker", "makefile", "make"], line_comments: &["#"], block_comments: &[], quotes: b"", long_strings: &[("\"", "\""), ("'", "'")], char_literals: false, ignore_case: false, spaced_comments: true,
        keywords: "ADD CMD COPY ENTRYPOINT ENV EXPOSE FROM RUN USER VOLUME WORKDIR break case continue do done elif else esac eval exec exit export fi for function if in local readonly return select set shift source then trap unset until while" },
    Language { names: &["sql", "mysql", "postgresql", "postgres", "plsql", "sqlite", "tsql"], line_comments: &["--"], block_comments: C_BLOCK, quotes: b"", long_strings: &[("'", "'"), ("\"", "\"")], char_literals: false, ignore_case: true, spaced_comments: false,
        keywords: "add all alter and as asc begin between by case check column commit constraint create cross database default delete desc distinct drop else end exists false foreign from full function grant group having if in index inner insert into is join key left like limit not null offset on or order outer over partition primary references returning right rollback row rows select set table then transaction trigger true truncate union unique update using values view when where with" },
    Language { names: &["toml", "ini", "cfg", "conf", "properties"], line_comments: &["#", ";"], block_comments: &[], quotes: b"\"'", long_strings: &[("\"\"\"", "\"\"\""), ("'''", "'''")], char_literals: false, ignore_case: false, spaced_comments: true,
        keywords: "false true" },
    Language { names: &["yaml", "yml"], line_comments: &["#"], block_comments: &[], quotes: b"\"'", long_strings: &[], char_literals: false, ignore_case: false, spaced_comments: true,
        keywords: "false no null true yes" },
    Language { names: &["json", "jsonc", "json5"], line_comments: &["//"], block_comments: C_BLOCK, quotes: b"\"", long_strings: &[], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "false null true" },
    Language { names: &["lua"], line_comments: &["--"], block_comments: &[("--[[", "]]")], quotes: b"\"'", long_strings: &[("[[", "]]")], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "and break do else elseif end false for function goto if in local nil not or repeat return then true until while" },
    Language { names: &["r", "julia", "jl"], line_comments: &["#"], block_comments: &[], quotes: b"\"", long_strings: &[], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "FALSE NA NULL TRUE begin break do else elseif end false for function if import in let library local module next nothing repeat return struct true try using while" },
    Language { names: &["matlab", "octave"], line_comments: &["%"], block_comments: &[("%{", "%}")], quotes: b"\"", long_strings: &[], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "break case catch classdef continue else elseif end for function global if methods otherwise parfor persistent properties return switch try while" },
    Language { names: &["html", "xml", "svg", "xhtml", "markdown", "md"], line_comments: &[], block_comments: &[("<!--", "-->")], quotes: b"", long_strings: &[], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "" },
    Language { names: &["css", "scss", "less"], line_comments: &[], block_comments: C_BLOCK, quotes: b"\"'", long_strings: &[], char_literals: false, ignore_case: false, spaced_comments: false,
        keywords: "" },
];

/// Scans a code block line by line.
#[derive(Debug)]
pub struct Highlighter {
    mode: Mode,
    /// End delimiter and kind of a comment or string left open by an earlier line.
    open: Option<(&'static str, Kind)>,
}

#[derive(Debug, Clone, Copy)]
enum Mode {
    Table(&'static Language),
    Diff,
}

impl Highlighter {
    /// `None` for unknown languages: their code is set plain.
    pub fn for_language(info: &str) -> Option<Self> {
        // ```rust,ignore or ```{.python .numberLines}
        let name = info
            .split(|c: char| c.is_whitespace() || matches!(c, ',' | '{' | '}' | ':'))
            .find(|s| !s.is_empty())?
            .trim_start_matches('.');
        let is = |n: &&str| n.eq_ignore_ascii_case(name);
        let mode = if ["diff", "patch"].iter().any(is) {
            Mode::Diff
        } else {
            Mode::Table(LANGUAGES.iter().find(|l| l.names.iter().any(is))?)
        };
        Some(Self { mode, open: None })
    }

    /// Emits the line in pieces; joined together they are the unchanged line.
    pub fn line<'t>(&mut self, line: &'t str, mut emit: impl FnMut(Kind, &'t str)) {
        if line.is_empty() {
            return;
        }
        let lang = match self.mode {
            Mode::Table(lang) => lang,
            Mode::Diff => {
                let kind = match line.as_bytes()[0] {
                    b'+' => Kind::Keyword,
                    b'-' | b'@' => Kind::Comment,
                    _ => Kind::Plain,
                };
                return emit(kind, line);
            }
        };

        let b = line.as_bytes();
        let mut plain = 0; // start of pending plain text
        let mut i = 0;
        let mut flush = |from: usize, to: usize, kind: Kind, end: usize| {
            if from < to {
                emit(Kind::Plain, &line[from..to]);
            }
            if to < end {
                emit(kind, &line[to..end]);
            }
        };

        while i < b.len() {
            if let Some((end, kind)) = self.open {
                let stop = close(&line[i..], end, kind == Kind::String);
                self.open = stop.is_none().then_some((end, kind));
                let stop = stop.map_or(b.len(), |n| i + n);
                flush(plain, i, kind, stop);
                (plain, i) = (stop, stop);
                continue;
            }
            let rest = &line[i..];
            if let Some(&(start, end)) = lang.block_comments.iter().find(|(s, _)| rest.starts_with(s)) {
                let stop = close(&rest[start.len()..], end, false);
                self.open = stop.is_none().then_some((end, Kind::Comment));
                let stop = stop.map_or(b.len(), |n| i + start.len() + n);
                flush(plain, i, Kind::Comment, stop);
                (plain, i) = (stop, stop);
                continue;
            }
            let spaced = !lang.spaced_comments || i == 0 || b[i - 1].is_ascii_whitespace();
            if spaced && lang.line_comments.iter().any(|c| rest.starts_with(c)) {
                flush(plain, i, Kind::Comment, b.len());
                return;
            }
            if let Some(&(start, end)) = lang.long_strings.iter().find(|(s, _)| rest.starts_with(s)) {
                let stop = close(&rest[start.len()..], end, true);
                self.open = stop.is_none().then_some((end, Kind::String));
                let stop = stop.map_or(b.len(), |n| i + start.len() + n);
                flush(plain, i, Kind::String, stop);
                (plain, i) = (stop, stop);
                continue;
            }
            if lang.quotes.contains(&b[i]) {
                // An unterminated quote is most likely an apostrophe.
                let quote = &rest[..1];
                match close(&rest[1..], quote, true) {
                    Some(n) => {
                        let stop = (i + n + 1).min(b.len());
                        flush(plain, i, Kind::String, stop);
                        (plain, i) = (stop, stop);
                    }
                    None => i += 1,
                }
                continue;
            }
            if lang.char_literals && b[i] == b'\'' {
                let len = char_literal(rest);
                if len > 1 {
                    flush(plain, i, Kind::String, i + len);
                    plain = i + len;
                }
                i += len;
                continue;
            }
            if b[i].is_ascii_alphanumeric() || b[i] == b'_' {
                let len = b[i..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'_').count();
                let kind = if b[i].is_ascii_digit() {
                    Kind::Number
                } else if is_keyword(lang, &rest[..len]) {
                    Kind::Keyword
                } else {
                    Kind::Plain
                };
                if kind != Kind::Plain {
                    flush(plain, i, kind, i + len);
                    plain = i + len;
                }
                i += len;
                continue;
            }
            i += 1;
            while !line.is_char_boundary(i) {
                i += 1;
            }
        }
        flush(plain, b.len(), Kind::Plain, b.len());
    }
}

/// Offset just past `end`, honouring backslash escapes in strings.
fn close(s: &str, end: &str, escapes: bool) -> Option<usize> {
    if !escapes {
        return s.find(end).map(|i| i + end.len());
    }
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(end.as_bytes()) {
            return Some(i + end.len());
        }
        i += if b[i] == b'\\' { 2 } else { 1 };
    }
    None
}

/// Length of a Rust character literal at the start of `s`, or 1 for a lifetime.
fn char_literal(s: &str) -> usize {
    let mut chars = s.char_indices().skip(1);
    match chars.next() {
        Some((_, '\\')) => close(&s[1..], "'", true).map_or(1, |n| n + 1),
        Some(_) => match chars.next() {
            Some((i, '\'')) => i + 1,
            _ => 1,
        },
        None => 1,
    }
}

fn is_keyword(lang: &Language, word: &str) -> bool {
    lang.keywords.split(' ').any(|k| if lang.ignore_case { k.eq_ignore_ascii_case(word) } else { k == word })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Marks keywords with `*…*` and comments with `/…/`.
    fn show(lang: &str, code: &str) -> String {
        let mut h = Highlighter::for_language(lang).unwrap();
        let mut out = String::new();
        for line in code.split('\n') {
            let mut joined = String::new();
            h.line(line, |kind, part| {
                joined.push_str(part);
                match kind {
                    Kind::Plain => out.push_str(part),
                    Kind::Keyword => out.push_str(&format!("*{part}*")),
                    Kind::String | Kind::Number => out.push_str(part),
                    Kind::Comment => out.push_str(&format!("<{part}>")),
                }
            });
            assert_eq!(joined, line, "text must survive unchanged");
            out.push('|');
        }
        out
    }

    #[test]
    fn rust_code() {
        assert_eq!(
            show("rust,ignore", "pub fn f<'a>(c: char) { 'x'; '\\''; \"if // no\" } // 注释 if"),
            "*pub* *fn* f<'a>(c: char) { 'x'; '\\''; \"if // no\" } <// 注释 if>|"
        );
        assert_eq!(show("rs", "a /* b\nfn */ fn"), "a </* b>|<fn */> *fn*|");
    }

    #[test]
    fn strings_and_comments_across_lines() {
        assert_eq!(
            show("python", "x = \"\"\"if\nfor\"\"\" # c\nif x:"),
            "x = \"\"\"if|for\"\"\" <# c>|*if* x:|"
        );
        assert_eq!(show("js", "`a\nif ${b}` // c"), "`a|if ${b}` <// c>|");
    }

    #[test]
    fn other_languages() {
        assert_eq!(show("SQL", "SELECT a FROM t -- x"), "*SELECT* a *FROM* t <-- x>|");
        assert_eq!(show("bash", "echo $# a#b # c"), "echo $# a#b <# c>|");
        assert_eq!(show("lua", "--[[ x\n]] end -- y"), "<--[[ x>|<]]> *end* <-- y>|");
        assert_eq!(show("diff", "+a\n-b\n c"), "*+a*|<-b>| c|");
        assert_eq!(show("{.python .numberLines}", "it's if"), "it's *if*|");
        assert!(Highlighter::for_language("").is_none() && Highlighter::for_language("text").is_none());
    }

    #[test]
    fn odd_input_never_panics() {
        for lang in LANGUAGES.iter().map(|l| l.names[0]) {
            for code in ["'", "\"", "\\", "\"\\", "'\\", "中'文\"—`", "/*", "'''", "é'", "--[[", "'中"]
            {
                show(lang, code);
            }
        }
    }
}
