# Compatibility

What this branch supports, and how each claim was checked. "Tested" means an automated test in this repository;
"inspected" means a rendered page was looked at; "external" means a separately installed program was used for QA
only and is never part of mdpack.

## Commands

| command | since | JSON | checked by |
|---------|-------|------|------------|
| `pack`, `mdpack FILE.md` | 1.0 | no (text report) | `tests/pack.rs` |
| `docx`, `--portable` | 1.0, dev | no | `tests/docx.rs`, `tests/portable.rs` |
| `unpack`, `--original`, `--best-effort`, `--reconstruct` | dev | no | `tests/roundtrip.rs`, `tests/import.rs`, acceptance |
| `inspect --json` | dev | its own object (unchanged) | `tests/portable.rs`, acceptance |
| `strip` | dev | no | `tests/portable.rs` |
| `capabilities`, `schema` | this branch | `mdpack.result/1` | acceptance |
| `init`, `check`, `build`, `preview`, `explain` | this branch | `mdpack.result/1` | acceptance |
| `query`, `patch`, `diff`, `validate` | this branch | `mdpack.result/1` | `tests/ooxml_patch.rs`, acceptance |
| `diagram` | this branch | `mdpack.result/1` | `tests/diagram_cli.rs` |
| `course check` | this branch | `mdpack.result/1` | `tests/course.rs`, acceptance |

## Builds

| build | features | what is missing |
|-------|----------|-----------------|
| default | `diagrams`, `pdf` (and `svg`) | nothing |
| `--no-default-features --features diagrams` | no PDF engine | `build --emit pdf` and `preview` report `pdf.not_built` and the DOCX is still written; diagrams and all DOCX agent commands work |
| `--no-default-features` | none | diagrams stay as source code (`diagram.raw`: a warning in draft mode, an error in final mode), SVG images are not converted, no PDF |

Every build is offline: no network access, no helper executable, no JavaScript engine, browser, TeX, Pandoc or Office
in the production path. The acceptance suite runs the release binary with an empty `PATH` and a fresh `HOME`.

## Typora features

Checked with `examples/typora-syntax.md` built as a project (`tests/acceptance.rs` and inspected previews).

| feature | DOCX | PDF |
|---------|------|-----|
| paragraphs, line breaks (two spaces, backslash, `<br>`) | yes | yes |
| ATX and Setext headings, six levels | yes | yes |
| block quotes, nested, with lists and code | yes | yes |
| callouts (`> [!NOTE]` and the rest) | a quote headed by its kind in the document language | the same |
| bullet, ordered (with start), nested and task lists | yes | yes |
| fenced and indented code, highlighting | yes | yes |
| GFM tables with alignment, inline content, three-line style | yes | yes |
| HTML tables with row and column spans | yes | yes |
| horizontal rules | yes | yes |
| footnotes, named, multi-paragraph, cited twice | yes | yes (one number per note) |
| emphasis, strong, strike, underline, `==mark==`, `^sup^`, `~sub~` | yes | yes |
| emoji shortcodes and literal emoji | yes | yes (font permitting) |
| links, reference links, autolinks, in-document anchors | yes | yes |
| images, inline and standalone with caption | yes | yes |
| inline HTML (`<sub>`, `<sup>`, `<kbd>`, `<mark>`, `<span>` colour and size, `<center>`, `<details>`) | text and its formatting | text and its formatting |
| `<iframe>`, `<video>`, `<audio>`, embeds | a link, with a note | a link, with a note |
| inline and display math, `\tag`, `\label`, references | native Word equations | Typst math |
| `[TOC]` | Word field (Word fills the page numbers) | outline with page numbers |
| `flow`, `sequence` and `mermaid` blocks | drawn | drawn |
| an invalid diagram | kept as code, with `diagram.raw` | kept as code, with `diagram.raw` |

## Diagram families

Drawn by Merman 0.13.1 in-process and measured with the document's fonts (`mdpack capabilities --json` lists them):
flowchart, sequence, architecture, class, state, ER, Gantt, pie, mindmap, timeline, gitGraph, journey, kanban,
quadrant, requirement, sankey, xychart, block, C4 and packet. Flowchart, sequence and architecture name both ends of
every edge, so `--expect-edge` is checked; for the others it is reported as `unverified`. `tests/diagram_cli.rs` draws
ten families and requires zero clipped or outside labels, and fails a deliberately clipped label.

Known gaps: Sankey with Chinese labels, ZenUML, PlantUML and Graphviz are not drawn. Class member rows are not tied to
their class box, so a member line that touches the box edge is not reported.

## Viewers

| viewer | DOCX | PDF | how |
|--------|------|-----|-----|
| LibreOffice Writer 24.2 | opens, edit-and-save round trips recovered (see the README) | n/a | external, `dev/office-roundtrip.py` |
| poppler `pdftotext`/`pdfinfo` | n/a | text, page count and labels match | external, manual |
| Microsoft Word, WPS Office | not tested | not tested | none available |
| Typora | source files only | n/a | not run |

Word lays out a DOCX itself, so mdpack reports DOCX page placement as `unverified`; the PDF placement map is measured.
