# Migrating to the agent-first commands

This branch adds commands; it removes none. Everything below keeps working as it did on 1.1 and on the
`dev` branch (1.2.0-dev):

| command | unchanged |
|---------|-----------|
| `mdpack FILE.md`, `mdpack pack` | archive layout, link rewriting, `--delete` safety, exit codes |
| `mdpack docx` | styles, configuration keys, `--portable`, `--config`, `--print-config` |
| `mdpack unpack` | strict and `--best-effort`, `--original`, `--reconstruct`, the recovery report |
| `mdpack inspect --json` | the same object and keys (`package`, `content`, `source`, `recovery`, `notes` ...), not wrapped in the agent envelope |
| `mdpack strip` | output has no embedded source or attachments |

Packages and portable DOCX written by 1.0, 1.1 and the dev branch are read as before. `tests/roundtrip.rs`,
`tests/portable.rs` and `tests/pack.rs` pin this; the acceptance suite also recovers a project from a built DOCX and
a portable DOCX.

## What is new

- `capabilities`, `schema`: what the build can do and the JSON contracts, versioned (`mdpack.result/1`,
  `mdpack.query/1`, `mdpack.patch/1`, `mdpack.properties/1`).
- `init`, `check`, `build`, `preview`, `explain`: multi-file projects with a template, cross-references, a
  bibliography, a PDF next to the DOCX, PNG previews and a placement map.
- `query`, `patch`, `diff`, `validate`: guarded edits of any DOCX, not only mdpack's own.
- `diagram`: one diagram, drawn and measured.
- `course check`: the course profile's submission checks.

Agent commands print one JSON object with `--json` and use exit code 4 for a rejected patch plan. Legacy commands keep
their own text output and exit codes (0, 1, 2 and 3 for a partial pack).

## From a single file to a project

A Markdown file that `mdpack docx` typesets becomes a project by adding `mdpack.toml` next to it:

```toml
[project]
template = "report"
files = ["note.md"]

[meta]
title = "..."

[config.paragraph]      # the keys of your old style file, unchanged
line_height = 20
line_rule = "exact"
```

`mdpack build . --emit docx,pdf` then writes both outputs to `out/`. The old style file's keys go under `[config]`;
`mdpack docx --print-config` lists them. Nothing has to change in the Markdown, but `@fig:x` style references and
`{#fig:x}` caption labels are now resolved (they were plain text before), and a `[[TODO: ...]]` marker is reported
as a placeholder.

## Behaviour that changed

- A Mermaid drawing whose labels the layout put past its edge (the top tick of a chart axis) now gets a slightly
  larger canvas instead of a cut label, in the DOCX as well.
- `paragraph.line_height` keeps its default rule, `at-least`; `line_rule = "exact"` gives Word's fixed spacing. The
  README used to call the default "fixed"; the behaviour itself did not change.

## Building

`cargo build --release --locked` builds everything (features `diagrams` and `pdf`, both default). A lean build
without the PDF engine is `--no-default-features --features diagrams`; `--no-default-features` builds pack, docx,
unpack and the DOCX agent commands alone. Commands whose feature is missing say so in a diagnostic.
