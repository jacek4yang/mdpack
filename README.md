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

## Build

Rust 1.95 or later.

```
cargo build --release          # target/release/mdpack
cargo install --path .         # or install it
```

The default features `diagrams` and `svg` account for most of the compile time. `--no-default-features` leaves both out:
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

The document names fonts, it does not embed them. 宋体, 黑体, 楷体, Times New Roman, Consolas and Cambria Math come
with Windows; Microsoft Office for Mac brings its own copies. LibreOffice and WPS on Linux substitute what
is missing, so line breaks may differ there.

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
```

```
cargo test            # unit tests, both commands end to end, the documents in examples/
cargo clippy --all-targets
cargo bench           # `cargo bench -- 50` for 50 MB inputs
```

`examples/` holds the test documents, `samples/` what mdpack makes of them. All figures in the example paper are invented.

## Portable DOCX (development preview)

The optional portable mode combines the two existing workflows in one standard Word document:

```sh
mdpack docx note.md --portable
mdpack unpack note.docx                 # note-markdown/note.md, assets/, mdpack.toml
mdpack unpack note.docx --original      # explicitly restore the pre-edit snapshot
mdpack strip note.docx                  # note.clean.docx, without the embedded source
```

`--portable` uses the normal Markdown asset collector, requires every local reference to resolve, and stores the
resulting Markdown project (with rewritten local paths), applied style configuration and source map in a related
Office Open XML custom XML part. No macros or Office add-in are required. The ordinary document content remains
native editable WordprocessingML. Unchanged sources are restored byte-for-byte **relative to the packed
Markdown**, with original binary assets intact. The original Markdown and all collected local attachments remain
present even if edited or deleted in Word; use `strip` before sending a copy that must not expose its source.
This is not a general document-redaction tool; ordinary Word revisions, comments and other hidden metadata require
their own review.

Native edits: invisible, unique block bookmarks track Markdown source byte ranges. The reader computes semantic
fingerprints and reuses the original source for unchanged groups, including literal math and diagram code.
Supported changed content is translated from Word XML (paragraphs, headings, ordinary inline formatting and links,
simple lists, regular tables, embedded pictures, common native math, and source-code paragraphs). Supported
insertions, deletions and reordering are applied in the Word order. New images are written into `assets/` by hash.
If the mapping or an edited construct cannot be represented safely, unpack fails without publishing a partial
project. `--original` remains an explicit recovery path. In particular, edits to footnotes, generated front-matter
or contents, merged/nested tables, complex equations, and rendered diagram images may require manual reconciliation.
Structural tests simulate Word edits; a real LibreOffice Writer edit-and-save fixture also verifies a changed
paragraph and an unchanged formatted paragraph. Microsoft Word and WPS round trips, complex elements and
editor-version-specific behavior require separate compatibility checks.
An editor may remove custom XML or rewrite bookmarks; the original document is never overwritten automatically.

`unpack -o DIR` requires a new output directory; source archives are size-limited, checked for unsafe paths and
duplicate names, and hashed before extraction. `strip -o FILE.docx` preserves native Word content and unrelated
custom XML, deleting only mdpack source metadata and its mapping bookmarks.
