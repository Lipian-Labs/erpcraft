---
id: workflows
name: GitHub workflows
paths:
  - ".github/workflows/**"
---

Workflows run with least privilege (`permissions: contents: read` unless a job needs more, and then only for that job), set a `timeout-minutes`, and never print secrets. CI must keep building and testing on both Linux and Windows. A pinned tool version (Rust toolchain, Lean, Verus) changes only on purpose, together with the file that pins it.
