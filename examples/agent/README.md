# Agent repair example

`repair/` is a small final-mode design report (template `report`) with two defects put there on purpose. It is
synthetic: no real people, data or school material. An agent fixes it with nothing but the JSON that mdpack prints.
`tests/acceptance.rs` (`checked_in_repair_example_replays`) runs exactly these steps on a copy, so the walkthrough
cannot drift from what the binary does.

## 1. Check

```
$ cp -r examples/agent/repair /tmp/repair
$ mdpack check /tmp/repair --json --severity error
```

Exit code 1, and two errors:

```json
{"code": "xref.missing_label", "severity": "error",
 "message": "reference to undefined label eq:memroy",
 "expected": "eq:memory", "observed": "eq:memroy",
 "source": {"file": "content/03-evaluation.md", "line": 5},
 "repair": {"description": "Did you mean eq:memory? Change the reference to @eq:memory, or define eq:memroy.",
            "scope": "source"}}
{"code": "project.placeholder", "severity": "error",
 "message": "placeholder text is still in the source",
 "source": {"file": "content/03-evaluation.md", "line": 7},
 "repair": {"description": "Replace the [[TODO: ...]] marker with the final text.", "scope": "source"}}
```

`source.line` counts from 1 in the named file. `repair.scope = "source"` says the fix belongs in the Markdown, not
in the template or the output.

## 2. Repair

- Line 5: replace `@eq:memroy` with the `expected` label, `@eq:memory`.
- Line 7: replace the placeholder with real text. A placeholder is never filled in by mdpack.

## 3. Build and verify

```
$ mdpack check /tmp/repair --json            # exit 0, no errors
$ mdpack build /tmp/repair --emit docx,pdf --json
```

`data.outputs` lists `out/design.docx` and `out/design.pdf` with their sha256, and `data.submission_set` lists the
same two files and nothing from `out/.mdpack/`. `out/.mdpack/build.json` shows the repaired reference resolved:

```json
"eq:memory": {"number": "2-2", "text": "Eq. (2-2)", "bookmark": "_mdp_eq_memory"}
```

Then confirm the document itself:

```
$ mdpack query /tmp/repair/out/design.docx --selector "text~=bounded by" --json   # "... bounded by Eq. (2-2)."
$ mdpack validate /tmp/repair/out/design.docx --json                             # exit 0
$ mdpack preview /tmp/repair --pages 1-2 --out-dir /tmp/repair-proof --json      # PNG pages and a placement map
```

Building twice gives the same sha256. Nothing outside `/tmp/repair` is touched and nothing goes on the network.
