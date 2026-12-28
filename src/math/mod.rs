//! LaTeX math to Office Math (OMML).
//!
//! `lexer` → `parser` (a tolerant recursive descent with macros) → `omml`.

mod chem;
mod lexer;
mod numbering;
mod omml;
mod parser;
mod symbols;
mod typst;

/// Converts formulas; macros and labels stay available for later ones.
#[derive(Debug, Default)]
pub struct MathContext {
    definitions: parser::Definitions,
    counter: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MathOutput {
    /// Children of `<m:oMath>`.
    pub omml: String,
    /// Portable variant for LibreOffice, only where it would misread `omml`.
    pub fallback: Option<String>,
    /// Content of `\tag{…}`, without parentheses.
    pub tag: Option<String>,
    /// Commands that could not be translated and were kept as text.
    pub problems: Vec<String>,
    /// `\label` of the formula, if any.
    pub label: Option<String>,
}

pub use numbering::{EquationInfo, equation_info};

impl MathContext {
    /// `equations` in document order; numbers are assigned according to `cfg.math.numbering`.
    pub fn new(equations: &[EquationInfo], cfg: &crate::config::Config) -> Self {
        let mut context = Self::default();
        let mut counter = 0;
        for info in equations {
            let number = numbering::block_number(info, cfg.math.numbering, &mut counter);
            numbering::block_labels(info, number.as_ref(), &mut context.definitions.labels);
        }
        context
    }

    /// Macros defined by `\newcommand` etc. stay available for later formulas.
    /// A formula that only defines macros yields an empty `omml`.
    pub fn convert(&mut self, tex: &str, display: bool, cfg: &crate::config::Config) -> MathOutput {
        let number = if display {
            numbering::block_number(&equation_info(tex), cfg.math.numbering, &mut self.counter)
        } else {
            None
        };
        let mut parser = parser::Parser::new(tex, &mut self.definitions);
        parser.physics = cfg.math.physics;
        let tree = parser.parse();
        let (tag, problems) = (parser.tag.take(), std::mem::take(&mut parser.problems));
        let label = parser.label.clone();
        let (omml, fallback) =
            if parser::is_empty(&tree) { Default::default() } else { omml::write(&tree, display, cfg) };
        let tag = number.map(|tag| tag.text).or(tag);
        MathOutput { omml, fallback, tag, problems, label }
    }

    /// The same formula as Typst math source, for the PDF. `omml` of the
    /// result holds the Typst code; `fallback` is unused.
    pub fn convert_typst(&mut self, tex: &str, display: bool, cfg: &crate::config::Config) -> MathOutput {
        let number = if display {
            numbering::block_number(&equation_info(tex), cfg.math.numbering, &mut self.counter)
        } else {
            None
        };
        let mut parser = parser::Parser::new(tex, &mut self.definitions);
        parser.physics = cfg.math.physics;
        let tree = parser.parse();
        let (tag, problems) = (parser.tag.take(), std::mem::take(&mut parser.problems));
        let label = parser.label.clone();
        let code = if parser::is_empty(&tree) { String::new() } else { typst::write(&tree) };
        let tag = number.map(|tag| tag.text).or(tag);
        MathOutput { omml: code, fallback: None, tag, problems, label }
    }
}
