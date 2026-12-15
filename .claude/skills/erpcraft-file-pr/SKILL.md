---
name: erpcraft-file-pr
description: "Use when opening or updating an ERPCraft pull request: the branch, the title, the body and the template checklist."
---

# Filing a pull request

Adapted from tstack's file-pr (https://github.com/t3dotgg/tstack, MIT; see `.claude/skills/LICENSE-tstack`).

## Before you open it
- One issue per pull request. Branch off `develop` as `feature/`, `fix/`, `chore/`, `refactor/` or `docs/` plus a short topic. If it needs another open pull request, branch off that one and say so in the body ("Stacked on #N"). Pull requests target `develop`; only a release targets `main`.
- Read your diff against `origin/develop`: one topic, no build output, no generated files, no secrets, no rendered reports.
- Run the local checks in `CONTRIBUTING.md`; they must pass.

## The title
It becomes the commit on `develop`: a conventional commit, `type(scope): subject`, lower case, imperative, no period, under 72 characters. Types: feat, fix, refactor, docs, test, chore, perf, ci. The subject says what the user or caller now gets, not which function changed.
- Good: `feat(kernel): refuse a journal whose currencies do not balance`
- Bad: `update post fn`

## The body
Fill in `.github/pull_request_template.md`:
- **Why:** the problem, then the result, in your own words. `Closes #N` and the plan section.
- **Test plan:** what you ran and what came out; for the books, expected and measured values.
- **Checklist:** every line ticked or explained. Ported files list their ERPNext sources.
- `Test change: <reason>` when an existing test line changed (`.claude/skills/erpcraft-ledger-rules/SKILL.md`).
- No chat transcripts or links to chats.
- One line per paragraph and per list item; never wrap prose by hand (CONTRIBUTING.md, "Writing Markdown"). The same goes for review replies and issue bodies.

## Diagrams and screenshots
A picture beats a paragraph when the change has a flow, a state machine, a data shape or a look.
- **Flows, states and structure: Mermaid.** GitHub renders a ```` ```mermaid ```` block in pull request bodies, issues, comments and Markdown files, so use it for a control flow (`flowchart`), a sequence between parts (`sequenceDiagram`), states (`stateDiagram-v2`) or tables and keys (`erDiagram`). Keep it to what the change touches, about 12 nodes at most. Quote every label (`a["Post a journal"]`) so brackets, colons and commas don't break the parse. Open the pull request page afterwards: a block that fails to parse shows an error box instead of a diagram; fix it before asking for review.
- **Look and layout: screenshots.** For a change to the docs site or any UI, show before and after at a desktop and a phone width. `gh` cannot upload images, so an agent can't attach them: build the pages, say which pages and widths to look at, and the owner drags screenshots into the pull request. A change to `crates/erpcraft-ui` gets its pictures from CI: once the `Pictures of the screens` job is green, point to the `screen-pictures` artifact on the pull request's run (a failed job may leave only some of the pictures), with the same artifact from the `develop` run of the commit the branch starts from as the "before", or from the nearest `develop` run if that commit has none. It shows the sign-in, home, list and form screens on fixed data at 1024 by 768 only: a state it leaves out (an empty list, a notice) and a phone width still need their own before and after. Don't commit screenshots to the repository.
- **Numbers: tables.** Before and after measurements (timings, verified counts, sizes) go in a Markdown table, not prose.
- A diagram doesn't replace the Why: one sentence of what it shows goes above it.

## Opening
Set the phase milestone and the labels (`proof`, `port`, `licence`, `module:*`). Open it ready for review when the change is done; a draft only while it is not. Then follow `.claude/skills/erpcraft-babysit-pr/SKILL.md`.
