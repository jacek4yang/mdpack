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

- Portable DOCX that embeds the Markdown project, its assets and configuration, restoring it byte for byte when the
  document is unedited.
- Source-aware reconciliation of edited portable DOCX: blocks are matched by content, edits are patched into the
  original Markdown, unchanged syntax, whitespace, references, formulas and image paths are kept, and the result is
  verified by typesetting it again. Inserts, deletions, copies, moves, splits, merges, list items, task boxes,
  footnotes and repeated cycles are covered.
- Strict and `--best-effort` unpack, with a recovery report listing every block that was kept, approximated or rebuilt.
- `mdpack unpack` rebuilds ordinary DOCX (tested with LibreOffice-written files) as a Typora project (lists, tables with merged
  cells, notes, equations, links, code, captions, deduplicated pictures); `--reconstruct` forces this mode.
- `mdpack inspect [--json]`: package, content, source integrity, edits and the recovery mode `unpack` would use.
- `--original` and `strip` kept; stripped documents carry none of the embedded Markdown or attachments.
- Hardened DOCX and archive reading: bounded decompression, entry limits, path and relationship checks, no external
  fetching, no DTDs; atomic output.
- Thesis typesetting options: chapter heading numbering (`第1章`, `1.1`), roman page numbers for front matter,
  contents on its own page, fixed line height.
- Formulas with an unmatched bracket such as `[a,b)` are written so that LibreOffice keeps them.
- Verified with LibreOffice 24.2 edit-and-save cycles on a long Chinese thesis; Word and WPS round trips not yet tested.
