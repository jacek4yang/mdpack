# Changelog

## 1.1.0

- Portable Markdown archives with deduplicated local assets and rewritten paths.
- Editable DOCX with academic layout, Chinese/Latin typography, native headings, tables,
  code blocks, captions, footnotes, equations and images.
- Configurable Typora highlight, superscript, subscript, emoji and loose inline math;
  inline notes and CJK headings without a space.
- Display equation numbering and forward references; common opt-in physics macros.
- Improved three-line table padding and page-break behavior, small styles for narrow
  columns in wide tables.
- Native Mermaid, flow and sequence rendering with a source fallback on errors.

See the README for limitations, supported formats and reproducible build instructions.

## 1.2.0-dev (development branch)

- Added opt-in portable DOCX, restoring the packed Markdown project with original assets and configuration.
- Native Word source mapping with semantic comparison and partial edit reconciliation.
- Explicit original-snapshot recovery and a clean DOCX export that strips embedded mdpack source metadata.
- Reject ambiguous edits and unsafe archive paths rather than silently dropping data.
