# Overview {#sec:overview}

The pipeline reads Markdown and writes two formats [@lee2024]. @fig:pipeline
shows the stages, and @sec:design explains each one.

```mermaid
flowchart LR
  A[Read] --> B[Parse] --> C[Lay out] --> D[Write]
```

Figure: Processing pipeline {#fig:pipeline}
