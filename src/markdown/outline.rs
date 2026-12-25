//! Facts about the whole document that the DOCX writer needs up front.

use crate::config::Config;
use std::collections::{HashMap, HashSet};

use super::ast::{Block, BlockKind, Inline};
use super::front_matter::{self, FrontMatter};
use super::parse::{self, plain_text};
use super::slug::fragment;

#[derive(Debug, Clone, Default)]
pub struct Outline {
    pub front_matter: Option<FrontMatter>,
    pub headings: Vec<HeadingInfo>,
    /// Decoded, lower-cased fragments of `[x](#fragment)` links.
    pub anchors: HashSet<String>,
    /// Uses per footnote label (lower-cased).
    pub footnote_uses: HashMap<String, u32>,
    pub has_toc: bool,
    /// Chinese makes up a relevant part of the text.
    pub cjk: bool,
    /// The document starts with its only level-1 heading.
    pub leading_title: bool,
    /// Every display equation in document order, for numbering and `\ref`.
    pub equations: Vec<crate::math::EquationInfo>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeadingInfo {
    pub level: u8,
    pub slug: String,
    pub text: String,
}

/// `text` is normalized text. This runs the same parser as the writer does, so
/// slugs and nesting agree by construction.
pub fn outline(text: &str, cfg: &Config) -> Outline {
    let mut scan = Scan::default();
    scan.out.front_matter = front_matter::split(text).map(|(yaml, _)| front_matter::parse(yaml));
    if let Some(title) = scan.out.front_matter.as_ref().and_then(|f| f.title.clone()) {
        scan.count(&title);
    }
    for (i, block) in parse::blocks(text, cfg).enumerate() {
        scan.out.leading_title |= i == 0 && matches!(block.kind, BlockKind::Heading { level: 1, .. });
        scan.block(&block);
    }
    let mut out = scan.out;
    out.leading_title &= out.headings.iter().filter(|h| h.level == 1).count() == 1;
    // About one Chinese character per ten Latin letters already means Chinese prose.
    out.cjk = scan.cjk > 0 && scan.cjk * 10 >= scan.latin;
    out
}

#[derive(Default)]
struct Scan {
    out: Outline,
    cjk: usize,
    latin: usize,
}

impl Scan {
    fn blocks(&mut self, blocks: &[Block<'_>]) {
        blocks.iter().for_each(|b| self.block(b));
    }

    fn block(&mut self, block: &Block<'_>) {
        match &block.kind {
            BlockKind::Heading { level, content, slug } => {
                let text = plain_text(content).split_whitespace().collect::<Vec<_>>().join(" ");
                self.out.headings.push(HeadingInfo { level: *level, slug: slug.clone(), text });
                self.inlines(content);
            }
            BlockKind::Paragraph(content) => self.inlines(content),
            BlockKind::Quote { blocks, .. }
            | BlockKind::Aligned { blocks, .. }
            | BlockKind::FootnoteDefinition { blocks, .. } => self.blocks(blocks),
            BlockKind::List(list) => list.items.iter().for_each(|i| self.blocks(&i.blocks)),
            BlockKind::Table(t) => {
                t.head.iter().chain(&t.body).flatten().for_each(|c| self.blocks(&c.blocks))
            }
            BlockKind::Toc => self.out.has_toc = true,
            BlockKind::Math(tex) => self.out.equations.push(crate::math::equation_info(tex)),
            BlockKind::Code { .. } | BlockKind::Rule | BlockKind::PageBreak => {}
        }
    }

    fn inlines(&mut self, inlines: &[Inline<'_>]) {
        for inline in inlines {
            match inline {
                Inline::Text(t) => self.count(t),
                Inline::Styled { content, .. } => self.inlines(content),
                Inline::Link { dest, content, .. } => {
                    if dest.len() > 1 && dest.starts_with('#') {
                        self.out.anchors.insert(fragment(dest));
                    }
                    self.inlines(content);
                }
                Inline::FootnoteReference(label) => {
                    *self.out.footnote_uses.entry(label.to_lowercase()).or_default() += 1;
                }
                _ => {}
            }
        }
    }

    fn count(&mut self, text: &str) {
        for b in text.bytes() {
            // E3..=E9 lead the CJK blocks below U+A000.
            self.cjk += usize::from(matches!(b, 0xE3..=0xE9));
            self.latin += usize::from(b.is_ascii_alphabetic());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(text: &str) -> Outline {
        super::outline(text, &Config::default())
    }

    #[test]
    fn collects_everything() {
        let o = outline(
            "---\ntitle: T\n---\n# 标题\n\n[TOC]\n\n## A b\n\n中文 [x](#A-%E4%B8%AD) y[^N] z[^n]\n\n> ## A b\n\n[^n]: note\n",
        );
        assert_eq!(o.front_matter.unwrap().title.as_deref(), Some("T"));
        let got: Vec<_> = o.headings.iter().map(|h| (h.level, h.slug.as_str())).collect();
        assert_eq!(got, [(1, "标题"), (2, "a-b"), (2, "a-b-1")]);
        assert!(o.anchors.contains("a-中"));
        assert_eq!(o.footnote_uses.get("n"), Some(&2));
        assert!(o.has_toc && o.cjk && o.leading_title);
    }

    #[test]
    fn language_and_title() {
        let o = outline("# One\n\nPlain English text with a single 中 character in it.\n\n# Two\n");
        assert!(!o.cjk && !o.leading_title);
        assert!(!outline("intro\n\n# One\n").leading_title);
    }
}
