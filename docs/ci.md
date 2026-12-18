# How CI works

Four workflows in `.github/workflows/` check and merge changes. This page shows what runs when, on which runner, and who can start it. Read it before changing a workflow or moving jobs to another runner provider.

## A pull request, from opening to merge

```mermaid
flowchart TD
    open([Pull request opened or pushed]) --> who{Who opened it?}
    who -- a maintainer --> fast
    who -- an outside contributor --> wait[Nothing runs until a maintainer<br/>approves the workflow run]
    wait --> fast
    fast[Fast checks: format, clippy,<br/>licences and SPDX headers, names,<br/>pictures of the screens when they can change] --> pending[ci is pending:<br/>waiting for ci-approved]
    pending --> review[Review: CodeRabbit and a maintainer]
    review --> label1[A maintainer adds ci-approved]
    label1 --> heavy[Heavy checks: tests on Linux and Windows,<br/>Postgres, the client in a browser,<br/>Lean, Verus, Kani, blueprint]
    heavy --> green{Every job passed?}
    green -- no --> fix[Fix and push:<br/>fast and heavy checks run again]
    fix --> heavy
    green -- yes --> ok[ci is green]
    ok --> label2[A maintainer adds merge-approved]
    label2 --> merge([Auto-merge lands it on develop<br/>once ci is green and threads are resolved])
```

The two labels are the two decisions a maintainer makes: `ci-approved` spends runner time on a change, `merge-approved` lets it land. Only people with write access can add labels.

## The jobs of `ci.yml`

```mermaid
flowchart LR
    subgraph always [Every push to a pull request]
        start[Mark ci pending]
        checks[Format and clippy]
        licences[Licences and SPDX headers]
        areas[What changed]
        pictures[Pictures of the screens<br/>skipped when they cannot change]
        areas --> pictures
    end
    subgraph approved [Only with ci-approved, or on develop and main]
        rust[Rust tests<br/>Linux and Windows]
        postgres[Postgres<br/>ledger constraints]
        browser[Client in a browser<br/>Chrome and Firefox]
        lean[Lean model]
        verus[Verus<br/>ledger kernel]
        kani[Kani<br/>7 runners side by side]
        blueprint[Blueprint and<br/>proof report]
        verus --> blueprint
        kani --> blueprint
    end
    start --> gate
    checks --> gate
    licences --> gate
    pictures --> gate
    rust --> gate
    postgres --> gate
    browser --> gate
    lean --> gate
    blueprint --> gate
    gate[CI gate] --> status([Posts the commit status ci:<br/>the one required check])
    blueprint -. on develop, when<br/>the site changed .-> publish[Publish the docs site<br/>to GitHub Pages]
```

The `Client in a browser` job runs erpcraft-client's browser test (`crates/erpcraft-client/tests/browser/`, #48) in headless Chrome and then headless Firefox. It needs, all on the one runner: a Postgres service container (as the Postgres job has); the `wasm32-unknown-unknown` target; `wasm-bindgen-test-runner` of exactly the `wasm-bindgen` version `Cargo.lock` holds, downloaded from the wasm-bindgen project's GitHub release and checked against its SHA-256 (so GitHub must be reachable, as for the Verus job); `psql`, `python3` and `openssl`, and Chrome, Firefox, `chromedriver` and `geckodriver`, all of which the runner image carries (the drivers through its `CHROMEWEBDRIVER` and `GECKOWEBDRIVER` variables). The job builds `erpcraft-server` and `erpcraft-admin`, creates a database, migrates it and creates a tenant and a user with `erpcraft-admin` as the container's superuser, and the server's own login role (a member of `erpcraft_app`, as `docs/setup.md` says); the user's and the server role's passwords are made in the step with `openssl rand`, masked in the log and never committed. It starts the server on `127.0.0.1:8080` with `ERPCRAFT_CORS_ORIGINS=http://127.0.0.1:8000`, the origin `WASM_BINDGEN_TEST_ADDRESS` gives the test page, waits for `/readyz`, and starts `scripts/browser-test-fixture.py` on ports 8091 and 8092 (two more origins, for a `503` once, a body without its length and redirects to another origin). The tests read the addresses, tenant, email and password when they are built (`ERPCRAFT_BROWSER_*`). On failure the server's and the fixture's logs are kept as the `browser-test-logs` artifact for 7 days.

The blueprint job ends with `cargo xtask docs --assemble-only`, which builds the docs site's pages with Astro in the Lipian Labs website's shell (`docs/site/README.md`). It needs Node.js 22.23.4 or later (the locked Astro's `engines` field, which `docs/site/package.json` repeats) and uses the one the runner image carries; the job has no `actions/setup-node` step yet, so the version is the image's and npm's packages are not cached between runs. The website's shell comes from GitHub at the commit `docs/site/package.json` pins, so the job also needs GitHub reachable from the runner, which it always is.

A pull request that only changes files no heavy check reads skips the heavy checks: the `What changed` job reads the changed paths and `scripts/ci-areas.sh` decides. The list is short on purpose (Markdown outside the blueprint and the reports, licence files, `docs/brand/`, `.claude/`, the issue templates and review configuration); any other path, or a list that could not be read whole, runs everything. The rule is taken from the base branch, so a pull request cannot loosen the rule it is judged by. `ci` still needs `ci-approved` to turn green, and a push to `develop` or `main` always runs everything.

The `Pictures of the screens` job draws the desktop's sign-in, home, list and form screens, and signing in through a provider (the form, and the wait for the browser), in the light and the dark theme, on Linux without a display (Mesa's lavapipe stands in for a graphics card), and keeps the twelve PNG files as an artifact. To see them, open the run's page (the `Details` link of any of its checks, or the Actions tab), go to `Artifacts` at the bottom of the summary and download `screen-pictures`; it is kept for 30 days. The job runs with the fast checks, without waiting for `ci-approved`, because the pictures are there to help decide on that label. It fails, and `ci` with it, only when a screen cannot be drawn (or its code does not pass clippy or compile), never because pixels differ: nothing compares them, looking is up to the reviewer. `crates/erpcraft-ui/README.md`, section "Pictures of the screens", has the same command for a local run.

`scripts/ci-areas.sh` decides about the pictures too. They are drawn when a path changes in `crates/erpcraft-ui/`, `crates/erpcraft-ui-model/` or `crates/erpcraft-api/` (its field kinds pick each field's input), or in what the job is built from: `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `clippy.toml`, `.cargo/`, `ci.yml` and the script itself. Markdown in those folders does not count, the same as for the heavy checks: no code reads it. A list that could not be read whole draws them, and so does every push to `develop` or `main`, so the `develop` run of the commit a branch starts from has the "before" for its pull request's "after".

On `develop` (a push, or a run started by hand there), the `publish` job puts the site the blueprint job built (blueprint, proof run report, docs) on GitHub Pages at <https://lipian-labs.github.io/erpcraft/>. A merge through the `merge-approved` label is made by GitHub's bot, whose push starts no workflow, and neither does anything else the bot does. So `after-merge.yml` follows `ci.yml` and `merge-approved.yml` (a `workflow_run`, which is exempt from that rule) and, when the tip of `develop` has no CI run, starts one. It publishes only when the site would change: the `What changed` job compares `develop` with the commit the live site was published from, and `scripts/ci-areas.sh` looks for a change in the proofs (`erpcraft-spec/`, `crates/erpcraft-ledger-kernel/`, and the money and naming code the Kani harnesses check), the blueprint, the reports, or what builds the pages (`docs/site/`, `docs/style/`, `xtask/`). So the run report on the site is that of the last publish; every run still keeps its own in its `docs-site` artifact. To publish anyway, for a new Verus or Kani version or before showing the site to somebody, start `CI` by hand on `develop` with `publish` ticked. After a publish, the `tidy-deployments` job deletes GitHub's records of the earlier ones, so the repository's page lists only the live one.

The publish job never runs on a pull request, it is not part of `ci`, and it needs no stored secret: Pages accepts the deployment through the job's own short-lived token, and the `github-pages` environment takes deployments from `develop` only.

The `Postgres` job also tests the server's database connection over TLS (#47, `crates/erpcraft-server/tests/database_tls.rs`). After the other Postgres tests, which keep plain connections, a step makes a throwaway certificate authority, a second authority that signs nothing, and a certificate for `localhost` only (no IP address) with the runner's `openssl`, all valid for a day and never committed or kept; copies the certificate and its key into the service container (`docker cp`, owned by `postgres`, the key `0600`); turns `ssl` on with `ALTER SYSTEM` and `pg_reload_conf()`, with no restart; and waits until a new session inside the container is encrypted, failing the job if none is. It then sets `ERPCRAFT_TEST_TLS_CA` and `ERPCRAFT_TEST_TLS_UNTRUSTED_CA` (the two authorities' PEM files) and `ERPCRAFT_TEST_TLS_OTHER_HOST=127.0.0.1` (the same server under a name the certificate does not cover), and the next step runs that one test with `ERPCRAFT_TEST_TLS_REQUIRED=1`, so a missing variable fails it instead of skipping it. Without those variables, as in a local run against a plain Postgres or on Windows, the test says it was skipped and passes. To run it locally, give a Postgres the same kind of certificate for the host in `ERPCRAFT_TEST_DATABASE_URL` and set the three variables.

Every job here runs on GitHub's standard runner, which is free for a public repository and has 16 GB of memory. None of them needs more.

## The large proofs

Nine Kani proofs need more memory than that. They are compiled only with `--cfg erpcraft_kani_large`, so `ci.yml` never sees them. `large-proofs.yml` runs each on its own larger runner.

```mermaid
flowchart TD
    month([First day of the month]) --> plan
    hand([A maintainer starts it by hand,<br/>all proofs or one]) --> plan
    plan{Both runner variables set,<br/>and this is not a fork?}
    plan -- no --> skip([Nothing runs, nothing is billed])
    plan -- yes --> choose[Choose the proofs<br/>standard runner, free]
    choose --> r32[32 GB runner, one per proof:<br/>en_us, de_de, en_in, fr_ca text round trips,<br/>fr_fr and fr_ca reading, series name]
    choose --> r64[64 GB runner, one per proof:<br/>fr_fr and de_ch text round trips]
    r32 --> out[Result, time and peak memory<br/>in the run summary; log kept 30 days]
    r64 --> out
```

| Variable | Size | With Blacksmith |
|---|---|---|
| `LARGE_PROOFS_RUNNER_32GB` | 32 GB | `blacksmith-8vcpu-ubuntu-2404` |
| `LARGE_PROOFS_RUNNER_64GB` | 64 GB | `blacksmith-16vcpu-ubuntu-2404` |

Only a maintainer can start it by hand, and the run's summary names the branch and commit it checked, so a result from a feature branch is not mistaken for `develop`'s. The workflow does not gate merging. A broken large proof is found by the next monthly run, or at once when a maintainer runs it after changing that code; that holds only while both runner variables are set and the monthly run itself completes, so a skipped or failed run needs looking at, not ignoring. Its timeouts cap one full run at 14 runner-hours in the worst case; the measured proofs take 13 to 37 minutes each, and the three never-run ones are unknown.

## Who can start what

| Workflow | Starts on | Runs code from | Token is granted | What the workflow does with it | Paid runners |
|---|---|---|---|---|---|
| `ci.yml` | pull request, push to `develop` or `main`, by hand | the pull request's code on a pull request; the pushed commit on a push; the branch chosen when started by hand | `contents: read`; `statuses: write` in the two jobs that post `ci`; `pull-requests: read` and `deployments: read` in the job that works out what changed; `pages: write`, `id-token: write` and `actions: read` in the publish job and `deployments: write` in the one that tidies after it, both on `develop` only | posts the `ci` commit status; publishes the docs site from `develop` when it changed and deletes the records of earlier publishes | no |
| `merge-approved.yml` | a label on a pull request | nothing: it calls GitHub's API | `contents: write`, `pull-requests: write` | turns auto-merge on or off for that pull request | no |
| `triage.yml` | pull request from one of this repository's branches, issue | the default branch's `scripts/triage-labels.sh` for a pull request, never the pull request's own code; nothing for an issue | `contents: read`, `pull-requests: write`; `issues: write` for issues | adds and removes labels | no |
| `after-merge.yml` | `ci.yml` or `merge-approved.yml` finishing (`workflow_run`) | nothing: it runs from the default branch and checks out no code | `actions: write`, `contents: read` | starts `ci.yml` on `develop` when its tip has no CI run | no |
| `large-proofs.yml` | monthly, by hand | `develop` on the monthly run; the branch chosen when started by hand | `contents: read` | nothing beyond reading the code | yes |

What keeps an outside pull request from doing harm:

- **Approval before the pull request's code runs.** The repository requires a maintainer's approval for workflow runs from every outside contributor.
- **No secrets.** The repository has none. On the `pull_request` event a fork's pull request gets a read-only token whatever the workflow asks for. No workflow here uses `pull_request_target`.
- **No paid minutes.** The only workflow on paid runners cannot be started by a pull request.
- **Labels are maintainers' only.** `ci-approved` and `merge-approved` cannot be added by the author of an outside pull request.
- **`triage.yml` labels only this repository's own pull requests.** It runs on `pull_request` and skips a fork's pull request, whose token is read-only; a maintainer labels those by hand. GitHub blocks `pull_request_target` on public repositories by default, and the workflow no longer needs it.

## Known gaps

- **A fork's pull request cannot turn `ci` green.** The "Mark ci pending" and "CI gate" jobs post a commit status, and a fork's read-only token cannot. Until that is changed (a second workflow on `workflow_run` that posts the status, or the gate as a plain required job), an outside contribution has to be pushed to a branch in this repository by a maintainer to merge. Tracked in #32.
- **Clippy runs before `ci-approved`.** It compiles build scripts from the pull request. Approval before the run covers it for outside contributors; #32 has the choice of moving it behind the label.
- **Actions are pinned to tags, not commit SHAs** (#32).
- **"Label by changed files" fails to start** in this repository (#32).
