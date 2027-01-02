# mdpack

> Native Markdown packaging and editable Word typesetting in a single Rust CLI.
> See [Releases](https://github.com/jacek4yang/mdpack/releases) for downloadable builds.

Two things Markdown needs before it can leave your computer:

```
mdpack pack note.md     # note.zip: the document plus every local file it uses, links rewritten
mdpack docx note.md     # note.docx: an editable Word document in a restrained Chinese academic style
```

One native binary, written in Rust. No Pandoc, Python, Node.js, LaTeX or Office installation is needed, and
nothing is downloaded or uploaded.

For agents and for multi-file documents, the same binary builds a project to DOCX and PDF from a template, edits
existing DOCX files under guard, and answers every command with one JSON object:

```
mdpack init --template report "my report" --json     # also xidian-cyber-survey, xidian-graduate
mdpack build "my report" --emit docx,pdf --json      # out/*.docx, out/*.pdf, a placement map and a source map
mdpack patch in.docx --plan plan.json -o out.docx --json   # atomic; untouched parts stay byte-identical
```

See [Projects and agents](#projects-and-agents).

## Build

Rust 1.95 or later.

```
cargo build --release          # target/release/mdpack
cargo install --path .         # or install it
```

The default features are `diagrams` (including SVG) and `pdf`. `--no-default-features` omits the PDF engine and diagrams:
diagrams then stay source code and SVG images appear as a visible placeholder, each with a warning.

## mdpack pack

```
note.zip
└── note/
    ├── note.md          only link destinations differ from the original
    └── assets/
        ├── image-1.png
        └── image-1-2.png
```

Collected: Markdown images and links (inline, reference style, `<…>`), Typora's unescaped spaces, Obsidian
`![[embeds]]`, and HTML `src`, `srcset`, `poster` and `href`. Absolute, relative, `~/`, `file://`, percent-encoded and
Windows paths work, as does `typora-root-url`. Code and formulas are never touched; byte order mark, line endings
and everything else in the document stay as they are.

* Files used several times, or present several times with the same content, are packed once.
* Different files with the same name are numbered. Names are valid and distinct on Windows, macOS and Linux.
* Embeds without a path are also looked up in the surrounding Obsidian vault.
* Whatever cannot be packed (missing files, folders) is left unchanged and reported with its line number.
* The archive is written under a temporary name and renamed when complete.

| Option | |
|---|---|
| `-o, --output FILE` | archive to write, default `<stem>.zip` next to the document |
| `-f, --force` | overwrite it |
| `-d, --delete` | delete the document and its images afterwards |
| `-n, --dry-run` | list what would happen |
| `--images-only` | do not pack files that are only linked |
| `--strict` | treat warnings as errors |
| `-v`, `-q` | list every file / say nothing |

`--delete` first compares the archive with the originals byte for byte. It deletes the document and its images, never
linked files, and nothing at all while a reference is unresolved (exit status 3). An image that another Markdown file
**in the same folder** mentions is kept; other folders are not searched.

`mdpack note.md` without a subcommand still works and means `pack`.

## mdpack docx

Everything becomes a native Word structure: heading styles with outline levels, multi-level lists, real tables,
footnotes, fields for captions, page numbers and the table of contents, clickable check boxes, and equations that Word's
equation editor can edit.

| Markdown | In Word |
|---|---|
| CommonMark, GFM tables, task lists, strikethrough, autolinks, alerts | styles, lists, three-line tables, content controls |
| `$…$`, `$$…$$`, `` ```math `` | OMML; `\tag{1}` sets the number at the right margin |
| `[^1]`, `^[inline note]` | footnotes; repeated references point to the same note |
| `==marked==`, `x^2^`, `H~2~O`, `:smile:`, `$ x $` | configurable highlighting, scripts, emoji, loose math |
| `![caption](x.png)` alone in a paragraph | centred figure with a numbered caption |
| a paragraph `表 1 …` before a table | table caption |
| `[TOC]` | table of contents |
| `<img width height style="zoom:50%">`, `![alt\|300](x.png)` | image size |
| HTML `<table>` with `rowspan`/`colspan`, `<div align>`, `<details>`, `<sub>`, `<u>` … | the matching structure |
| `<div style="page-break-after: always">`, `\newpage` | page break |
| YAML front matter: title, subtitle, author, date, abstract, keywords | title block and document properties |

PNG, JPEG, GIF, BMP and TIFF are embedded as they are, WebP and SVG are converted, `data:` images are decoded.

### Typography

A4; body text in 12 pt Songti with two characters indent and 1.5 line spacing, 38 characters per line; six heading levels in
Heiti; Times New Roman for Latin. **Bold** Chinese is set in Heiti and *emphasised* Chinese in Kaiti, because Songti has no bold or
italic cut and Word would fake one. Quotation marks, dashes and ellipses take their Chinese form in Chinese paragraphs
and their Latin form in English ones. Line breaks in the source do not leave gaps between Chinese characters.
Headings stay with their text and captions with their figure or table; long tables, listings and paragraphs flow across
pages, with repeated table heads.

For theses, `heading.numbering = "chapter"` numbers headings `第1章`, `1.1`, `1.1.1` (headings already numbered by
hand keep their numbers), `page.roman_front_matter = true` counts the abstract and contents i, ii, iii and restarts the
body at 1, `toc.new_page = true` gives the contents pages of their own, and `paragraph.line_height = 20` sets a 20 pt
line instead of a multiple: at least 20 pt by default, so taller content can grow the line, or exactly 20 pt (Word's
fixed line spacing) with `paragraph.line_rule = "exact"`. `examples/styles/thesis.toml` uses all of these.

A single `# Title` at the top becomes the document title and the remaining headings move up one level
(`title_from_h1 = false` turns this off).

### Configuration

```
mdpack docx --print-config > mdpack.toml
```

prints every setting with its default. Keep the lines you want to change. The file is looked up next to the document as
`mdpack.toml`, then as `~/.config/mdpack/config.toml` (`%APPDATA%\mdpack\config.toml`), or given with `-c`.
`examples/styles/` has a thesis layout, a compact one, and a warm Typora-inspired style.

### Fonts

By default DOCX names the fonts. To embed the six configured families in the Word file,
use `mdpack docx report.md --embed-fonts`. Use `--portable` as well only when the recipient
should receive the source project. See [local fonts and ZIP setup](docs/fonts.md).
The public executable does not include Windows fonts. Word and WPS pagination still needs review.

## Limits

Reported as a warning unless noted otherwise:

**Both commands**
* Input must be UTF-8 (error otherwise). One input file per call.
* `<file:///…>` autolinks, CSS `url(…)` and images referenced from inside an SVG are not collected (no warning).
* Linked Markdown files are packed as they are; their own images are not followed.

**docx**
* Images from the internet are not downloaded: the document shows a link instead. AVIF and HEIC cannot be decoded.
* `mermaid`, `flow` and `sequence` blocks are drawn. ZenUML and Sankey diagrams with Chinese labels are not supported by the
  layout library and stay source code, like PlantUML and Graphviz.
* Audio, video and iframes become links. Inline SVG is converted to an image when the SVG feature is enabled; scripts and style sheets are dropped.
* Definition lists, unsupported custom HTML, and ambiguous or unpaired extension delimiters may remain plain text.
* Equation numbering supports one visible number per display block, with forward references to labels. Multi-line per-row numbers, full physics and mhchem coverage, and user macros outside the implemented set are not guaranteed.
* `math.physics = true` enables common derivative, delimiter, bra/ket and related macros.
* Native Word and WPS pagination can differ from LibreOffice. Exact layout parity is not guaranteed; results need checking with the target fonts and editor.
* Unknown LaTeX commands stay visible as text. TikZ, rules inside `array` and full `mhchem` syntax are not supported;
  `\big` and similar sizes are left to Word, which scales brackets itself. Colours in formulas are ignored.
* The page numbers in the table of contents are filled in by Word, which asks to update fields when the document is
  opened. LibreOffice needs *Tools > Update > Indexes and Tables*; until then they are blank.
* Tables are limited to 63 columns by Word. Nesting deeper than 64 levels is flattened.
* LibreOffice centres matrix columns, so aligned equations line up less precisely there, and it does not draw the
  frame of `\boxed`. Aligned equations and labelled arrows are stored twice, natively for Word and simplified for
  LibreOffice.

## Performance

Historical baseline from 1.0.0, not a measured result for 1.1.0, with `cargo bench` and a 50 MB file on two shared x86-64 cores:

| | Throughput | 50 MB document | Peak memory |
|---|--:|--:|--:|
| `docx`, mixed content | 10 MB/s | 9.8 s | 360 MB |
| `pack`, scanning | 66 to 560 MB/s | 0.5 s | 340 MB |

A normal document takes well under a tenth of a second. The source and its token tree are held in memory; the document
tree exists one top-level block at a time, the output is compressed while it is produced, and embedded files are streamed.

## Code

```
src/markdown/   parser setup, HTML tokenizer, document tree, reference scanner, Typora normalisation
src/assets.rs   destinations to files, portable names, deduplication
src/picture.rs  image headers and conversion
src/pack.rs     mdpack pack
src/math/       LaTeX parser and OMML writer
src/docx/       styles, runs, lists, tables, code, equations, body, package
src/config.rs   style configuration, defaults in default-config.toml
src/ooxml.rs    bounded reading of DOCX packages and nested archives
src/portable/   embedded source, inspect, block fingerprints and source-aware reconciliation
src/wordread/   general DOCX to Typora Markdown reader
```

```
cargo test            # unit tests, both commands end to end, the documents in examples/
cargo clippy --all-targets
cargo bench           # `cargo bench -- 50` for 50 MB inputs
```

`examples/` holds the test documents, `samples/` what mdpack makes of them. All figures in the example paper are invented.

## Projects and agents

`mdpack capabilities --json` and `mdpack <command> --help` describe everything below; the guides are
[docs/agent-quickstart.md](docs/agent-quickstart.md), [docs/templates.md](docs/templates.md),
[docs/migration.md](docs/migration.md) and [docs/compatibility.md](docs/compatibility.md).

* **Projects:** `mdpack.toml` names a template, the Markdown files in order, a BibTeX file and the template's fields.
  `check` diagnoses without writing; `build` writes the DOCX and the PDF atomically, reproducibly (same bytes wherever
  the project lives) and offline; `--final` turns `[[TODO: ...]]` placeholders into errors and publishes nothing
  while any remain. `preview` renders PDF pages to PNG. `explain --id` shows which field, style and override produce
  an element.
* **Cross-references:** `@fig:x`, `@tbl:x`, `@eq:x`, `@sec:x` and `[@key]` get one number each, used in captions,
  references, Word bookmarks and fields, the PDF and `out/.mdpack/build.json`. A mistyped label names the nearest
  defined one.
* **Templates:** `report` (any technical or design report), `xidian-cyber-survey` (the individual cybersecurity survey,
  one-page cover, recording plan, counts) and `xidian-graduate` (thesis structure, marked unverified). Templates are
  declarative TOML; they run no code.
* **PDF:** typeset in-process with Typst. Fonts come from the system, per-user font directory, and project directories or ZIPs
  (`project.fonts`); `project.font_profile = "portable"` uses only bundled and declared fonts and `"strict"` fails on any
  substitution, which is otherwise reported.
  `out/.mdpack/<name>.placement.json` gives the page and box of every labelled element.
* **DOCX editing:** `query` with semantic selectors (`role=cover.*`, `label=fig:x`, `heading=...`), `patch` with typed
  properties or raw XML, `--dry-run`, a base hash and pre- and post-conditions; `diff` proves what changed and
  `validate` checks the package. A rejected plan writes nothing (exit code 4).
* **Diagrams:** `mdpack diagram` draws one Mermaid, flow or sequence diagram and reports every node, edge and label
  box, failing on clipped text.
* **Course checks:** `mdpack course check` reports sections, counts by scope, evidence as recorded and the recording
  plan; it never certifies, submits or uploads anything.

Every `--json` command prints one `mdpack.result/1` object: `ok`, `exit_code`, `data`, and `diagnostics` with a code,
severity, the rule behind it, expected and observed values, the source file and line, the page and box where
measured, and a repair hint. Exit codes: 0 ok, 1 failed, 2 usage, 4 rejected plan.

To replay the whole workflow on the release binary, offline, with an empty `PATH`:

```sh
cargo test --release --locked --test acceptance
```

`examples/agent/` holds a project with two defects and the steps an agent takes to fix it.

## Portable DOCX and round trips (development branch)

One standard `.docx` file can carry a whole Markdown project: you edit it in Word, WPS or LibreOffice, recover the
latest Markdown and assets, keep writing in Typora, and repeat.

```sh
mdpack docx thesis.md --portable -c thesis.toml   # thesis.docx with the project embedded
mdpack inspect thesis.docx                        # what it holds and how it would come back
mdpack unpack thesis.docx                         # thesis-markdown/: thesis.md, assets/, mdpack.toml
mdpack unpack thesis.docx --best-effort           # recover what can be carried, list the rest
mdpack unpack thesis.docx --original              # the project exactly as it was packed
mdpack strip thesis.docx                          # thesis.clean.docx, without the embedded source
mdpack unpack report.docx                         # any ordinary Word, WPS or LibreOffice file: best effort
```

`--portable` stores the collected project (Markdown with rewritten local paths, assets, the applied style
configuration) and a source map in a custom XML part. The document body stays ordinary editable WordprocessingML;
no macros or add-ins are involved.

### How edits come back

`unpack` reports one of four results, and says which:

* **exact**: the document was not edited, so the packed project is restored byte for byte.
* **reconciled**: the document was edited. mdpack typesets the embedded snapshot again, lines its blocks up with the
  edited document by content (bookmarks are only a hint, so renumbered or lost bookmarks and changed relationship ids
  do not matter), and turns each difference into an edit of the original Markdown. Untouched blocks keep their source
  byte for byte, including reference definitions, comments, HTML, whitespace, formulas, diagram code and image paths.
  Text edits inside a paragraph are patched into the source and keep its inline syntax (`**`, links, inline math);
  inserted, deleted, copied, moved, split and merged blocks, list items, ticked task boxes, footnote text and front
  matter are handled. The result is typeset once more and compared with the edited document, so a block that would
  not come back the same is reported instead of passing silently. Repeated cycles do not accumulate changes.
* **reconstructed**: the file has no mdpack source (an ordinary DOCX, or one passed through `strip`). The general
  reader rebuilds a Typora project from the Word content: headings, nested and numbered lists, task lists, tables
  with merged cells (as HTML where Markdown cannot hold them), footnotes and endnotes, native equations as LaTeX,
  hyperlinks, code, captions and pictures, which are written to `assets/` once per distinct image.
* **original** (`--original`): the snapshot as packed, ignoring all edits.

Strict mode is the default: if any edit cannot be carried back faithfully (a rendered diagram that was changed, a
numbered equation edited in Word, tracked changes, edited headers or footers), `unpack` writes nothing and exits
with status 1, naming the blocks. `--best-effort` then keeps the source for those blocks, carries everything else, and
writes `mdpack-recovery.txt` next to the Markdown with every block that was kept, approximated or rebuilt. Output is
always written to a new directory and published atomically; existing files are never overwritten.

`mdpack inspect FILE.docx` (or `--json`) shows the producer the file declares, the package size and worst compression
ratio, content counts (headings, tables, merged cells, pictures, equations, notes, comments, tracked changes, fields),
external links, macros, whether an mdpack source is embedded and intact, whether and where the document was edited,
and which recovery mode `unpack` would use, without writing anything.

`strip` removes the embedded project, its source map and its bookmarks, and keeps everything else; the stripped copy
contains none of the Markdown or attachments (`unpack --original` then reports that there is nothing to restore). It is
not a general redaction tool: comments, revisions and document properties need their own review.

### Compatibility actually tested

* **LibreOffice Writer 24.2** (headless, through `dev/office-roundtrip.py`): `examples/thesis-long-zh.md` with
  `examples/styles/thesis.toml` (74 headings, 30 tables, 111 equations, 8 pictures, footnotes, merged cells) survives an
  unedited save, three cycles of text edits, inserted and deleted paragraphs and bold formatting, and a final unedited
  save, each recovered as exactly the expected Markdown. Unedited saves of `examples/academic-zh.md` and
  `examples/typora-syntax.md` also come back identical. mdpack absorbs what LibreOffice rewrites on save: split runs,
  respaced field codes, restructured equations, regenerated SVG previews, spelled-out defaults and normalised links.
* **Microsoft Word and WPS Office have not been tested** on this branch. Their files go through the same reader, and
  the import tests use hand-written WordprocessingML in the shapes they produce, but no file saved by Word or WPS was
  available, so neither reconstruction of their files nor an edit-and-save round trip in them is verified.

To repeat the LibreOffice check (needs `soffice` and Python with UNO):

```sh
python3 dev/office-roundtrip.py target/release/mdpack examples/thesis-long-zh.md /tmp/rt \
    --cycles 3 --config examples/styles/thesis.toml
```

### Safety

DOCX and embedded archives are read defensively: every entry is size-bounded while it is decompressed (not only by
the sizes it declares), the total and the number of entries are limited, part names and archive paths are checked
for traversal, absolute paths and duplicates, relationship targets are resolved inside the package, external targets
are reported and never fetched, and XML with a document type declaration is refused. The source archive is checked
against its recorded digest before anything is extracted.

### Known limits
* PDF: when the Chinese family has no bold face (SimHei and WenQuanYi have none), bold Chinese text is drawn with a
  thicker outline, as Word does, and `font.synthetic_bold` says so. A display equation
  block takes one number; several `\label`s in it give one number and a `math.row_labels` warning. Class diagram
  member rows are not tied to their box, so one touching the box edge is not reported.
* Project builds do not embed the Markdown in the DOCX; `unpack` reconstructs a built DOCX best effort. Use
  `mdpack docx --portable` for an exact round trip.
* `out/.mdpack/` holds the layout source and sidecars, which can include cover details; it is never part of the
  submission set and should not be shared.
* The `xidian-graduate` template follows a generic thesis structure and is not verified against the school's rules.
* DOCX page placement is `unverified`: Word lays the document out itself. The PDF placement is measured.

* LibreOffice 24.2 loses formulas containing an unmatched bracket such as `[a,b)` when they are written as plain
  characters. mdpack writes such brackets as a delimiter pair in the copy LibreOffice reads, which it keeps; if a file
  from elsewhere still comes back with a formula emptied, the source formula is kept and reported.
* Edits inside numbered display equations and rendered diagrams are not translated back to LaTeX or Mermaid; strict
  mode refuses them and `--best-effort` keeps the source.
* Reconstruction of ordinary DOCX is best effort: floating layout, text boxes, charts, SmartArt and embedded objects
  are reported and kept as text or pictures where possible.
* mdpack's own `docProps/app.xml` declares "Microsoft Office Word" as the application, as before this branch.
