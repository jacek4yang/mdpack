//! Versioned JSON schemas, embedded so `mdpack schema NAME --json` works offline.
//! The same files are in `schemas/` in the repository.

use serde_json::Value;

/// (name, version, what it describes)
pub const SCHEMAS: &[(&str, u32, &str)] = &[
    ("result", 1, "the envelope every --json command prints"),
    ("query", 1, "DOCX selectors for query and patch plans"),
    ("patch", 1, "DOCX patch plans"),
    ("properties", 1, "typed DOCX properties that patch plans can set, with units"),
];

fn text(name: &str) -> Option<&'static str> {
    Some(match name {
        "result" => include_str!("../../schemas/result.schema.json"),
        "query" => include_str!("../../schemas/query.schema.json"),
        "patch" => include_str!("../../schemas/patch.schema.json"),
        _ => return None,
    })
}

/// The schema document, parsed.
pub fn get(name: &str) -> Option<Value> {
    if name == "properties" {
        return Some(serde_json::json!({
            "$id": "mdpack.properties/1",
            "title": "typed DOCX properties",
            "description": "Names for `set`/`unset` in patch plans and keys for `effective.`/`direct.` expectations. Lengths are given in the unit named; mdpack converts them to the XML units shown.",
            "properties": crate::ooxml::props::catalog(),
        }));
    }
    text(name).and_then(|t| serde_json::from_str(t).ok())
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_schema_parses_and_names_itself() {
        for (name, version, _) in super::SCHEMAS {
            let s = super::get(name).unwrap_or_else(|| panic!("{name} does not parse"));
            assert_eq!(s["$id"], format!("mdpack.{name}/{version}"));
        }
    }
}
