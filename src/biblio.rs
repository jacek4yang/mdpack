//! Bibliography: BibTeX input, GB/T 7714-2015 numeric output.
//!
//! Entries are read with the `biblatex` crate. Formatting follows the
//! numeric (sequential) system of GB/T 7714-2015: authors surname first,
//! foreign surnames in capitals with initials without dots, at most three
//! authors followed by `, 等` or `, et al.`, a document type code, then the
//! container, publication facts and DOI. Missing facts are reported and left
//! out; nothing is invented.

use std::collections::BTreeMap;

use biblatex::{Bibliography, ChunksExt, Entry, EntryType, Person};
use serde::Serialize;
use toml::Value;

use crate::agent::Diagnostic;

pub const STYLE: &str = "gbt7714-2015-numeric";
/// Bumped whenever the output of [`format`] changes.
pub const STYLE_VERSION: &str = "1";

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Name {
    pub family: String,
    pub given: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Reference {
    pub key: String,
    /// GB/T 7714 type code: J, C, M, D, R, P, S, N, EB/OL, A, Z.
    pub code: String,
    pub authors: Vec<Name>,
    pub title: String,
    /// Journal, proceedings or series.
    pub container: String,
    pub year: String,
    pub volume: String,
    pub number: String,
    pub pages: String,
    pub publisher: String,
    pub address: String,
    pub doi: String,
    pub url: String,
    pub urldate: String,
    pub edition: String,
    pub school: String,
    /// Source line of the entry in the .bib file (1-based), when known.
    pub line: usize,
}

/// Reads a BibTeX or BibLaTeX file. Problems name the entry key.
pub fn parse(text: &str) -> Result<(Vec<Reference>, Vec<Diagnostic>), String> {
    let bib = Bibliography::parse(text).map_err(|e| format!("{e}"))?;
    let mut out = Vec::new();
    let mut problems = Vec::new();
    for entry in bib.iter() {
        let r = from_entry(entry, text);
        for missing in missing_fields(&r) {
            problems.push(
                Diagnostic::warning("bib.missing_field", format!("entry {} has no {missing}", r.key))
                    .id(&r.key)
                    .expected(missing)
                    .repair(format!("Add {missing} to the entry from the publisher's record; mdpack leaves it out instead of guessing."), "source"),
            );
        }
        out.push(r);
    }
    Ok((out, problems))
}

fn field(entry: &Entry, key: &str) -> String {
    entry
        .get(key)
        .map(|c| c.format_verbatim())
        .unwrap_or_default()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn from_entry(entry: &Entry, text: &str) -> Reference {
    let code = match &entry.entry_type {
        EntryType::Article => "J",
        EntryType::InProceedings | EntryType::Proceedings | EntryType::InCollection => {
            if matches!(entry.entry_type, EntryType::InCollection) { "M" } else { "C" }
        }
        EntryType::Book | EntryType::InBook | EntryType::Booklet => "M",
        EntryType::PhdThesis | EntryType::MastersThesis | EntryType::Thesis => "D",
        EntryType::TechReport | EntryType::Report => "R",
        EntryType::Patent => "P",
        EntryType::Online => "EB/OL",
        _ => {
            if !field(entry, "url").is_empty() && field(entry, "journal").is_empty() {
                "EB/OL"
            } else {
                "Z"
            }
        }
    };
    let authors = entry
        .get("author")
        .and_then(|c| c.parse::<Vec<Person>>().ok())
        .unwrap_or_default()
        .into_iter()
        .map(|p| Name {
            family: [p.prefix.as_str(), p.name.as_str()]
                .iter()
                .filter(|s| !s.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(" "),
            given: p.given_name,
        })
        .collect();
    let container = [
        field(entry, "journal"),
        field(entry, "journaltitle"),
        field(entry, "booktitle"),
        field(entry, "series"),
    ]
    .into_iter()
    .find(|s| !s.is_empty())
    .unwrap_or_default();
    let year = {
        let y = field(entry, "year");
        if y.is_empty() { field(entry, "date").chars().take(4).collect() } else { y }
    };
    let line = text.find(&format!("{{{},", entry.key)).map_or(0, |i| text[..i].matches('\n').count() + 1);
    Reference {
        key: entry.key.clone(),
        code: code.to_owned(),
        authors,
        title: field(entry, "title"),
        container,
        year,
        volume: field(entry, "volume"),
        number: {
            let n = field(entry, "number");
            if n.is_empty() { field(entry, "issue") } else { n }
        },
        pages: field(entry, "pages").replace("--", "-").replace('–', "-"),
        publisher: [field(entry, "publisher"), field(entry, "institution"), field(entry, "organization")]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or_default(),
        address: {
            let a = field(entry, "address");
            if a.is_empty() { field(entry, "location") } else { a }
        },
        doi: field(entry, "doi"),
        url: field(entry, "url"),
        urldate: field(entry, "urldate"),
        edition: field(entry, "edition"),
        school: field(entry, "school"),
        line,
    }
}

fn missing_fields(r: &Reference) -> Vec<&'static str> {
    let mut m = Vec::new();
    if r.authors.is_empty() {
        m.push("author");
    }
    if r.title.is_empty() {
        m.push("title");
    }
    if r.year.is_empty() && r.code != "EB/OL" {
        m.push("year");
    }
    match r.code.as_str() {
        "J" | "C" if r.container.is_empty() => m.push(if r.code == "J" { "journal" } else { "booktitle" }),
        "EB/OL" if r.url.is_empty() && r.doi.is_empty() => m.push("url"),
        _ => {}
    }
    m
}

fn has_han(s: &str) -> bool {
    s.chars().any(crate::text::is_cjk)
}

/// `VASWANI A`, `张三`.
pub fn name(n: &Name) -> String {
    let full = format!("{}{}", n.family, n.given);
    if has_han(&full) {
        return format!("{}{}", n.family, n.given);
    }
    let family = n.family.to_uppercase();
    let initials: Vec<String> = n
        .given
        .split([' ', '-', '.'])
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.chars().next())
        .map(|c| c.to_uppercase().to_string())
        .collect();
    if initials.is_empty() { family } else { format!("{family} {}", initials.join(" ")) }
}

fn authors(list: &[Name], chinese: bool) -> String {
    let shown: Vec<String> = list.iter().take(3).map(name).collect();
    let mut s = shown.join(", ");
    if list.len() > 3 {
        s.push_str(if chinese { ", 等" } else { ", et al" });
    }
    s
}

fn end_dot(s: &mut String) {
    if !s.ends_with(['.', '?', '!', '。']) {
        s.push('.');
    }
}

/// One entry in GB/T 7714-2015 numeric style, without its `[n]`.
pub fn format(r: &Reference) -> String {
    let chinese = has_han(&r.title) || r.authors.iter().any(|a| has_han(&a.family));
    let mut s = String::new();
    if !r.authors.is_empty() {
        s.push_str(&authors(&r.authors, chinese));
        end_dot(&mut s);
        s.push(' ');
    }
    s.push_str(&r.title);
    s.push_str(&format!("[{}]", r.code));
    match r.code.as_str() {
        "J" => {
            s.push_str(". ");
            s.push_str(&r.container);
            if !r.year.is_empty() {
                s.push_str(&format!(", {}", r.year));
            }
            if !r.volume.is_empty() {
                s.push_str(&format!(", {}", r.volume));
            }
            if !r.number.is_empty() {
                s.push_str(&format!("({})", r.number));
            }
            if !r.pages.is_empty() {
                s.push_str(&format!(": {}", r.pages));
            }
        }
        "C" => {
            if !r.container.is_empty() {
                s.push_str("//");
                s.push_str(&r.container);
            }
            s.push('.');
            publication(&mut s, r);
        }
        "D" => {
            s.push('.');
            let place = if r.address.is_empty() { String::new() } else { format!("{}: ", r.address) };
            let who = if r.school.is_empty() { &r.publisher } else { &r.school };
            if !who.is_empty() || !place.is_empty() {
                s.push_str(&format!(" {place}{who}"));
            }
            if !r.year.is_empty() {
                s.push_str(&format!(", {}", r.year));
            }
        }
        "EB/OL" => {
            if !r.urldate.is_empty() {
                // [EB/OL]. (publication date)[access date]
                s.push('.');
                if !r.year.is_empty() {
                    s.push_str(&format!(" ({})", r.year));
                }
                s.push_str(&format!("[{}]", r.urldate));
            } else {
                s.push('.');
                if !r.year.is_empty() {
                    s.push_str(&format!(" {}", r.year));
                }
            }
        }
        _ => {
            s.push('.');
            if !r.edition.is_empty() {
                s.push_str(&format!(" {} ed.", r.edition));
            }
            publication(&mut s, r);
        }
    }
    end_dot(&mut s);
    if !r.url.is_empty() && (r.code == "EB/OL" || r.doi.is_empty()) {
        s.push_str(&format!(" {}.", r.url));
    }
    if !r.doi.is_empty() {
        s.push_str(&format!(" DOI:{}.", r.doi));
    }
    s
}

fn publication(s: &mut String, r: &Reference) {
    let mut part = String::new();
    if !r.address.is_empty() {
        part.push_str(&r.address);
        part.push_str(": ");
    }
    part.push_str(&r.publisher);
    if !r.year.is_empty() {
        if !part.trim().is_empty() {
            part.push_str(", ");
        }
        part.push_str(&r.year);
    }
    if !r.pages.is_empty() {
        part.push_str(&format!(": {}", r.pages));
    }
    if !part.trim().is_empty() {
        s.push(' ');
        s.push_str(part.trim_start_matches(": "));
    }
}

/// A project paper record (TOML) as one GB/T 7714 line, used on covers.
/// Only the fields present are printed.
pub fn gbt_record(v: &Value) -> String {
    let get = |k: &str| v.get(k).map(crate::template::expand::display).unwrap_or_default();
    let authors = match v.get("authors") {
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                let full = match x {
                    Value::Table(t) => {
                        t.get("name").map(crate::template::expand::display).unwrap_or_default()
                    }
                    other => crate::template::expand::display(other),
                };
                split_name(&full)
            })
            .collect(),
        _ => Vec::new(),
    };
    let r = Reference {
        key: get("key"),
        code: match get("type").as_str() {
            "journal" | "article" => "J".into(),
            _ => "C".into(),
        },
        authors,
        title: get("title"),
        container: {
            let p = get("proceedings");
            if !p.is_empty() {
                p
            } else if !get("venue_full").is_empty() {
                get("venue_full")
            } else {
                get("venue")
            }
        },
        year: get("year"),
        volume: get("volume"),
        number: get("number"),
        pages: get("pages"),
        publisher: get("publisher"),
        address: get("address"),
        doi: get("doi"),
        ..Reference::default()
    };
    format(&r)
}

/// "Ada Lovelace" -> family Lovelace, given Ada; "Lovelace, Ada" too.
pub fn split_name(full: &str) -> Name {
    let full = full.trim();
    if let Some((f, g)) = full.split_once(',') {
        return Name { family: f.trim().to_owned(), given: g.trim().to_owned() };
    }
    if has_han(full) {
        return Name { family: full.to_owned(), given: String::new() };
    }
    match full.rsplit_once(' ') {
        Some((g, f)) => Name { family: f.to_owned(), given: g.to_owned() },
        None => Name { family: full.to_owned(), given: String::new() },
    }
}

/// Bibliography entries in citation order, as Markdown paragraphs whose
/// number carries the bookmark the citations refer to.
pub fn markdown(cited: &[&str], refs: &BTreeMap<String, Reference>, heading: &str) -> String {
    let mut s = format!("# {heading}\n\n");
    for (i, key) in cited.iter().enumerate() {
        let Some(r) = refs.get(*key) else { continue };
        let name = crate::xref::bookmark("ref", key);
        s.push_str(&format!(
            "\\[[{}](mdpack:mark:{name})\\] {}\n\n",
            i + 1,
            crate::xref::escape_md(&format(r))
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gbt_7714_numeric_entries() {
        let bib = r#"
@inproceedings{vaswani2017,
  author = {Ashish Vaswani and Noam Shazeer and Niki Parmar and Jakob Uszkoreit},
  title = {Attention Is All You Need},
  booktitle = {Advances in Neural Information Processing Systems 30},
  publisher = {Curran Associates},
  address = {Red Hook},
  year = {2017},
  pages = {5998--6008}
}
@article{zhang2020,
  author = {张三 and 李四},
  title = {网络安全综述},
  journal = {计算机学报},
  year = {2020},
  volume = {43},
  number = {5},
  pages = {1--20},
  doi = {10.1000/xyz}
}
@misc{nometa, title = {Only a title}}
"#;
        let (refs, problems) = parse(bib).unwrap();
        assert_eq!(
            format(&refs[0]),
            "VASWANI A, SHAZEER N, PARMAR N, et al. Attention Is All You Need[C]//Advances in Neural Information Processing Systems 30. Red Hook: Curran Associates, 2017: 5998-6008."
        );
        assert_eq!(
            format(&refs[1]),
            "张三, 李四. 网络安全综述[J]. 计算机学报, 2020, 43(5): 1-20. DOI:10.1000/xyz."
        );
        assert!(problems.iter().any(|d| d.id.as_deref() == Some("nometa")));
        assert_eq!(name(&split_name("Jean-Pierre Dupont")), "DUPONT J P");
    }
}
