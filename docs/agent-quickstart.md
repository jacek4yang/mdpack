# Agent quickstart

mdpack is one offline Rust executable. An agent can learn everything it needs from the CLI itself:

```
mdpack capabilities --json        # formats, templates, edit ops, limits, what is never done
mdpack schema --list --json       # result, query, patch and properties schemas
mdpack <command> --help           # the options of one command
```

Every agent command takes `--json` and then prints exactly one JSON object on stdout (schema `mdpack.result/1`), also
when it fails. Nothing prompts. Exit codes:

| code | meaning |
|------|---------|
| 0 | ok (warnings, unverified items and review items may still be listed) |
| 1 | failed, or errors were found |
| 2 | wrong usage |
| 3 | partial (legacy `pack`) |
| 4 | patch plan rejected; nothing was written |

## The envelope

```json
{
  "schema": "mdpack.result/1",
  "command": "build",
  "ok": true,
  "exit_code": 0,
  "data": { "...": "command specific" },
  "diagnostics": [ ... ],
  "tally": {"errors": 0, "warnings": 2, "unverified": 1, "review": 3, "info": 4}
}
```

Each diagnostic has `code`, `severity` and `message`, and where they are known: `rule` (the template or config key
behind it), `expected` and `observed`, `source` (`file` and `line` in the project), `id` (a semantic id such as
`cover.core_paper.title`), `part` and `node` (for DOCX), `page` and `bbox` (PDF points, origin top-left, only when
measured), `repair` (`description` and `scope`: `source`, `project`, `template`, `docx` or `none`) and `provenance`.

Severities are kept apart on purpose:

- `error`: the output is wrong or was not written.
- `warning`: likely wrong; the output was written.
- `unverified`: mdpack could not measure it (for example, the DOCX has no page geometry until Word lays it out).
- `review`: only a person can decide (originality, evidence, what a video shows).
- `info`: context.

Filter with `--severity warning`, `--code course.,layout.` and page with `--limit 20 --offset 0`.

## Project to PDF and DOCX

```
mdpack init --template xidian-cyber-survey "my survey" --json
mdpack check "my survey" --json                 # no outputs written
mdpack build "my survey" --emit docx,pdf --json # out/survey.docx, out/survey.pdf
mdpack preview "my survey" --pages 1-2 --out-dir proof --json
mdpack build "my survey" --final --json         # placeholders become errors; nothing published if any
```

A project is a directory with `mdpack.toml` (template, files in order, bibliography, values for the template's
fields) and Markdown files. Cross-references are `@fig:x`, `@tbl:x`, `@eq:x`, `@sec:x`; citations are `[@key]`.
Captions are `Figure: text {#fig:x}` after a figure and `Table: text {#tbl:x}` before a table; a display equation
takes `\label{eq:x}`. Placeholders are written `[[TODO: ...]]`.

`build` writes the outputs atomically. Next to them, in `out/.mdpack/` (never part of the submission set):

- `build.json`: every target with its number and rendered text, citations in order, component ids, a source map;
- `<name>.placement.json`: where each labelled element landed in the PDF (page, bbox in pt);
- `<name>.typ`: the generated layout source, for diagnosis.

Builds are reproducible: the same project gives the same bytes, wherever it lives.

## Fix a defect

1. Read the diagnostic: `source.file` and `source.line` for Markdown, `rule` for a template value, `id` for a cover
   field, `page` and `bbox` for layout.
2. Change what `repair.scope` names: the Markdown (`source`), `mdpack.toml` (`project`) or the template.
3. Run `check` or `build` again and compare the diagnostic codes.

`mdpack explain DIR --id cover.core_paper.title --json` shows which field, style and inherited values produce an
element.

## Edit an existing DOCX

```
mdpack query in.docx --selector "role=cover.core_paper.title" --explain --json
mdpack patch in.docx --plan plan.json --dry-run --json     # shows the diff, writes nothing
mdpack patch in.docx --plan plan.json -o out.docx --json   # atomic; never in place
mdpack diff in.docx out.docx --json                        # proves what changed
mdpack validate out.docx --json
```

Selectors are `key=value` pairs joined by `;`, a JSON object, or an XPath that starts with `/`. Keys: `part`,
`xpath`, `role` (`cover.*` includes everything under the cover), `id`, `label`, `bookmark`, `style`, `text`,
`text~` (contains), `text^` (starts), `text$` (ends), `heading`, `under`, `table`, `cell`, `section`. Paths match by
namespace URI, so they work whatever prefixes a file uses.

A plan (`mdpack schema patch --json`) names `base_sha256` (the file it was written for), `allowed_parts`, and edits
in order. Each edit has a selector, `expect_count`, optional `expect` preconditions, an `op` and `verify` checks.
Typed properties (`paragraph.space_after_pt` and the rest: `mdpack schema properties --json`) are converted to
Word units; low-level ops (`set_attr`, `insert`, `replace`, `remove`, `add_part` ...) edit XML directly.

If anything fails (stale base, wrong count, a precondition, a verify, a part outside `allowed_parts`, invalid XML),
nothing is written and the exit code is 4. A plan whose edits are already present is reported as
`plan.already_applied` with exit 0. Untouched parts are copied byte for byte. A header shared by several sections is
copied before it is changed (copy-on-write), so the other sections keep theirs.

Tested examples: `examples/plans/tighten-cover-title.json` (the cover title's space after, 12 pt to 6 pt, verified as
`w:spacing/@w:after = 120` with no `afterLines` or autospacing) and `examples/plans/raw-xml.json`.

## Diagrams

```
printf 'flowchart LR\n  A[Read] --> B[Write]\n' | mdpack diagram - -o d.svg --expect-edge "Read->Write" --json
```

The report gives the canvas, every node, edge and label with its bounding box, and fails on clipped or outside text,
a missing label or a missing edge.

## Course checks

`mdpack course check DIR --json` reports section roles, counts by scope (no text is counted twice and none is ever
trimmed), core paper evidence as recorded (never inferred), the recording plan's cue times against 180 s, and, with
`--video FILE.mp4`, the MP4's exact duration, size and tracks. It never certifies authorship, never decides acceptance
or CCF rank, never makes or uploads a video and never submits anything.

## Replay

`cargo test --release --locked --test acceptance` runs the whole workflow above on the release executable, with an
empty PATH and a fresh HOME, in directories whose names have spaces and non-ASCII letters. `examples/agent/README.md`
walks through the same loop by hand.
