# Changelog

## 1.2.0

- Optional editable DOCX font embedding for single files, portable documents and project builds.
  Use `--embed-fonts` or `[font] embed = true`. Local directories and ZIPs work offline.
  Windows fonts are not distributed. See [font setup](https://github.com/jacek4yang/mdpack/blob/v1.2.0/docs/fonts.md).
- Local file links follow the DOCX output directory. Linked attachments must still be shared separately
  for a reader to open them directly. Pictures remain embedded.
- Desktop Word (Windows and macOS), Word for the web and WPS have not been tested.
  A LibreOffice Writer save on Linux removed embedded fonts. Regenerate from Markdown
  or use `mdpack inspect report.docx --json` to check the final file before sharing.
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

### Projects, PDF and editing

- Projects (`mdpack.toml`) with `init`, `check`, `build`, `preview` and `explain`: several Markdown files, a template,
  BibTeX references in GB/T 7714-2015 order, one numbering for figures, tables, equations and sections shared by the
  DOCX, the PDF and `build.json`, a source map, a placement map, reproducible outputs and a final mode that refuses
  placeholders.
- An in-process PDF (Typst 0.15) next to the DOCX, with page labels, roman front matter, PNG previews, font
  inventory and layout checks (overflow, margins, blank pages, stranded headings, orphan captions, tiny text).
- Templates as declarative TOML: `report`, `xidian-cyber-survey` and `xidian-graduate` (unverified); semantic ids for
  every component paragraph; per-project style overrides.
- DOCX `query`, `patch` (typed properties and raw XML, dry run, base hash, preconditions, verification, atomic,
  copy-on-write for shared headers), `diff` and `validate`, for any DOCX.
- `diagram`: twenty Mermaid families plus flow and sequence, measured; labels a layout puts past the edge now
  enlarge the drawing instead of being cut, in documents too.
- `course check`: section roles, counts by scope, evidence as recorded, recording plan and MP4 facts; never certifies.
- One JSON envelope (`mdpack.result/1`) for every agent command, with schemas, capabilities and per-command help.
- PDF writer fixes found on the Typora sample: task boxes and footnote numbers stay with their text, a footnote cited
  twice keeps one number, callouts show their kind. Repeated findings from the two writers are listed once.
- Bold Chinese in the PDF when the family has no bold face (SimHei, WenQuanYi): a thin outline, as Word does,
  reported as `font.synthetic_bold`. The lean builds (`--no-default-features`, `--features diagrams`) compile again.
- A Rust acceptance suite (`cargo test --release --locked --test acceptance`) and a checked-in agent repair example.
- Unchanged: `pack`, `docx`, `--portable`, `unpack` and its options, `inspect --json`, `strip`, exit codes and
  every package format written before.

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
