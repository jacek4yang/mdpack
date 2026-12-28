# Template language 1

A template is a declarative TOML file (`template.toml`) plus a scaffold that `mdpack init` copies. Templates hold no
code: there are no scripts, no includes from the network and no executable hooks. The built-in templates are compiled
into the binary; `mdpack capabilities --json` lists them with their provenance and what is unverified.

| id | kind | for |
|----|------|-----|
| `report` | report | any technical or design report; base of the others |
| `xidian-cyber-survey` | course | the individual cybersecurity survey with a one-page cover and a recording plan |
| `xidian-graduate` | thesis | a graduate thesis structure; marked unverified against the school's rules |

A project picks one in `mdpack.toml`:

```toml
[project]
template = "report"
files = ["content/01-intro.md", "content/02-design.md"]
bibliography = "refs.bib"
mode = "draft"          # or "final": placeholders become errors
output = "report"       # out/report.docx, out/report.pdf

[meta]
title = "..."
```

A project may also override a style for itself alone with `[template.styles.<name>]`; `explain` reports such
overrides with scope `project`.

## Top level

```toml
front = ["cover", "toc", "body"]   # components, "toc" and "body", in document order

[template]
id = "..."
version = "1.0.0"
language = 1
extends = "report"                 # inherit everything not set here
kind = "report"
title = "..."
description = "..."
provenance = ["where each rule came from"]
unverified = ["what was not checked against an official source"]
```

The contents may also stand inside the body: a Markdown file whose only line is `[TOC]`. With
`config.page.roman_front_matter = true`, pages up to and including the contents are numbered i, ii, iii in both
outputs and the body restarts at 1.

## Fields

```toml
[fields."meta.student.name"]
type = "text"        # text, integer, list, records, path, date
required = true
label = "Author"
personal = true      # never written to logs or diagnostics' observed values
min = 1
max = 6
example = "..."
help = "..."
```

`check` reports a missing required field, a list outside `min`..`max` and a placeholder left in a value.

## Styles

```toml
[styles.cover_title]
name = "MdpCoverTitle"     # the Word style name
based_on = "cover_field"
font = "heading"           # role: body, heading, latin, emphasis, mono
latin_font = "latin"
size = "14pt"              # points, or a Chinese size name (xiao-er and the rest, written in Chinese)
bold = true
italic = false
align = "center"           # left, center, right, justify
before = "12pt"
after = "6pt"
line = "exact 20pt"        # "exact Npt", "at-least Npt" or a multiple such as "1.5"
first_indent = "2em"
left_indent = "0pt"
keep_with_next = true
keep_lines = true
page_break_before = false
```

Spacing is written to Word as `w:before`/`w:after` in twentieths of a point, never as `beforeLines`/`afterLines`
or autospacing, so that a value set here is the value Word shows. `exact` leading is Word's fixed line spacing;
`at-least` lets taller content grow the line.

## Components

```toml
[components.cover]
own_page = true            # a section of its own in Word, a page of its own in the PDF
max_pages = 1              # layout.component_overflow when the PDF needs more
vertical = "center"        # "top" (default) or "center" on its page
fit = [ { style = "paper_title", size = "14pt" } ]   # tried in order before reporting overflow
when = "papers"            # include only when the condition holds
items = [
  { kind = "para", role = "title", style = "cover_title", text = "{meta.title}" },
  { kind = "fields", role = "student", style = "cover_field", rows = [["Name: ", "{meta.student.name}"]] },
  { kind = "spacer", height = "24pt" },
  { kind = "each", over = "papers", var = "paper", max = 3, items = [ ... ] },
]
```

Each paragraph gets a semantic id, `<component>.<role>` (`cover.core_paper.title`), which appears as a private
bookmark in the DOCX, as a label in the PDF placement map and in `query` results.

Text uses `{path}` variables with filters: `default:"text"`, `upper`, `join:", "`, `prefix:"pp. "`,
`suffix:"."`, `authors` (names with superscript affiliation numbers), `affiliations` (numbered list) and `gbt`
(a GB/T 7714-2015 record). Inline markup is limited to `**bold**`, `*italic*`, `^{sup}` and `_{sub}`. Conditions are
`path`, `!path`, `path.len OP N` and `path == "text"`. An `each` loop past its `max` is an error naming the template
line; nothing is cut silently.

## Numbering and sections

```toml
[numbering]
headings = "chapter"   # none, decimal, chapter ("Chapter 1" in the document language, then 1.1)
figures = "chapter"    # global or chapter
tables = "chapter"
equations = "chapter"
separator = "-"        # Figure 2-1
all_equations = false  # number display equations without a label too

[[sections]]
role = "abstract"
label = "Abstract"
required = true
headings = ["Abstract"]      # matched without numbers and spaces
combinable = false           # a combined heading may fill several roles
excluded_from_count = false
review = "a question for a person"
```

Figures, tables and equations are numbered once and that number is used everywhere: captions, references, Word
bookmarks and `REF` fields, the PDF and `build.json`. A display equation has one number position; a block with
several `\label`s gets one number and a `math.row_labels` warning.

## Bibliography and checks

```toml
[bibliography]
style = "gbt7714-2015-numeric"
heading = ""             # empty: the document language decides
policy_version = "1"

[checks]
min_references = 1
brief = ["requirement text copied word for word"]
review = ["questions only a person can answer"]
budget = { limit = 3000, scope = "prose", metric = "han", mode = "guidance" }
recording = { max_seconds = 180, container = "mp4", heights = [720, 1080] }
evidence = { required = true, year = 2026, ccf = "A", paper_types = ["full", "regular"] }
```

Budgets with mode `guidance` warn; `limit` fails. Scopes are `prose`, `abstract_and_prose`, `captions`,
`table_cells`, `headings` and `visible`.

## Config

`[config.*]` tables take the same keys as the 1.x style file (`mdpack docx --print-config`), for example:

```toml
[config.paragraph]
line_height = 20
line_rule = "exact"
first_line_indent = 2

[config.page]
roman_front_matter = true
footer = "{page}"
```
