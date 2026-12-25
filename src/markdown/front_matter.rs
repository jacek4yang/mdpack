//! The small part of YAML that occurs in Markdown front matter: scalars, quoted
//! strings, inline and dash lists, and block scalars. Nested maps are ignored.

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrontMatter {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub authors: Vec<String>,
    pub date: Option<String>,
    pub summary: Option<String>,
    pub keywords: Vec<String>,
    /// Typora's `typora-root-url`: base folder for image paths starting with `/`.
    pub root_url: Option<String>,
}

/// Splits front matter off the document: the YAML between the `---` lines and the
/// offset of the text behind it. A document that merely starts with a rule is
/// left alone.
pub fn split(text: &str) -> Option<(&str, usize)> {
    let mut lines = text.split_inclusive('\n');
    let first = lines.next()?;
    if first.trim_end() != "---" {
        return None;
    }
    let start = first.len();
    let mut end = start;
    for (i, line) in lines.enumerate() {
        let t = line.trim_end();
        if i == 0 && t.is_empty() {
            return None;
        }
        if t == "---" || t == "..." {
            let yaml = &text[start..end];
            let plausible = yaml.lines().any(|l| entry(l).is_some());
            return plausible.then_some((yaml, end + line.len()));
        }
        end += line.len();
    }
    None
}

#[derive(Debug)]
enum Value {
    Text(String),
    List(Vec<String>),
}

impl Value {
    fn text(self) -> Option<String> {
        let s = match self {
            Self::Text(s) => s,
            Self::List(l) => l.join(", "),
        };
        (!s.is_empty()).then_some(s)
    }

    /// A list, or a scalar separated by the usual delimiters.
    fn list(self, separators: &[char]) -> Vec<String> {
        match self {
            Self::List(l) => l,
            Self::Text(s) => {
                s.split(separators).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
            }
        }
    }
}

/// `yaml` is the text between the `---` lines.
pub fn parse(yaml: &str) -> FrontMatter {
    let mut out = FrontMatter::default();
    let mut description = None;
    let mut tags = Vec::new();
    let lines: Vec<&str> = yaml.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let Some((key, rest)) = entry(lines[i]) else {
            i += 1;
            continue;
        };
        i += 1;
        let body_start = i;
        while i < lines.len() && (lines[i].trim().is_empty() || lines[i].starts_with([' ', '\t', '-'])) {
            i += 1;
        }
        let value = value(rest, &lines[body_start..i]);
        match key.to_lowercase().as_str() {
            "title" | "标题" | "题目" => out.title = value.text(),
            "subtitle" | "副标题" => out.subtitle = value.text(),
            "author" | "authors" | "作者" => out.authors = value.list(&[',', '，', '、', ';', '；']),
            "date" | "日期" => out.date = value.text(),
            "abstract" | "summary" | "摘要" => out.summary = value.text(),
            "description" | "描述" => description = value.text(),
            "keywords" | "keyword" | "关键词" | "关键字" => {
                out.keywords = value.list(&[',', '，', '、', ';', '；']);
            }
            "tags" | "标签" => tags = value.list(&[',', '，', '、', ';', '；']),
            "typora-root-url" => out.root_url = value.text(),
            _ => {}
        }
    }
    out.summary = out.summary.or(description);
    if out.keywords.is_empty() {
        out.keywords = tags;
    }
    out
}

/// `key: rest` at the left margin.
fn entry(line: &str) -> Option<(&str, &str)> {
    if line.starts_with([' ', '\t', '#', '-']) {
        return None;
    }
    let (key, rest) = line.split_once(':')?;
    let spaced = rest.is_empty() || rest.starts_with([' ', '\t', '\r']);
    (spaced && !key.trim().is_empty()).then(|| (key.trim().trim_matches(['"', '\'']), rest.trim()))
}

fn value(rest: &str, body: &[&str]) -> Value {
    let rest = strip_comment(rest);
    if let Some(style) = rest.chars().next().filter(|c| matches!(c, '|' | '>')) {
        return Value::Text(block_scalar(body, style == '|'));
    }
    if let Some(inner) = rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        return Value::List(split_inline_list(inner));
    }
    if rest.is_empty() {
        let items: Vec<String> = body
            .iter()
            .filter_map(|l| l.trim_start().strip_prefix('-'))
            .map(|l| {
                let item = strip_comment(l.trim());
                // `- name: Jacek` in author lists
                let item = item.strip_prefix("name:").map_or(item, str::trim);
                unquote(item)
            })
            .filter(|s| !s.is_empty())
            .collect();
        if !items.is_empty() {
            return Value::List(items);
        }
    }
    // A plain or quoted scalar may continue on indented lines.
    let mut text = rest.to_owned();
    for l in body.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(l);
    }
    Value::Text(unquote(&text))
}

fn strip_comment(s: &str) -> &str {
    if s.starts_with(['"', '\'']) {
        return s;
    }
    s.find(" #").map_or(s, |i| s[..i].trim_end())
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            match (c, c == '\\') {
                (_, true) => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(other) => out.push(other),
                    None => out.push('\\'),
                },
                (c, _) => out.push(c),
            }
        }
        return out;
    }
    s.strip_prefix('\'')
        .and_then(|r| r.strip_suffix('\''))
        .map_or_else(|| s.to_owned(), |i| i.replace("''", "'"))
}

fn split_inline_list(s: &str) -> Vec<String> {
    let mut items = Vec::new();
    let (mut quote, mut start) = (None, 0);
    for (i, c) in s.char_indices() {
        match (c, quote) {
            ('"' | '\'', None) if s[start..i].trim().is_empty() => quote = Some(c),
            (c, Some(q)) if c == q => quote = None,
            (',' | '，', None) => {
                items.push(unquote(&s[start..i]));
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    items.push(unquote(&s[start..]));
    items.retain(|s| !s.is_empty());
    items
}

fn block_scalar(body: &[&str], literal: bool) -> String {
    let indent = body
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let mut out = String::new();
    for line in body {
        let line = line.get(indent..).unwrap_or("").trim_end();
        if literal || line.is_empty() {
            out.push_str(line);
            out.push('\n');
        } else {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push(' ');
            }
            out.push_str(line);
        }
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn common_keys() {
        let f = parse(
            "title: \"A: b\\\"c\" \nauthor:\n  - 张三\n  - name: Li\ndate: 2026-01-02 # today\n\
             tags: [rust, 'a, b', 中文]\nabstract: >\n  one\n  two\n\n  three\ntypora-root-url: ../img\nnested:\n  title: no\n",
        );
        assert_eq!(f.title.as_deref(), Some("A: b\"c"));
        assert_eq!(f.authors, ["张三", "Li"]);
        assert_eq!(f.date.as_deref(), Some("2026-01-02"));
        assert_eq!(f.keywords, ["rust", "a, b", "中文"]);
        assert_eq!(f.summary.as_deref(), Some("one two\nthree"));
        assert_eq!(f.root_url.as_deref(), Some("../img"));
    }

    #[test]
    fn chinese_keys_and_separators() {
        let f = parse("标题: 论文\n作者: 甲、乙\n关键词: 一；二\n摘要: |\n  第一行\n  第二行");
        assert_eq!(f.title.as_deref(), Some("论文"));
        assert_eq!((f.authors.len(), f.keywords.len()), (2, 2));
        assert_eq!(f.summary.as_deref(), Some("第一行\n第二行"));
    }

    #[test]
    fn a_rule_is_not_front_matter() {
        assert_eq!(split("---\n\ntext\n\n---\n"), None);
        assert_eq!(split("---\njust text\n---\n"), None);
        assert_eq!(split("---\ntitle: x\nno end"), None);
        assert_eq!(
            split("---\r\ntitle: x\r\n---\r\nbody").map(|(y, n)| (y, &"---\r\ntitle: x\r\n---\r\nbody"[n..])),
            Some(("title: x\r\n", "body"))
        );
    }
}
