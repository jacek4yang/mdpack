//! Warnings collected while a document is processed.
//!
//! Nothing that is dropped, approximated or left unresolved may pass silently:
//! every such case ends up here and is printed when the command finishes.

use std::collections::HashSet;

#[derive(Debug, Default)]
pub struct Diagnostics {
    warnings: Vec<Warning>,
    seen: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    /// 1-based line in the source file, when known.
    pub line: Option<usize>,
    pub message: String,
}

impl Diagnostics {
    /// Record a warning. The same message is kept once, at its first line.
    pub fn warn(&mut self, line: Option<usize>, message: impl Into<String>) {
        let message = message.into();
        if self.seen.insert(message.clone()) {
            self.warnings.push(Warning { line, message });
        }
    }

    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    pub fn is_empty(&self) -> bool {
        self.warnings.is_empty()
    }

    /// Print everything to stderr, prefixed like a compiler diagnostic.
    pub fn print(&self, file: &str) {
        for w in &self.warnings {
            match w.line {
                Some(n) => eprintln!("warning: {file}:{n}: {}", w.message),
                None => eprintln!("warning: {}", w.message),
            }
        }
    }
}

/// Turns byte offsets into line numbers. Offsets must be asked for in roughly
/// increasing order to stay cheap; going backwards restarts from the top.
#[derive(Debug)]
pub struct LineCounter<'a> {
    text: &'a str,
    offset: usize,
    line: usize,
}

impl<'a> LineCounter<'a> {
    pub fn new(text: &'a str) -> Self {
        Self { text, offset: 0, line: 1 }
    }

    pub fn line_at(&mut self, offset: usize) -> usize {
        let offset = offset.min(self.text.len());
        if offset < self.offset {
            (self.offset, self.line) = (0, 1);
        }
        let bytes = &self.text.as_bytes()[self.offset..offset];
        self.line += bytes.iter().filter(|&&b| b == b'\n').count();
        self.offset = offset;
        self.line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_messages_are_kept_once() {
        let mut d = Diagnostics::default();
        d.warn(Some(3), "x");
        d.warn(Some(9), "x");
        assert_eq!(d.warnings(), [Warning { line: Some(3), message: "x".into() }]);
    }

    #[test]
    fn line_numbers_work_in_any_order() {
        let mut c = LineCounter::new("a\nb\nc");
        assert_eq!(c.line_at(4), 3);
        assert_eq!(c.line_at(0), 1);
        assert_eq!(c.line_at(2), 2);
        assert_eq!(c.line_at(999), 3);
    }
}
