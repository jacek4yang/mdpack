//! Parsing shared by both commands.

pub mod ast;
mod autolink;
pub mod front_matter;
pub mod html;
pub mod normalize;
pub mod outline;
pub mod parse;
mod rich_html;
pub mod scan;
pub mod slug;

use pulldown_cmark::{OffsetIter, Options, Parser};

/// CommonMark plus the GitHub extensions and TeX math.
pub fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_MATH
}

/// Events with their byte ranges in `text`, which must not include front matter
/// (see [`front_matter::split`]). The parser's own metadata extension stays off: it
/// would take any `---` … `---` in the middle of a document for metadata as well.
pub fn events(text: &str) -> OffsetIter<'_> {
    Parser::new_ext(text, options()).into_offset_iter()
}

/// A leading byte order mark is not part of the document.
pub fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{FEFF}').unwrap_or(text)
}
