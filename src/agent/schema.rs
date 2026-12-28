//! Versioned JSON schemas, embedded so `mdpack schema NAME --json` works offline.
//! The same files are in `schemas/` in the repository.

use serde_json::Value;

/// (name, version, what it describes)
pub const SCHEMAS: &[(&str, u32, &str)] = &[("result", 1, "the envelope every --json command prints")];

fn text(name: &str) -> Option<&'static str> {
    Some(match name {
        "result" => include_str!("../../schemas/result.schema.json"),
        _ => return None,
    })
}

/// The schema document, parsed.
pub fn get(name: &str) -> Option<Value> {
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
