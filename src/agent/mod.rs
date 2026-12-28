//! The machine interface: one JSON result per command, structured diagnostics,
//! capability discovery and versioned schemas.
//!
//! Every command that accepts `--json` prints exactly one [`Envelope`] on stdout,
//! also when it fails. Progress and human notes go to stderr. Exit codes are
//! listed in [`exit`].

pub mod capabilities;
pub mod cli;
pub mod schema;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Identifier of the envelope format. Bumped only on incompatible changes.
pub const RESULT_SCHEMA: &str = "mdpack.result/1";

/// Process exit codes shared by all machine-mode commands.
pub mod exit {
    /// Done; no error-severity diagnostics.
    pub const OK: u8 = 0;
    /// The command failed, or a check found error-severity problems.
    pub const FAILED: u8 = 1;
    /// The command line was wrong.
    pub const USAGE: u8 = 2;
    /// `pack`: archive written, originals kept (unchanged from 1.1).
    pub const PARTIAL: u8 = 3;
    /// A patch plan was rejected before anything was written (stale digest,
    /// ambiguous or missing target, conflict, failed precondition).
    pub const REJECTED: u8 = 4;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    /// Needs a person: originality, quality of criticism, presenter visibility.
    Review,
    /// A check that could not be performed; nothing is known either way.
    Unverified,
    Warning,
    Error,
}

/// A position in an author's source file. Lines and columns are 1-based.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SourceLocation {
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    /// Byte range in the file, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub span: Option<[usize; 2]>,
}

/// A measured rectangle. Origin top-left of the page, y down, points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl BBox {
    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let r = (self.x + self.w).max(other.x + other.w);
        let b = (self.y + self.h).max(other.y + other.h);
        Self { x, y, w: r - x, h: b - y }
    }

    pub fn rounded(self) -> Self {
        let r = |v: f64| (v * 100.0).round() / 100.0;
        Self { x: r(self.x), y: r(self.y), w: r(self.w), h: r(self.h) }
    }
}

/// A concrete way to fix a problem.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Repair {
    pub description: String,
    /// What to change: `source`, `project` (persistent override in mdpack.toml),
    /// `template` or `docx` (a patch plan on the Word file only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// A machine-applicable suggestion, for example a project override or a
    /// patch plan operation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// Stable identifier such as `cover.overflow` or `xref.missing`.
    pub code: String,
    pub severity: Severity,
    pub message: String,
    /// The rule that failed, as named by the template or the checker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceLocation>,
    /// Semantic identifier of the block, as used by `query` and `explain`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Package part and node path, for diagnostics about a Word file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// 1-based page and box, only when actually measured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<BBox>,
    /// What measured `page` and `bbox` (for example `typst-0.15.1 engine layout`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub measured_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repair: Option<Repair>,
    /// Where a computed value came from: template, project override, default.
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub provenance: Vec<String>,
}

impl Diagnostic {
    pub fn new(code: &str, severity: Severity, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            severity,
            message: message.into(),
            rule: None,
            expected: None,
            observed: None,
            source: None,
            id: None,
            part: None,
            node: None,
            page: None,
            bbox: None,
            measured_by: None,
            repair: None,
            provenance: Vec::new(),
        }
    }

    pub fn error(code: &str, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Error, message)
    }

    pub fn warning(code: &str, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Warning, message)
    }

    pub fn unverified(code: &str, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Unverified, message)
    }

    pub fn review(code: &str, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Review, message)
    }

    pub fn info(code: &str, message: impl Into<String>) -> Self {
        Self::new(code, Severity::Info, message)
    }

    pub fn rule(mut self, rule: impl Into<String>) -> Self {
        self.rule = Some(rule.into());
        self
    }

    pub fn expected(mut self, v: impl Into<Value>) -> Self {
        self.expected = Some(v.into());
        self
    }

    pub fn observed(mut self, v: impl Into<Value>) -> Self {
        self.observed = Some(v.into());
        self
    }

    pub fn id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn at(mut self, source: SourceLocation) -> Self {
        self.source = Some(source);
        self
    }

    pub fn part(mut self, part: impl Into<String>, node: Option<String>) -> Self {
        self.part = Some(part.into());
        self.node = node;
        self
    }

    /// A page without a measured box (1-based).
    pub fn page(mut self, page: usize) -> Self {
        self.page = Some(page);
        self
    }

    pub fn placed(mut self, page: usize, bbox: BBox, by: &str) -> Self {
        self.page = Some(page);
        self.bbox = Some(bbox.rounded());
        self.measured_by = Some(by.to_owned());
        self
    }

    /// `scope`: where the fix belongs: `source`, `project`, `template`,
    /// `docx`, `environment` or `human`.
    pub fn repair(mut self, description: impl Into<String>, scope: &str) -> Self {
        let suggestion = self.repair.take().and_then(|r| r.suggestion);
        self.repair = Some(Repair { description: description.into(), scope: Some(scope.into()), suggestion });
        self
    }

    /// A machine-applicable fix, such as a patch plan or a config fragment.
    pub fn suggest(mut self, suggestion: Value) -> Self {
        if let Some(r) = &mut self.repair {
            r.suggestion = Some(suggestion);
        } else {
            self.repair =
                Some(Repair { description: String::new(), scope: None, suggestion: Some(suggestion) });
        }
        self
    }

    pub fn source(mut self, file: impl Into<String>, line: Option<usize>) -> Self {
        self.source = Some(SourceLocation { file: file.into(), line, column: None, span: None });
        self
    }

    pub fn provenance(mut self, p: impl Into<String>) -> Self {
        self.provenance.push(p.into());
        self
    }
}

/// Counts by severity, so a caller can decide without scanning the list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    pub errors: usize,
    pub warnings: usize,
    pub unverified: usize,
    pub review: usize,
    pub info: usize,
}

impl Tally {
    pub fn of(diagnostics: &[Diagnostic]) -> Self {
        let mut t = Self::default();
        for d in diagnostics {
            match d.severity {
                Severity::Error => t.errors += 1,
                Severity::Warning => t.warnings += 1,
                Severity::Unverified => t.unverified += 1,
                Severity::Review => t.review += 1,
                Severity::Info => t.info += 1,
            }
        }
        t
    }
}

/// The single JSON document a machine-mode command prints.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    pub schema: String,
    pub command: String,
    pub mdpack_version: String,
    pub ok: bool,
    pub exit_code: u8,
    #[serde(skip_serializing_if = "Value::is_null", default)]
    pub data: Value,
    pub diagnostics: Vec<Diagnostic>,
    pub tally: Tally,
}

impl Envelope {
    pub fn new(command: &str, data: Value, diagnostics: Vec<Diagnostic>) -> Self {
        let tally = Tally::of(&diagnostics);
        let exit_code = if tally.errors > 0 { exit::FAILED } else { exit::OK };
        Self {
            schema: RESULT_SCHEMA.into(),
            command: command.into(),
            mdpack_version: env!("CARGO_PKG_VERSION").into(),
            ok: exit_code == exit::OK,
            exit_code,
            data,
            diagnostics,
            tally,
        }
    }

    /// A failure before any result existed (unreadable input, bad usage).
    pub fn failure(command: &str, code: &str, message: &str, exit_code: u8) -> Self {
        let mut e = Self::new(command, Value::Null, vec![Diagnostic::error(code, message)]);
        e.exit_code = exit_code;
        e.ok = false;
        e
    }

    pub fn with_exit(mut self, exit_code: u8) -> Self {
        self.exit_code = exit_code;
        self.ok = exit_code == exit::OK;
        self
    }

    pub fn print(&self, compact: bool) {
        let text = if compact { serde_json::to_string(self) } else { serde_json::to_string_pretty(self) };
        match text {
            Ok(t) => say(&t),
            Err(e) => say(&format!(
                "{{\"schema\":\"{RESULT_SCHEMA}\",\"ok\":false,\"exit_code\":1,\"diagnostics\":[{{\"code\":\"internal.json\",\"severity\":\"error\",\"message\":{:?}}}]}}",
                e.to_string()
            )),
        }
    }
}

/// One line on stdout. A reader that closed the pipe (`| head`) is not an error.
pub fn say(line: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
}

/// Serialize anything for the `data` field; serialization of our own types cannot fail.
pub fn to_value<T: Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_decide_the_exit_code() {
        let e = Envelope::new("check", Value::Null, vec![Diagnostic::warning("a", "b")]);
        assert!(e.ok && e.exit_code == 0 && e.tally.warnings == 1);
        let e = Envelope::new("check", Value::Null, vec![Diagnostic::error("a", "b")]);
        assert!(!e.ok && e.exit_code == exit::FAILED);
        let json = serde_json::to_string(&e).unwrap();
        let back: Envelope = serde_json::from_str(&json).unwrap();
        assert_eq!(back.diagnostics[0].code, "a");
    }

    #[test]
    fn boxes_union() {
        let a = BBox { x: 0.0, y: 0.0, w: 10.0, h: 10.0 };
        let b = BBox { x: 5.0, y: 20.0, w: 10.0, h: 5.0 };
        assert_eq!(a.union(b), BBox { x: 0.0, y: 0.0, w: 15.0, h: 25.0 });
    }
}
