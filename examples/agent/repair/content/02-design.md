# Design {#sec:design}

Each stage keeps its own state [@kim2023]. @tbl:stages lists the stages and
@tbl:formats the formats. The cost model is @eq:cost.

Table: Stages {#tbl:stages}

| Stage | Input | Output |
|-------|-------|--------|
| Parse | text | tree |
| Lay out | tree | pages |

Table: Formats {#tbl:formats}

| Format | Editable |
|--------|----------|
| DOCX | yes |
| PDF | no |

$$
C = \sum_{i=1}^{n} c_i \label{eq:cost}
$$

The memory bound is @eq:memory.

$$
M \le 2n \label{eq:memory}
$$

```mermaid
sequenceDiagram
  Reader->>Parser: text
  Parser->>Writer: tree
```

Figure: Message flow {#fig:flow}
