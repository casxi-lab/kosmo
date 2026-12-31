# Contributing

kosmo's source is divided into Cargo workspaces, as the
[source layout](docs/architecture.md#source-layout) describes. Before proposing
a change, enable the commit message hook once and run these commands from the
repository root:

```sh
git config --local core.hooksPath .githooks
cargo xtask check
git diff --check
git diff --cached --check
```

The first command enables the commit message hook in `.githooks/commit-msg`.
`cargo xtask check` runs the required checks that the next section describes.
The last two report whitespace errors in unstaged and staged changes.

## Building and checking

The Rust toolchain is pinned in `rust-toolchain.toml`, and rustup installs it
on first use. Each workspace has its own `Cargo.lock`: the product workspaces
`display/`, with the shared types `kosmo-types`, the provisional display
protocol `kosmo-proto` and its conformance suite `kosmo-proto-conformance`, the
pure cores `kosmo-scene`, `kosmo-focus`, `kosmo-surface`, `kosmo-clipboard`,
`kosmo-indicator` and `kosmo-capture`, software
compositing `kosmo-compositor`, the window policy module `kosmo-wm`, the
display server assembly `kosmo-server`, its headless backend
`kosmo-server-headless` and its nested host backend `kosmo-server-host`;
`framework/`, with the libraries `kosmo-math-model`, `kosmo-math-layout`,
`kosmo-jobs`, `kosmo-render`, `kosmo-platform`, `kosmo-testkit`, `kosmo-text`,
the exported client library `kosmo-client`, `kosmo-math-kalyx`, `kosmo-ui`,
`kosmo-backend-headless`, `kosmo-backend-display`, `kosmo-controls`,
`kosmo-math-controls` and `kosmo-scratchpad` and the facade `kosmo-sdk`; and
`desktop/`, with the graphical shell `kosmo-shell`, the one-line calculator
`kosmo-calc` and the program `kosmo`, alongside the repository tasks in
`xtask/`, run as `cargo xtask`.
`cargo run --locked --manifest-path desktop/Cargo.toml -p kosmo` runs the
program's line-mode terminal, and `cargo xtask check` runs these steps in
order and stops at the first one that fails:

1. `layout`: the source layout, as [the layout step](#the-layout-step)
   describes;
2. `goldens`: the pixel, layout tree and work-count goldens against their
   manifests, as [the goldens step](#the-goldens-step-and-cargo-xtask-golden)
   describes, and the fonts of `kosmo-text` against their asset manifest, as
   [the font assets](#the-font-assets) describes;
3. `fetch` and `deps`: the packages of each workspace, downloaded once and
   then checked offline, as
   [the fetch and deps steps](#the-fetch-and-deps-steps) describes;
4. `fmt`, `clippy` with warnings as errors, and `test --locked`, in each
   workspace that `WORKSPACES` in `xtask/src/check.rs` lists: `xtask`,
   `display`, `framework` and `desktop`. `test` takes each command that
   `SPLIT_TESTS` lists, so far that of `framework` and the probe pass of
   `desktop`, in four parts, one after the other: the first, with `--no-run`,
   only builds the tests; two run them, the unit tests with the integration
   tests of some names, then those of the others; and the last builds and runs
   the documentation tests. `clippy` then lints each workspace
   that `ORDINARY_PASSES` lists once more, without one of its members and
   without test targets, so far `framework` without `kosmo-testkit`: that
   member turns on the test hooks of `kosmo-platform` through an ordinary
   dependency, so every command over the whole workspace builds them, and
   this pass builds the other crates as ordinary builds do, without them,
   so that code outside tests cannot name them. `clippy` and `test` also
   build each package that `FEATURE_PASSES` lists once more with its
   features on: `kosmo-server` with `test-capture`, and
   `kosmo-backend-headless` and `kosmo-backend-display` with `test-hooks`.
   The workspace's command builds `kosmo-server` without its feature (so
   ordinary and release builds of it compile zero capture roles or
   entrypoints, and its `#![cfg(feature = "test-capture")]` tests compile
   empty), but both backends with theirs, which the dev-dependencies of
   `kosmo-sdk` turn on in the whole workspace. This pass builds each package
   by itself and runs those tests without call probes (linting all targets in
   `clippy`, while narrowing the `test` step targets listed in
   `FEATURE_TEST_TARGETS` so `kosmo-server` under `test-capture` runs its
   capture-harness and golden tests without the library unit tests (none is
   gated on `test-capture`; they run without the feature in the default
   `display` pass) or heavy property binaries already exercised by the default
   `display` pass). Last, `clippy` and `test` cover each workspace that
   `PROBE_PASSES` lists once more with its call probes on: `display` with
   `kosmo-compositor/call-probes`, `kosmo-server/call-probes`, and
   `kosmo-server-headless/call-probes`; `framework` with
   `kosmo-testkit/call-probes`, `kosmo-render/call-probes`,
   `kosmo-text/call-probes`, `kosmo-client/call-probes`,
   `kosmo-ui/call-probes`, `kosmo-controls/call-probes`,
   `kosmo-math-model/call-probes`, `kosmo-math-kalyx/call-probes`,
   `kosmo-math-layout/call-probes`, `kosmo-math-controls/call-probes`,
   `kosmo-scratchpad/call-probes`, `kosmo-jobs/call-probes`,
   `kosmo-backend-headless/test-hooks`, `kosmo-backend-headless/call-probes`,
   `kosmo-backend-display/call-probes`, and `kosmo-sdk/call-probes`; and
   `desktop` with `kosmo-calc/call-probes`, `kosmo-calc/test-hooks`,
   `kosmo-shell/call-probes`, `kosmo/call-probes`, and `kosmo/test-hooks`.
   This probe pass lints the probe code of every target. In `display` and
   `framework` it runs only the integration tests that `PROBE_TEST_TARGETS`
   lists, those that depend on the feature `call-probes`, since the
   workspace's command has run all the others; the `layout` step checks that
   the list leaves out no test that depends on the feature. In `desktop` it
   runs every test of the workspace again. So the probe passes run the tests
   of call relations of the headless backend (`tests/call_relations.rs` of
   `kosmo-backend-headless`), of the calculator (`tests/call_relations.rs`,
   `tests/display_call_relations.rs`, and
   `tests/reconnect_call_relations.rs`), and of the desktop shell, the
   interactive controls and the terminal (`tests/desktop_call_relations.rs`,
   `tests/menus_dialogs_call_relations.rs`, `tests/palette_call_relations.rs`,
   `tests/logical_outputs_call_relations.rs`,
   `tests/clipboard_call_relations.rs`, `tests/result_call_relations.rs`,
   `tests/two_dimensional_input_call_relations.rs`,
   `tests/history_call_relations.rs`, and `tests/insert_call_relations.rs` of
   `kosmo`, alongside VM suites including
   `tests/clipboard_vm.rs`), as [call probes](#call-probes) describes, and those
   of the counts of layout visits (`tests/layout_visits.rs` of `kosmo-ui`), of
   shaping and line breaking (`tests/layout_counts.rs` of `kosmo-text`) and of
   laying a formula out again (`tests/math_relayout.rs` of `kosmo-math-layout`);
5. `docs`: relative links and anchors in the Markdown files;
6. `commits`: the header of every commit message in `<base>..HEAD` keeps to
   the rules of the commit message hook. The base is the commit that the
   environment variable `CHECK_BASE` names; when it is unset, empty or all
   zeros, the base is the merge base of `origin/main` and `HEAD`;
7. `workflows`: `.github/workflows/` holds only regular files, and every
   `.yml` or `.yaml` file there, in any subdirectory, is UTF-8 and one YAML
   document with scalar keys, without anchors, aliases, merge keys, repeated
   keys or characters that YAML parsers read differently. No workflow
   mentions `pull_request_target` in any letter case, not even in a comment
   or through an escape; every job sets its own `permissions`; and in a
   workflow that runs on `pull_request`, no job requests write access and
   nothing outside `on`, neither the workflow `env` nor any job, names
   `secrets` in an expression, an `if` condition or a key, even inside a
   string literal. The workflow of the check has the form that
   [the jobs in CI](#the-jobs-in-ci) describes.

The `fetch` step is the only one that uses the network: the Cargo commands of
the later steps run with `CARGO_NET_OFFLINE=true`. The `layout`, `goldens`,
`docs` and `workflows` steps read only files that Git tracks, and so does the
`deps` step for the files it reads itself, so build output and ignored files
do not change the result; add a new file to the index with `git add` before
running the check.

Every workspace denies the Clippy lints `unwrap_used`, `expect_used`, `panic`,
`todo`, `unimplemented` and `allow_attributes_without_reason`. `desktop/` and
`xtask/` forbid `unsafe_code` at the workspace level; `display/` and
`framework/` deny `unsafe_code` at the workspace level while the `layout` step
enforces `#![forbid(unsafe_code)]` on every crate except the two host-transport
boundary crates (`kosmo-client` and `kosmo-server-headless`), which set
`#![deny(unsafe_code)]` on their library roots and isolate every
`#![allow(unsafe_code, reason = "...")]` module strictly to
`framework/client/src/host_sys.rs`,
`display/server-headless/src/host_mmap.rs`, and
`display/server-headless/src/host_copy.rs`. Every external command run by
`cargo xtask check` is also bounded by a 300-second per-command timeout
(`COMMAND_TIMEOUT`) so a blocking wait is killed, with the processes below it,
and reported cleanly instead of stalling CI (a process whose parent has ended
before is no longer below it, and stays), and the `layout`
step verifies that every tracked integration test under `tests/**/*.rs` gated
by an inner `#![cfg(feature = ...)]` attribute is covered by `FEATURE_PASSES`
(and listed in `FEATURE_TEST_TARGETS` when that pass narrows its test targets)
or by `PROBE_PASSES` (and listed in `PROBE_TEST_TARGETS` when that pass narrows
its tests), and rejects any `[[test]]` `required-features` outside the layout
allowlist (currently permitting only `kosmo-text/trusted_assets` with
`required-features = ["trusted-asset-gen"]`).
The root
`clippy.toml` lets tests unwrap, expect and panic: code in `#[cfg(test)]`
modules and in `#[test]` functions. `todo!()` is rejected in tests too. A
helper function in `tests/` outside a `#[test]` function returns a `Result`
or carries an `#[allow]`, and every `#[allow]` states its reason with
`reason = "..."`. The product workspaces also deny `disallowed_methods` and
`disallowed_types`, whose lists the root `clippy.toml` holds, as
[the determinism lints](#the-determinism-lints) describes.

`cargo xtask check --job <name>` runs only the part of the check that
[the jobs in CI](#the-jobs-in-ci) give to one of them.

`cargo xtask check --receipt <path>` also writes a JSON receipt of the run to
`<path>`, whether the check passes or fails, unless it fails before the first
step, as rule 8 of [golden images and
determinism](#golden-images-and-determinism) states. It records the job, or
`null` for the whole check, the commit,
whether the working tree was clean before and after the run, each step with
its status, duration and the values it observed (for the `fmt`, `clippy` and
`test` steps, the duration of each workspace's command in milliseconds, as
`<workspace>_ms`, of each pass without a member, as
`<workspace>_without_<member>_ms`, of each feature pass, as
`<package>_<feature>_ms`, of each probe pass, as
`<workspace>_call-probes_ms`, and of the four parts of a split test command, as
its name with `_build`, `_first`, `_second` and `_doc` before `_ms`; for the
`fetch` step and the `cargo metadata` commands of the `deps` step, the duration
of each command as
`<workspace>_<target>_ms`; for the `deps` step also the observations that its
section lists; for the `layout` step, the number of integration tests of each
product workspace, as `integration_tests`, and the number of paths of `std`
that the crates on the device use, as `std_paths`; for the `goldens` step, the
number of goldens that the manifests list, as `goldens`, the bytes of their
files, all together as `golden_bytes` and the largest as
`largest_golden_bytes`, and the
number of fonts that the asset manifest lists, as `fonts`), the first line of `rustc --version`, the runner
image (`ImageOS`, `ImageVersion`) and the GitHub Actions run (`GITHUB_RUN_ID`,
`GITHUB_RUN_ATTEMPT`, `GITHUB_EVENT_NAME`, `GITHUB_REF`, `GITHUB_SHA`); a
value the environment does not provide is `null`.

#### The jobs in CI

CI runs the check in `.github/workflows/check.yml` on GitHub-hosted
`ubuntu-24.04-arm` runners, for the head commit of every pull request to `main`
and for every push to `main`. The check is split into jobs that run at the same
time, each on a runner of its own:

| Job | What it runs |
| --- | --- |
| `repository` | `layout`, `goldens`, `deps`, `docs`, `commits` and `workflows`; `fmt` of every workspace; `clippy` and `test` of `xtask` |
| `display` | `clippy` and `test` of `display`, with its feature and probe passes; then, outside the check and its receipt, the smoke test of the nested host backend under Xvfb |
| `framework` | `clippy` and `test` of `framework`, with its feature and probe passes and the pass without `kosmo-testkit` |
| `desktop` | `clippy` and `test` of `desktop`, with its probe pass |

Each job runs `cargo xtask check --job <name>`, which has the step `fetch` in
every job, since only that one uses the network. The tests of `framework` and
`desktop` build the display server, so every job fetches the packages of every
workspace. Each sets `CHECK_BASE` to the base commit of the pull request or to
the commit before the push, installs the toolchain of `rust-toolchain.toml` with
rustup, and uploads its receipt as the artifact
`check-receipt-<job>-<commit>-<attempt>`.

The job named `cargo xtask check`, the one that the branch rules of `main`
require, needs all of them and always runs. It fails unless every one of them
succeeded: a job that failed, timed out, was cancelled or was skipped is no
success.

`JOBS` in `xtask/src/jobs.rs` gives each command and each internal step to
exactly one job, but for `fetch`, which each job has. Before a job runs its
first step, it checks what could leave something out of all of them, so that a
part that goes missing fails the others:

- that each command and each internal step has exactly one job, and that each
  job that runs Cargo has `fetch`;
- that exactly one part of a split test command runs each integration test that
  is tracked, the unit tests of the libraries and of the programs, and the
  documentation tests. An integration test on the allowlist of the `layout` step
  requires a feature, and no part may run it;
- that the workflow starts exactly these jobs, that each step of theirs is what
  `xtask/src/jobs.rs` lists, and that the required job needs them, always runs
  and compares each result with `success`. Only a script with the `if` of the
  smoke test is not listed: it prepares for that test, and nothing looks at what
  it does. The rules are those of `check_split` in `xtask/src/workflows.rs`.
  They list the keys that these jobs may have, and `continue-on-error` is none
  of them.

To change what runs where:

- When a new test falls between the parts of a split command, change the
  patterns of `SPLIT_TESTS` in `xtask/src/check.rs`. A pattern has characters
  and classes such as `[a-cx]` and `[!a-c]`, and one `*` at the end.
- A test that the workflow runs by itself is in `in_workflow` of its job.
- To move a command, move its name in `JOBS`. A new job is a new entry of `JOBS`
  and its name in the list `strategy.matrix.job` of the workflow; the workflow
  has no other jobs than the one with that matrix and the required one.
- The tests in `xtask/src/check.rs` and `xtask/src/jobs/tests.rs` say what each
  part and each job runs, and change with them.

GitHub counts a required job that is skipped as passed. So the last word of the
name of this one comes from a matrix: when the job is skipped, for example
because `if: ${{ always() }}` is gone, the name keeps the expression, the
required name reports nothing, and nothing can be merged. The other jobs report
every change of the workflow that `check_split` does not allow, but the required
job can still pass: when a change reaches that job itself, such as its step, its
`needs` or the default shell, or when the job of the parts has
`continue-on-error`, with which its result is `success` although it failed.
So before a change of the workflow is merged, look at the result of every job,
not only at the required one.

#### The time budget

`cargo xtask check` has a time budget in CI, which only this section states. It
is read from the receipts of hosted runs, and the job that takes longest counts:

| Line | Meaning |
| --- | --- |
| 900 s | A run on `main` above it is reported to the maintainers, and the remedies below are applied in their order until the check is below it again |
| 1,200 s | The hard limit: no version is released while the check takes longer |
| 240 s for one command | A command above it is reported and narrowed or split |

The smoke test under Xvfb is in no receipt; the time of its two steps is added
to that of the job `display`.

The budget is distinct from the timeouts, which stop a run that hangs:
`.github/workflows/check.yml` sets a timeout of 30 minutes for each job of the
table and of 5 minutes for the required one, and `xtask` enforces a 300-second
timeout for each command (`COMMAND_TIMEOUT` in `xtask/src/check.rs`). The line
for one command and the timeout hold for each part of a split command. Older
receipts, of the whole check in one job, hold the run of the tests of
`framework` as `framework_ms`, and the oldest their build too.

The remedies, in order:

1. Remove repeated work: loading the whole repository again, running tests in a
   probe pass that do not depend on probes, and separate test binaries that can
   be one.
2. For the line of the longest job, move commands to a shorter job or to a new
   one, as [the jobs in CI](#the-jobs-in-ci) describes; for the line of one
   command, split it into more parts, which does not make its job shorter. The
   required job keeps its name, so the branch rules of `main` stay as they are.
3. Cache external dependencies, and nothing else, with a time limit on
   restoring the cache.
4. Lower the case counts of fuzz, random-sequence and property tests whose
   scope is not frozen yet.

Frozen test ranges change only through an explicit scope change, and the bounded
exhaustive tests of pure cores are never reduced, so that the budget does not
relax what they cover.

Hosted runners differ in speed, so seconds are only recorded. New work states
its share of the budget before it starts, in what can be counted:

- Integration tests: each file `tests/<name>.rs` or `tests/<name>/main.rs` of a
  crate, since Cargo builds and links a test binary for each. The `layout` step
  prints their number for each product workspace and fails above 147 in
  `framework` and above 49 in `desktop` (`MOST_INTEGRATION_TESTS` in
  `xtask/src/layout.rs`); those of `display` are only counted.
- Goldens: the bytes of their files. The `goldens` step fails when one has more
  than 1,000,000 bytes or all of them together more than 8,590,271
  (`MOST_BYTES_OF_ONE` and `MOST_BYTES_OF_ALL` in `xtask/src/golden.rs`).
- Feature combinations: the entries of `ORDINARY_PASSES`, `FEATURE_PASSES` and
  `PROBE_PASSES`. New work adds none; a crate with new probes or counters joins
  the probe pass of its workspace through its feature `call-probes`.
- Fuzz, random-sequence, property and bounded exhaustive tests: their number of
  cases, or the enumeration that gives it with an upper bound. A new frozen file
  of exhaustive vectors has at most 2 MB. The existing case counts (10,000 and
  1,000) and the bounded exhaustive depth (`STEPS = 6`) stay as they are.

Only jobs on runners of the same speed are compared. The runners of one run
differ, so each job is judged by itself, from its first Clippy command. Most of
its time goes to the external packages, so it grows slowly; after a change of
those, of the toolchain or of a build profile, compare the limits with new
receipts. A new job needs a line in this table, and one without a Clippy command
another command to judge it by. A job counts as slow when that command takes at
least:

| Job | Command | Slow from |
| --- | --- | --- |
| `repository` | `xtask_ms` of `clippy` | 5.5 s |
| `display` | `display_ms` of `clippy` | 9 s |
| `framework` | `framework_ms` of `clippy` | 15.5 s |
| `desktop` | `desktop_ms` of `clippy` | 13.5 s |

### The layout step

`layout.toml` at the repository root is the layout table: the product
workspaces with their layers, the workspaces each one uses, their target
platforms and `lock-allowlist` locations, the tool workspace `xtask`, and every
crate that exists with its directory, layer, marks and allow entries. Its
comments describe each field. The `layout` step reads it and the tracked files,
without running Cargo, and reports every problem it finds, one per line as
`<path>[:<line>]: <message>`, sorted by path and then by line number. Problems
at a place in a Rust file, in a table that does not parse and in a row of
`xtask/std-paths.toml` carry a line number; problems in manifests and problems
of a whole file, such as a missing attribute of a library root, do not. It
checks:

- the table: it parses, without unknown keys; layer identifiers are unique
  across workspaces; each crate's layer exists, its directory lies inside the
  layer's workspace, and no two crates share a directory; the last part of
  each crate's path is the crate name without the prefix `kosmo-`, or the
  whole name when it does not start with the prefix, and a crate elsewhere
  fails with the directory where it belongs; `uses` names known
  workspaces; a `provisional` condition is not empty; a facade is an export
  crate; no crate of a layer marked `publish = false` is publishable;
  `same-layer` lists crates of the same layer; `platform` lists at least one
  known platform category, each once, and no pure-core crate has it; no
  workspace or tool directory is the repository root or lies inside another;
  each `lock-allowlist` lies inside its workspace; every path is relative to
  the repository root and written without `.`, `..`, empty parts or a
  trailing `/`; `targets` lists at least one target platform, each once. The
  layers of each workspace and their
  order, as the [source layout](docs/architecture.md#source-layout) lists
  them, `uses`, `publish = false` on layers D4 and F4 (conformance and
  integration tests), `facade-only` on layer S1 (first-party applications) and
  the crate `kosmo` in layer S2 (the program) are as the source layout fixes
  them, so changing them in the table fails until the rules change. When the
  table does not parse or is not consistent, only the checks marked "also
  without a table" below run;
- workspace roots: there is no `Cargo.toml` at the repository root (also
  without a table); each product workspace with crates in the table has a
  tracked root manifest that declares `[workspace]` and no `[package]`, and a
  `Cargo.lock`; a product workspace without crates has no root manifest; each
  tool workspace has a `Cargo.lock`, and no other directory has one. The
  crates of a workspace whose root manifest is missing or declares no
  `[workspace]` are not checked further;
- members: every tracked file whose name is `Cargo.toml` in any letter case is
  spelled exactly `Cargo.toml` and is a workspace root, a tool manifest or the
  manifest of a crate of the table; each crate of the table has a tracked
  manifest with the crate's name, which declares neither `[workspace]` nor
  `package.workspace`, so the crate belongs to the root of its workspace;
  the `members` of a root list exactly its crates, without patterns;
- the form of the manifests: members inherit every dependency from the
  `[workspace.dependencies]` of their root with `workspace = true`, adding at
  most `features` and `optional`. There, an external dependency has an exact
  version, `version = "=x.y.z"` with an optional pre-release or build suffix,
  and a `path` dependency names a crate of the table and has
  `version = "=<the version of kosmo>"`; a crate of the table is declared only
  with its `path`. A tool workspace has the same exact versions, no `path`
  dependency and no dependency on a crate of the table, also in its
  `[workspace.dependencies]`. No dependency uses `git`, `branch`, `tag`,
  `rev`, `registry`, `registry-index` or `package`, and no manifest has
  `[patch]` or `[replace]` or the spellings `dev_dependencies`,
  `build_dependencies`, `default_features`, `proc_macro` and `crate_type`;
- features of members: no feature of a member names an external dependency
  of the member, neither as `<dependency>/<feature>` or
  `<dependency>?/<feature>`, which turn on a feature of it, nor as
  `dep:<dependency>`, which turns it on, nor as a bare `<dependency>` that is
  not a feature of the member, which turns on an optional dependency as
  `dep:` does. Features of members name only their own features and crates
  of the table, so in the product workspaces only declarations, which the
  allow entries of [the deps step](#the-fetch-and-deps-steps) compare,
  choose the features of crates.io packages; the tool workspace `xtask`
  has no allow entries, and this rule does not read its manifest;
- directions: every internal dependency that a manifest declares, in
  `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]` and their
  `[target.*]` forms under any condition, follows the directions of the
  source layout. A crate of another workspace is an export crate of a
  workspace that `uses` names, and a facade when the dependent's layer is
  marked `facade-only`; a crate of the same workspace is in a lower layer, or
  in the same layer and listed in the dependent's `same-layer`; a pure-core
  crate depends only on pure-core crates. Each crate that `same-layer` lists
  is a dependency, and the internal dependency graph, dev-dependencies
  included, has no cycle;
- kalyx: no crate of the table other than the kalyx adapter
  `kosmo-math-kalyx`, and not the tool workspace `xtask`, declares the
  package `kalyx`, in any dependency table, `[target.*]` forms and the
  `[workspace.dependencies]` of `xtask` included. The package is found by its
  name, as Cargo finds it: for an entry inherited with `workspace = true`, the
  `package` that its declaration in the root renames, or else its key,
  whatever `package` the entry itself names; for any other entry, the
  `package` that it renames, or else its key. So a renamed `kalyx` fails here
  as well as being a rename. A crate that depends on `kosmo-math-kalyx`
  reaches kalyx through it, which this rule does not check;
- window libraries: no crate of the table other than the nested display server
  backend `kosmo-server-host`, and not the tool workspace `xtask`, declares
  `winit` or `softbuffer` in any dependency table, `[target.*]` forms and
  `[workspace.dependencies]` of `xtask` included (found by package name as the
  kalyx rule finds kalyx), and no crate in the table depends on
  `kosmo-server-host`;
- the control crates: the basic controls `kosmo-controls` declare no
  package whose name starts with `kosmo-math-`, found by its name as the
  kalyx rule finds kalyx, in any dependency table, `[target.*]` forms, dev
  and optional dependencies included; and the math controls
  `kosmo-math-controls` and the layout engine `kosmo-math-layout` reach
  neither `kosmo-jobs`, nor `kosmo-math-kalyx`, nor the package `kalyx`: not
  through an entry of their own in any dependency table, nor through the
  entries of `[dependencies]` and `[build-dependencies]` and their
  `[target.*]` forms, optional ones included, of the crates of the table that
  those reach in turn. The dev-dependencies of a dependency are not followed,
  since Cargo does not build them. Each entry of the two crates through which
  one of the three is reached is reported with the shortest path to it;
- the repository boundary: no package or dependency is named `krepi` or starts
  with `krepi-` or `krepi_`; no `path` and no symbolic link leaves the
  repository (symbolic links also without a table); there is no submodule
  (also without a table). Symbolic links, the literal paths of `include!`,
  `include_str!`, `include_bytes!` and `#[path = "..."]` in Rust files,
  `#[path]` inside `cfg_attr`, an inner `#![path]` at the start of an inline
  module written out in the source and names written as raw identifiers such
  as `r#path` included, and the target paths and `build` of manifests stay
  inside their workspace, or inside the repository outside the workspaces; an
  absolute path leaves the repository. A literal path that brings in code
  ends with `.rs`, since the steps read no other file as Rust. A `#[path]`
  inside an inline module is resolved from the module's directory, and a
  `#![path]` like a `#[path]` on the module; in a file other than a `mod.rs`
  file, which may be a crate root or a module file, both of the directories
  that rustc may use are checked.
  The `workspace`, `readme` and `license-file` of `[package]` and the `readme`
  and `license-file` of `[workspace.package]` do not leave the repository.
  Paths are joined as written, without following symbolic links, so none of
  these paths, no dependency `path`, no `members` entry and no target of a
  symbolic link (also without a table) passes through a tracked symbolic link
  before its last part. Every tracked `.rs` file can be read as Rust tokens,
  so a fixture that is not Rust does not end in `.rs`;
- the Cargo configuration (also without a table): the only Cargo
  configuration is the regular file `.cargo/config.toml`, which holds only
  `[alias]` with the single alias `xtask`; a `.cargo` entry or configuration
  file anywhere else, in any letter case, fails;
- the Clippy configuration (also without a table): the only Clippy
  configuration is the regular file `clippy.toml` at the repository root.
  Clippy reads the nearest one at or above a crate's directory, so a
  `clippy.toml` or `.clippy.toml` anywhere else, in any letter case, fails,
  and so does a `.clippy.toml` at the root;
- pure-core crates: everything under `src/` is a regular file, not a symbolic
  link; the library root has `#![no_std]`, not behind `cfg_attr`, and
  `#![forbid(unsafe_code)]`; the library root and every file that `include!`
  or `#[path = "..."]` brings in are `.rs` files under `src/`, and the
  directory that a `#[path]` or an inner `#![path]` gives an inline module
  lies under `src/`; there is no build script and no external dependency in
  any dependency table; no Rust file under `src/`, tests included, contains
  the names `Cell`, `RefCell`, `UnsafeCell`, `OnceCell`, `cell` or `atomic`,
  raw identifiers and macro bodies included, so not even a local variable is
  named `cell`; `extern crate std` appears only with `#[cfg(test)]` directly
  on the `extern crate` item, not merely inside a `#[cfg(test)]` module.
  `alloc` may be used;
- build scripts and procedural macros: a crate has a build script
  (`package.build` names a file, or `build.rs` is tracked and `build` is not
  `false`) or is a procedural-macro library (`[lib]` sets `proc-macro = true`
  or lists `proc-macro` in `crate-type`) only when the table marks it
  `build-script` or `proc-macro`, and a crate with such a mark has one; a tool
  workspace has neither;
- versions and publishing: the table lists `kosmo`, which has a version;
  every crate has the version of `kosmo`, after inheritance from
  `[workspace.package]`; `publish` resolves to `false` exactly for the crates
  that the table does not mark publishable;
- provisional crates: no pure-core crate depends on a crate marked
  `provisional`, through any dependency table;
- export crates: an export crate has no direct external dependency;
- the platform boundary: a library crate, one with a `[lib]` table or a
  tracked `src/lib.rs`, is a core library unless its entry lists platform
  categories in `platform`, the platform boundary column, which a crate
  without a library target leaves out. In every Rust file
  under the `src/` of a library crate, unit tests and inline modules
  included, no path, macro or type that the
  [platform boundary](docs/architecture.md#platform-boundary) forbids is
  used, unless one of the crate's categories allows it; the comments of
  `layout.toml` list what each category allows: `standard-streams`,
  `arguments`, `exit-code`, `real-clock`, `threads`, `files` (which
  allows `std::fs` and `std::path` but not `std::io`), `local-sockets`,
  `shared-memory`, `window-library`, `environment` and `child-processes`. The step expands `use`
  trees with their renames and glob imports, follows `extern crate` renames,
  type aliases, paths from the crate root, paths that start with `self` or,
  in an `impl`, with `Self`, and qualified paths such as
  `<kalyx::Context>::new`, lets items and `macro_rules!` macros hide the
  names they define, and reports each use with its file and line: an import
  of a forbidden item, a path that names one or an item inside one, and a
  call of a forbidden macro. Compile-time `env!`, comments, doc comments and string
  literals are not uses;
- the [standard library on the
  device](docs/architecture.md#standard-library-on-the-device): the `host-only`
  and `host-only-modules` marks are those that `HOST_ONLY` in
  `xtask/src/layout/std_paths.rs` fixes, and each marked module is declared in
  the library root directly under
  `#[cfg(any(target_os = "linux", target_os = "macos"))]`. All other code
  under `src/` is code on the device, except items whose `cfg` condition fails
  when `test` and every feature are off, such as `#[cfg(test)]` and
  `#[cfg(feature = "call-probes")]`, and files that only such items or marked
  modules bring in; an item under a condition on the target counts. In this
  code every path of `std` is listed for the crate in `xtask/std-paths.toml`,
  read as the platform boundary check reads paths, up to the first part that
  starts with an upper-case letter, so `Ordering::Relaxed` counts as
  `std::sync::atomic::Ordering`; a macro counts with its `!`, and the import
  of a module only when the crate writes no longer path through it. A glob
  import of a module of `std` fails, as does every use of an item that the
  platform boundary forbids, even one that a category of the crate allows.
  No crate on the device has a normal or build dependency on a host-only
  crate, `kosmo-testkit` behind `call-probes` excepted, and no code on the
  device names a marked module, or an item that a library root re-exports from
  one, outside an item directly under the same `cfg` and the files that only
  such items bring in. A glob import from a marked module fails outside those
  files, even under the `cfg`. In the table every row has a path, crates, a
  purpose and what carries it on the device; the paths, and the crates of a
  row, are in ascending order; and each crate of a row writes the path;
- the deterministic path: the crates that the architecture names on the
  path, `kosmo-types`, `kosmo-ui`, `kosmo-render`, `kosmo-text`,
  `kosmo-controls`, `kosmo-math-controls`, `kosmo-math-layout` and
  `kosmo-compositor`, are marked `deterministic` when the table lists them. In
  every Rust file in the directory of a crate that the table marks
  `deterministic`, in any of its targets, no lint attribute `allow`, `expect`
  or `warn`, also inside `cfg_attr`, in the bodies of macros and when written
  with raw identifiers such as `r#allow`, names `clippy::disallowed_methods` or
  `clippy::disallowed_types`, their former names `clippy::disallowed_method`
  and `clippy::disallowed_type`, or the groups `clippy::style` and
  `clippy::all` that hold them. The one
  exception is a single unconditional inner attribute `#![allow(...)]` or
  `#![expect(...)]` of `clippy::disallowed_methods` alone at the start of
  `src/det_math.rs` of `kosmo-render`, the wrapper module that calls libm,
  which declares no module in another file and includes no file; the
  exception covers every listed method in the module and in the inline
  modules inside it, so review reads that the module only forwards to
  `libm`; a deterministic crate keeps its files as regular files, has no
  build script, names in its manifest only `.rs` files under its directory
  as the roots of its targets, and `include!` and `#[path]` in it bring in
  only `.rs` files under its directory, so that, outside the limits below,
  the step reads every file that the crate compiles; a file under its
  `tests/` also brings in `.rs` files under `tests/` of another crate of its
  workspace that is marked `deterministic` too and that the table lets it
  depend on, whose files the step reads with that crate, so that the tests
  of several crates share one set of cases;
- the test clock: tests take time only from an injected clock, so no test
  code of a crate of the table or of a tool workspace calls
  `std::thread::sleep` or `std::time::SystemTime::now`. Test code is every
  Rust file under a crate's `tests/`, `benches/` and `examples/`; under its
  `src/`, the items under `#[test]` or under a `cfg` attribute whose
  condition names `test` outside `not(...)`, as `#[cfg(test)]` and
  `#[cfg(all(test, unix))]` do, all of a module with an inner
  `#![cfg(test)]`, and the files of the modules that these declare or
  include, with the modules that those declare or include in turn; the
  whole `src/` of `kosmo-testkit` and of the crates of layers D4 and F4;
  and the doc tests under `src/`: the fenced code blocks of doc comments,
  written with `///`, `//!`, `/** */`, `#[doc = "..."]` or `doc` inside
  `cfg_attr`, that rustdoc may run as Rust: not marked `custom`, nor
  `ignore` without an `ignore-<target>`, and without a tag, with only
  classes and attributes in braces, as `{.rust}`, or with at least one of
  `rust`, `compile_fail`, `no_run`, `should_panic` and the other tags of
  Rust tests, in any order, read with their hidden lines. The uses are
  found as the platform boundary check finds them, so imports, renames and
  glob imports are followed, an import of either function is reported as
  well as each use, comments and string literals do not match, and
  `SystemTime` used as a type is not a use. Each use is reported with its
  file and line, and so is a doc test whose tokens cannot be read;
- decoding without allocation: `kosmo-proto`, which decodes the frames of the
  display protocol, does so without heap memory. No Rust file under its
  `src/`, unit tests included, names the crates `alloc` and `std`, a type of
  theirs that owns heap memory, such as `Vec`, `String` or `Box`, or a method
  that may allocate, such as `to_vec`, `to_owned`, `sort` or `collect`, nor
  calls `vec!` or `format!`; `include` and `macro_use`, which would hide a
  use, are rejected as well. `NAMES` and `MACROS` in
  `xtask/src/layout/decoding.rs` are the full lists. A name counts wherever it
  stands, in the bodies and arguments of macros too, and also as a field or a
  function that allocates nothing, such as `core::mem::replace`; comments and
  strings do not match. Only the statement `extern crate alloc;` and the
  function `encode_message_vec` in `src/lib.rs` are exempt; nothing else in
  the crate names that function, and it holds no `impl`, `macro_rules!` or
  `include!`. The crate is marked `pure-core`, so all its code lies in
  these files. The check counts no allocation at run time, and it does not
  read `kosmo-types`, the only dependency of the crate, which is `no_std`
  without `alloc`;
- colours and sizes from design tokens: three crates write none of their own
  in the Rust files under their `src/`, test-only items and modules left out.
  The basic controls `kosmo-controls` use no constructor or constant of
  `Color`, such as `Color::opaque`, `Color::TRANSPARENT` or `Color::default`,
  no `Fx::from_pixels` or `Fx::from_units` with any argument, and do not read
  the constant `TOKENS`. The math controls `kosmo-math-controls` and the
  calculator `kosmo-calc` also convert between pixels and units, so a second
  rule holds for them: they use no constructor or constant of `Color` either,
  and do not call the two functions of `Fx` with an argument that is written
  with integer literals alone, such as `12` or `10 * 64`, but they may read
  `TOKENS`. Aliases by `use` and `type` in the same file and qualified paths
  are followed; comments and strings do not match. `CONVERSIONS` in
  `xtask/src/layout/tokens.rs` lists the literals that the second rule
  permits because they only convert between pixels and units, so far one, each
  with its file, its call and the reason, and each for one use; an entry
  whose file no longer has that use fails the step. The second rule looks
  only at the direct argument, so review covers a number of pixels that
  reaches the two functions through a variable, a constant, a function, a
  method, a cast or another type, and the two functions where they are passed
  as values. For both rules review covers a `Default::default()` that is
  inferred to be a colour and an alias that another file defines;
- call probes and test hooks: in every manifest of the product workspaces,
  a dependency on `kosmo-testkit` other than a dev-dependency is optional
  and turned on only by the crate's feature `call-probes`, as
  `call-probes = ["dep:kosmo-testkit"]`; no dependency declaration,
  dev-dependencies and the `[workspace.dependencies]` of the roots
  included, turns on the `call-probes` of a crate, as
  `features = ["call-probes"]` or `features = ["kosmo-ui/call-probes"]`
  would; none but a dev-dependency, and the dependency of `kosmo-testkit` on
  `kosmo-platform`, turns on the `test-hooks` of a crate; the `test-hooks`
  of a crate turns on neither its own `call-probes` nor the `call-probes` of
  a dependency; no feature of a crate other than `call-probes` and
  `test-hooks`, its default features included, expanded through its feature
  table, turns on its own `call-probes` or `test-hooks` or the
  `call-probes` or `test-hooks` of a dependency; and its default features
  do not turn on `kosmo-testkit` either. So the probes at the entries are
  compiled only when the command line turns them on, and test hooks only
  then, in tests and in builds that include `kosmo-testkit`, as every command
  over the whole `framework/` workspace does; the `clippy` step therefore lints `framework/`
  once more without `kosmo-testkit` and without test targets, as step 4 of the
  check describes, so that the platform interface, the backends and the
  framework core build there without the hooks, as ordinary builds do;
- the tests that need call probes, in the workspaces for which
  `PROBE_TEST_TARGETS` in `xtask/src/check.rs` lists the only tests that the
  probe pass runs: every integration test whose file names the feature, as
  `feature = "call-probes"` in an attribute or in the arguments of a macro
  as `cfg!`, also under `not(...)`, is listed, and every listed name has such
  a file; no other file under `tests/` names it, nor does any file, a listed
  test included, that a test brings in with `mod`, `#[path]` or `include!`;
  no unit test or doc test anywhere else in a crate, its examples included,
  names it; and no condition that names it leaves out such tests when the
  feature is off, whether it is that of a `cfg`, of an arm of `cfg_select!`,
  or of a `cfg_attr` that adds a `cfg`, the `path` of a module, neither file
  of which may then have tests, or docs. So the module that holds the probes
  of `kosmo-compositor`, with its unit tests, is under
  `any(test, feature = "call-probes")`. Nor do the `required-features` of a
  program, an example or a benchmark name it or the same feature of a
  dependency, in any workspace. Comments, other strings and variables do not
  match. The step expands no macro and does not follow values, so review
  covers a test that depends on the feature through the expansion of a macro
  defined outside test code, through an item outside test code whose value the
  feature changes, or in docs that `include_str!` brings in, whose code is an
  indented block without a fence, or whose fences stand under a condition
  besides the feature, as that of a platform;
- the integration tests: a `[[test]]` of a manifest is the file
  `tests/<name>.rs` or `tests/<name>/main.rs` of its name, and `framework/`
  and `desktop/` have at most the number of them that [the time
  budget](#the-time-budget) allows. No `[[example]]` or `[[bench]]` sets
  `test = true`, since the parts of a split test command run none of its tests;
- the shape of the workspace roots: a product workspace root sets
  `resolver = "3"`, sets the six Clippy lints above and `disallowed_methods`
  and `disallowed_types` to `deny` or `forbid` in `[workspace.lints.clippy]`
  and the groups that hold them, `restriction`, `style` and `all`, to
  neither `allow` nor `warn`, writes every key of `[workspace.lints.clippy]`
  with `_` and the lints above under their current names, since Clippy
  reads `disallowed-methods` as `disallowed_methods`, `disallowed_method` as
  `disallowed_methods` and `option_unwrap_used` as `unwrap_used`, sets
  `overflow-checks = true` in `[profile.release]` and `false` nowhere in
  `[profile]`, package overrides and `build-override` included, and has no
  `exclude` or `default-members`;
  each member sets `[lints] workspace = true`;
- coverage: `WORKSPACES` lists exactly the tool workspaces and the product
  workspaces with crates.

The layout step has limits. It sees only tracked files, so a new manifest is
checked only after `git add`. It checks the dependencies that manifests
declare, not the graph that Cargo resolves, and counts a dependency under a
`[target.*]` condition for every platform and a `#[path]` inside `cfg_attr`
under any condition. It finds only literal paths and knows the macros and
attributes only by their own names: paths built by macros such as
`include!(concat!(...))`, and a macro imported under another name, as with
`use core::include_str as text;`, are not checked. Modules that a macro
generates are not recognized either, so the `#[path]` and `#![path]` of an
inline module such as `mod $name { ... }` in a `macro_rules!` body are not
checked. The product code of a deterministic crate can bring in files of its
own `tests/`, those can bring in test files of another such crate, and through
them come other files of that crate. The step finds the lint attributes in all
of these files, each with the crate that has it, but the checks that read only
`src/` do not read them for the crate that brings them in. Lint attributes are
found by their own names too, so one that a
macro assembles from parts or a procedural macro adds is not found, nor is
one in a crate that the table does not mark `deterministic`, also when a
`macro_rules!` macro of such a crate carries it into a deterministic crate
that calls the macro, or brings in, with a literal `include!` that rustc
resolves from the file that calls the macro, a file that the step does not
read. The rule of the wrapper module reads only the tokens
of `src/det_math.rs`, so a module declaration or an `include!` that a macro
defined in another file expands inside the wrapper module is not found,
and the module's exception covers the code that it brings in; review reads
the macros that deterministic crates call. The test clock check has
the limits of the platform boundary check in how it reads tokens, imports
and macros, though it reads the test code of every crate, one without a
library target included, and counts the lines of a test item, from its
first attribute to its end, as test code, other code on those lines
included. A test module in its own file does not see what its parent
module imports, so a `sleep` taken with `use super::*` from a parent that
imports `std::thread::sleep` is not found. It finds test targets by their
directories, not by a `path` of `[[test]]`, `[[bench]]` or `[[example]]`
elsewhere, and does not read indented code blocks or fenced ones in a
block quote or on the line of a list marker, as ``> ``` `` and ``- ``` ``
begin them, all of which rustdoc also runs, doc comments that a macro
writes, as `#[doc = include_str!("...")]` does, or a test attribute that
`cfg_attr` adds. It cannot see what build scripts, procedural macros or
configuration outside the repository, such as `$CARGO_HOME/config.toml`,
`RUSTFLAGS` or `CLIPPY_CONF_DIR`, change, and a changed `xtask` alias no
longer runs the check at all; review covers these.
What Cargo resolves from the manifests is checked by the deps step, not by this
one.

The platform boundary check reads tokens, not the names that the compiler
resolves. It does not find a forbidden item in a path that a macro assembles
from parts, as in `$krate::fs` in a `macro_rules!` body; in an item that a
crate reaches through a re-export, whether another crate's or its own, as in
`clock::Context::new` after `pub use kalyx::Context;` in a module `clock`,
through a path that starts with `crate` or `super`, through `self::` in a
block that has an item of that name, which the step reads in the block
instead of its module, or through a type alias with generic parameters;
through an `extern crate` rename in another file or an import in the body of
a macro call; through a glob import whose path goes through another glob
import of the same module or block, directly or through a rename, as
`use time::*;` after `use std::*;`; in a path from the crate root right after
a comparison `>` that follows a `<` in the same statement; or in code that
`include!` or `#[path]` brings in from outside `src/`. It reads only the
`src/` of a crate, even when `[lib] path` puts the library root elsewhere,
and does not check a crate without a library target. A path of one segment
does not say whether it names a type or a value, so a function, constant or
static hides a forbidden type of the same name, a module, type or trait
hides a forbidden value of the same name, as `mod UNIX_EPOCH` beside
`use std::time::*;`, and an imported name hides a forbidden macro of the
same name. The other way round, the step reports
some code that uses no forbidden item. It counts a name that a module
imports, one by one or with a glob import, also in the modules inside it,
and does not tell a path from a name that is not one: a variable,
parameter, field, enum variant or generic parameter with the name of an
item that an import of its module or of an outer module brings in, as the
variant `Instant` beside `use std::time::*;`, is reported as that item. It
does not know the macros that `#[macro_use]` brings out of a module, so a
call of such a macro with the name of a forbidden macro is reported as that
macro. Renaming one of them resolves it. Review covers these. The step
reads nested brackets with one level of recursion for each level of
nesting, so a file whose brackets nest some thousands of levels deep stops
the check with a stack overflow, which fails the check rather than passing
it.

The check of `std` on the device reads the `src/` of a crate without a library
target too, and has the other limits of the platform boundary check. Nor does
it find what no path in the source names: the names of the standard prelude, as
`Vec` and `format!`; types that the compiler infers, as the guard that
`Mutex::lock` returns; and methods that only `std` gives to a type of `core`,
as `f64::floor`. It takes every feature as off, a default feature too, and does
not see a dependency's own use of `std`. It does not find a marked module that
code reaches through a macro, or through an item, of its own crate or another,
that stands under the condition of the marked modules, as
`DisplayBackend::connect` does. And it finds the end of what a condition leaves
out by its marks and keywords. A field or a variant takes those after it with
it, mostly to the end of the list, when a `<` in its value is a comparison or a
shift, or when it is a field without a name and its type is a function pointer.
Review covers these.

The other way round, the step reports some code that is not on the device. A
name that an import under the condition of the marked modules brings in counts
wherever code outside the condition uses it, also when another import brings it
in on other targets: take such a name from a module of its own that exports it
under both conditions. `super::host` in any file of a crate counts as the marked
module `host` of that crate; another name resolves that. Where `x.rs` and
`a/x.rs` both exist, `mod x;` in `a.rs` counts for both, so that a file that only
code for the host brings in is checked all the same; another name resolves that
too. And a field or an arm that a condition leaves out ends too early when its
value is a closure with several parameters, or names a type with several
arguments right after a keyword, as in `return <S<u8, u8>>::f()`; a function or
a type alias in its place resolves that.

To use a path of `std` in code on the device, first write the path of the same
name in `core` or `alloc` if there is one; `alloc` needs `extern crate alloc;`
in the library root. No row allows an item of the platform boundary, such as a
thread, a file or the host clock: code on the device gets those through a port,
and code for the host belongs in a host-only crate or module. For any other
path add a row to `xtask/std-paths.toml`, or add the crate to the row of the
path, and say in `device` what carries the item on a device, such as the heap
or a lock: each row is something that kosmo asks of the standard library of the
device. Remove a row, or a crate from a row, with its last use. Code that only
tests use belongs under `#[cfg(test)]` or in `tests/`. Marking a crate or
module host-only changes `HOST_ONLY` as well.

The source layout gives the export crates of `display/` no external
dependency at all, not even through other crates, and the layout step checks
only the external dependencies that each crate declares itself. For an export
crate of `display/` that is pure core, as `kosmo-types` is, the rest follows
from its checks: a pure-core crate depends only on pure-core crates, and no
pure-core crate declares an external dependency. For an export crate of
`display/` that is not pure core, review checks the crates it depends on.

A change that adds a crate puts it in a directory of its workspace named
after the crate without the prefix `kosmo-`, such as `framework/render` for
a crate `kosmo-render`, or after the whole name when it does not start with
the prefix: crate names keep the prefix for publishing on crates.io, and
directories need not. The change registers the crate in `layout.toml` with
its directory, layer and marks, with its platform categories when it is
a library crate at the platform boundary and with `deterministic = true`
when it writes layout coordinates, layout trees, display lists, glyph
positions, coverage or pixels, adds its directory to the
`members` of its workspace root, and declares it in the root's
`[workspace.dependencies]`, under its name and with the path of its
directory, when other crates depend on it.
The first crate of a workspace also adds the workspace's root manifest,
`Cargo.lock` and allowlist and adds the workspace to `WORKSPACES`.

### The goldens step and `cargo xtask golden`

A crate with goldens, so far `kosmo-render`, `kosmo-text`, `kosmo-ui`,
`kosmo-controls`, `kosmo-math-controls`, `kosmo-math-layout`,
`kosmo-compositor`, `kosmo-server`, and `kosmo-calc` (work-count goldens), as
`SETS` in `xtask/src/golden.rs` lists them, keeps them in its directory
`tests/golden/`: one file for each golden, `<name>.px` for a pixel golden,
which holds a drawn buffer as the
[digests rule](docs/architecture.md#determinism-rules) encodes it,
`<name>.tree` for a layout tree golden, which holds a layout tree or the boxes
of a formula as text, or `<name>.count` for a work-count golden, which holds
deterministic work counts as text, and `MANIFEST`, with one line
`<digest>  <name>` for each golden: the SHA-256 of the file in 64 lowercase
hexadecimal digits, two spaces and the name, sorted by name. Each crate has at
most one set in `SETS`, naming its own integration test file, Cargo feature
list, accepted file extensions, and reference function, so rules for work-count
goldens apply only to sets registered for them while pixel and layout tree sets
keep their stricter rules. The goldens of `kosmo-render`
hold a scene of each kind of command. Those of `kosmo-text` hold the strings
whose glyphs its tests pin, each laid out by the font set and drawn by
vello_cpu from the coverage masks of the glyph cache, in opaque black on
transparent black, on a canvas of its layout box rounded outwards to whole
pixels with a margin of 2 pixels on each side, and the characters of formulas,
drawn in the same way in a grid with stretched characters below it; the line
breaks of `kosmo-text` are pinned as text in its tests and have no goldens.
Those of `kosmo-ui` hold the layout trees of its layout cases, each a control
tree of rows, columns, scroll containers, text leaves and fixed-size leaves
laid out under the constraint of its root with the table of design tokens and
the font set of the bundled fonts, and the layout tree and the drawing of a
scene of the design tokens, which a round lays out and draws on a surface of
240 by 160 pixels and vello_cpu draws from the coverage masks of the glyph
cache over the background colour of the tokens. Those of `kosmo-controls`
hold the layout tree, named `layout-<scene>`, and the drawing, named
`<scene>`, of each of its scenes, which a round lays out and draws in the
same way on a surface of the size that [the page on
controls](docs/features/framework/controls.md#goldens) lists. Those of
`kosmo-math-controls` hold the drawings, named `formula-<case>`, of scenes
of the formula editing control over a line with each kind of hole or with
the cursor between two items, which a round lays out and draws in the same
way on a surface of 160 by 24 pixels, or by 44 for a fraction, and, named
`formula-edit-<case>`, over eight formulas with the cursor in a slot, with a
selection or larger than their surface, and, named `formula-error-<case>`, over
four formulas with an error, each on a surface of its own size, and
the drawings, named `result-<case>`, of scenes of the result view over a
current value, a
current error and a stale value, on a surface of 440 by 48 pixels for the
values and of 440 by 24 for the error, and the
drawings, named `math-<case>`, of twelve formulas in the read-only formula
control, in both contrasts and at the four font sizes. Those of
`kosmo-math-layout` hold the boxes of its formulas, 48 in one line and 8 long
ones, `long-<case>`, each in a width, set at 16 pixels with the made-up font of
its tests. Those of `kosmo-compositor` hold the pixel
goldens of eight software compositing scenes, named `compose-<case>`, and five
scan-out format conversions, named `format-<format>` and `convert-<case>`, on a
surface of 64 by 48 pixels, and of eight outputs, named
`output-matrix-<size>-<rotation>-<scale>`, each drawn at the logical size of
its name, rotated and scaled. Those of `kosmo-server` hold nine `320x96`
`Rgba8Premul` pixel goldens: six of the trusted presentation and of test
captures (`tp-*`) and three of translucent popups, dialogs and overlays
(`server-alpha-*`). Those of `kosmo-calc` hold sixteen work-count goldens
(`<scenario>-<width>x<height>.count`) covering eight calculator scenarios at
480x200 and 2400x1080, compared by `tests/work_counts.rs` under `call-probes`
(without `test-hooks`). A layout tree is UTF-8 text as `LayoutTree::text`
writes it: the line `layout-tree 1`, the format and its version, and then one
line for each box in preorder, with its index, its parent's index, the kind and
key of its control, the smallest and largest size of its constraint, its
position, its size, its baseline, its scroll offset, the axes along which it
overflows and whether it draws, every number an integer, a count, a key or a
value in 1/64 pixel. The boxes of a formula are UTF-8 text as `MathBoxes::text`
writes it: the line `math-boxes 1`, the format and its version, the size and
the baseline of the formula, one line for each node in reading order, with its
index, its parent's index, its kind, its origin, its script level and style,
its position, its width and the reach of its ink, and then one line for each
thing that is drawn and for each part of an assembled sign, every length in
1/64 pixel. A work-count golden is UTF-8 text: two `#` comment lines (naming
the golden and noting that `store_layouts_bytes` applies to `call-probes`
builds) followed by seventeen `key=value` lines of unsigned integers, nine
incremental work deltas (`rects`, `commands`, `pixels`, `glyphs_filled`,
`glyphs_evicted`, `layout_visits`, `math_laid_out`, `text_shaped`,
`text_broken`) and eight end-of-measure store readings (entries and bytes of
`glyphs`, `layouts`, `history`, and `undo`). Names are lowercase letters,
digits and `-`, and one name has one file. A test refers to a golden by calling
the set's reference function (`matches_golden` for pixel and layout tree sets,
or `matches_count_golden` for a work-count set) with the name as a string
literal; the call draws the golden's scene and encodes it in memory, lays out
the golden's case or scene and writes its layout tree as text, or collects the
scenario's work counts as text, and compares the result with the file byte for
byte. Other reads of a golden's file are no references. These commands write
and verify the goldens:

```sh
cargo xtask golden
cargo xtask golden --verify
```

The first runs the ignored test `write_goldens` of each crate's registered
integration test (by default `tests/golden.rs`, passing `--features` when the
set declares features), which writes its files of the set's extensions, and
then writes `MANIFEST` from the files in `tests/golden/`; run without a change
to the drawing, layout or work-count code, it leaves every file as it was. It
removes the files matching the set's extensions before it runs the test, so the
file of a golden whose scene or case is gone goes too, and it fails when the
test writes no golden, and writes no `MANIFEST` when the directory holds
another file or two files of one name. When it fails, `MANIFEST` is as it was,
the files it removed stay removed and those that the test wrote stay written,
until it runs again without failing or
`git checkout -- <crate>/tests/golden` restores them. Add a new golden's
file with `git add`. The second runs the ignored test `redraw_goldens` (with
the same `--test` and `--features`), which writes the goldens again into
`target/golden/<package>/` of the workspace, and prints for each golden the new
digest and the digest in `MANIFEST`. It fails when one differs and changes no
tracked file. Both leave out files whose names start with `.`, such as
`.DS_Store`. The ignored tests are run only through these commands.

The `goldens` step reads the tracked files of the golden directories and of
the crates with goldens, without running Cargo, and reports every problem it
finds, one per line as `<path>[:<line>]: <message>`, sorted by path and then
by line number:

- a golden whose file has another SHA-256 than `MANIFEST` lists;
- a golden of `MANIFEST` without a file, or that no test refers to;
- a file matching the set's extensions that `MANIFEST` does not list, a second
  file of one name, such as `<name>.tree` beside `<name>.px`, and any other
  file in a golden directory but `MANIFEST` (including `.count` in a pixel or
  layout tree set, or `.px`/`.tree` in a work-count set);
- a line of `MANIFEST` that is not a digest of 64 lowercase hexadecimal
  digits, two spaces and a name, a name listed twice and lines out of order;
- a call of the set's reference function (`matches_golden` or
  `matches_count_golden`) with a name that `MANIFEST` does not list, and a call
  in the set's integration test file outside its top-level tests or inside
  `write_goldens` or `redraw_goldens`;
- a crate with goldens whose registered integration test file lacks the ignored
  tests `write_goldens` and `redraw_goldens`, ignores another top-level test,
  or has a disallowed `cfg` or `cfg_attr` attribute on itself or on a top-level
  function or module, since only its top-level tests compare goldens: a set
  without features allows none, so that its tests run on every target, and a
  set with features allows only one crate-level `#![cfg(...)]`, either
  `feature = "..."` or `all(...)` of exactly those features;
- a directory `tests/golden` of a crate that `cargo xtask golden` does not
  write;
- a golden, or all goldens together, with more bytes than [the time
  budget](#the-time-budget) allows.

It finds the calls of the set's reference function in the tokens of the crate's
Rust files, so calls in comments and string literals do not count, nor do calls
whose first argument is not a string literal, nor calls to another set's
reference function. A golden directory without `MANIFEST` lists no goldens. The
step does not check that a test returns or checks the result of each call, nor
that no `cfg` or `cfg_attr` hides statements inside a top-level test body or
top-level items other than functions and modules (such as a `use` binding the
reference function), nor that the crate's manifest runs the registered test
file, which `autotests = false` without a `[[test]]` table for it would turn
off; review covers these. In CI, the goldens step compares every file with
`MANIFEST` and the test step every drawing, layout tree and set of work counts
with its file, byte for byte, so the digests of what CI produces are those of
`MANIFEST`. A change to a golden is a change of its file that
`cargo xtask golden` writes, which review reads beside the change of code that
caused it; for a layout tree or work-count golden the difference is readable
line by line. `.gitattributes` keeps every checkout from converting the files
of the goldens (`.px` as `binary`, `.tree` and `.count` as `-text -merge`) and
Git from merging them as text, which a test of xtask checks with
`git check-attr`.

### The font assets

`kosmo-text` bundles the [fonts](docs/architecture.md#fonts) of the
framework in its asset directory `framework/text/assets/fonts/`, each in a
directory of its own, such as `firasans/`, beside its original license file,
stored as `OFL.txt`, with the asset manifest `MANIFEST.toml`. The manifest
alone says which fonts these are. It has one `[[font]]` table for each font,
sorted by `file`, with these fields, its paths relative to the asset
directory:

- `file`, the path of the font, `bytes`, its size in bytes, and `sha256`, its
  SHA-256 digest in 64 lowercase hexadecimal digits;
- `source`, the repository, commit and path or the address of the release
  file from which it was copied, and `upstream`, the commit of the font's own
  repository that the file was built from;
- `version`, the version of the font, and `role`, what kosmo uses it for;
- `license`, which is `OFL-1.1`, `license-file`, the path of its license
  file `OFL.txt`, in the directory of the font, `license-sha256`, the
  SHA-256 digest of the license file, and `license-source`, the repository,
  commit and path from which it was copied, where it may have another name;
- `reserved-names`, the font names that the copyright notice at the start of
  the license file reserves, an empty list when it reserves none. A reserved
  name may not be used by a changed version of the font.

The fonts and their license files are copied byte for byte from `source` and
`license-source` and never subset, instanced or changed in any other way, and
`.gitattributes` marks them binary, so no checkout converts them and their
digests stay the same. Neither a CJK font nor a font with a license other
than OFL-1.1 is bundled. Adding, removing or replacing a font, with another
version of the same font among the replacements, changes the fonts that the
architecture fixes and is a design change. Because the crate
tracks font files, the deps step requires its license to be
`MIT AND OFL-1.1`, as [the fetch and deps steps](#the-fetch-and-deps-steps)
describes.

The `goldens` step reads the tracked files of the asset directory, without
running Cargo, takes the digests with the `sha2` package of `xtask`, and
reports every problem of the font assets with those of the goldens, a problem
of a font with the line of its `[[font]]` table:

- a manifest that is missing, is not a regular UTF-8 file or does not parse
  into the fields above, with the line where parsing failed; nothing else of
  the asset directory is checked then;
- a manifest that lists no font, a file listed twice and fonts out of order;
- a path that is not relative to the asset directory, a `file` that is not a
  font in a directory of the asset directory, a digest that is not
  64 lowercase hexadecimal digits, a license other than `OFL-1.1`, a license
  file that is not another file in the directory of its font or is not named
  `OFL.txt`, and an empty `source`, `upstream`, `version`, `role` or
  `license-source`;
- a file of the manifest that is not tracked or not a regular file, such as a
  missing license file, and a tracked file of the asset directory, other than
  the manifest, that the manifest does not list, so no font enters the
  directory unlisted;
- a license file without the title line of the license, a name of
  `reserved-names` that the copyright notice before that line does not
  reserve, and a name that it reserves and `reserved-names` leaves out. The
  reserved names are what a sentence of the notice says after the words
  "Reserved Font Name", unless "no" or "without" comes right before them,
  separated by commas, quotation marks and the word "and", without a colon
  or a full stop at their ends. A sentence that has no name there, or says
  more, is reported too, so a font with such a notice needs a change of this
  check;
- a file whose SHA-256 digest differs from the manifest, with both digests,
  and a font whose size differs from `bytes`;
- a tracked font file, a `.ttf`, `.otf`, `.ttc`, `.woff` or `.woff2` file in
  any letter case, outside the asset directory.

The step compares the files with the manifest: a font changed together with
its digest and size in the manifest passes it, and so does a license file
changed together with its digest. A font added together with its table in the
manifest passes it too. A test of `xtask` keeps the fonts of the manifest,
with their sizes, digests, sources, versions and reserved names and the
digests of their license files, as those of the upstream files, so such a
change also changes that test, and review compares it with the files of
`source` and `license-source`. The step does not read the fonts
themselves, neither their tables nor the characters that they cover; a test
of `kosmo-text` checks the characters, as [the coverage of the interface
strings](docs/features/framework/text.md#the-coverage-of-the-interface-strings)
describes. The step recognizes a font outside the asset directory only by
the extensions above, so a font under another extension, such as `.otc` or
`.bin`, or one embedded in another file is not reported; review covers
these.

`kosmo-text` is not published yet. Its asset directory lies inside the
crate's directory, so a published package would carry the fonts, their
license files and the manifest; before the crate is published for the first
time, `cargo package --list` shows that they are in the package.

### Trusted-presentation assets and `cargo xtask trusted-assets`

`kosmo-server` embeds 27 pre-generated pure-MIT `Rgba8Premul` `.px` bitmaps
from `display/server/assets/trusted/` alongside `MANIFEST.toml` and a copy of
the repository MIT `LICENSE` (zero `build.rs`, zero text or rendering crates in
`display/`, enforced by `xtask/src/layout/`). Eighteen bitmaps (the `16x24`
background strip tile and 17 `8x12` glyphs) are drawn directly by `xtask`; nine
static interface labels are rasterized offline by
`framework/text/tests/trusted_assets.rs` behind the default-off `kosmo-text`
feature `trusted-asset-gen` (keeping ordinary `framework/` clippy and test
passes unaffected). Regenerate or verify all 27 bitmaps and `MANIFEST.toml`
with:

```sh
cargo xtask trusted-assets
cargo xtask trusted-assets --verify
```

The `goldens` step of `cargo xtask check` checks every tracked file in
`display/server/assets/trusted/` against `MANIFEST.toml` (byte lengths,
SHA-256 digests, `LICENSE` identity, and zero unmanifested files). In addition,
the `layout` step rejects any `display/` dependency on `kosmo-text`,
`kosmo-render`, `parley`, `skrifa`, or `vello_cpu`, and ensures only
`kosmo-server` declares `test-capture` and neither `default` features nor any
other crate enables `test-capture`.

### The fetch and deps steps

The `fetch` step downloads the packages that each workspace of the check needs:
the tool workspace `xtask` and each product workspace with crates in
`layout.toml`, in this order, for each target platform in the workspace's
`targets`. For each workspace and target it runs

```sh
cargo fetch --locked --manifest-path <workspace>/Cargo.toml --target <target>
```

It runs every command, also after one fails, and reports each failure with
Cargo's message.

The `deps` step runs, for the same workspaces and targets,

```sh
CARGO_NET_OFFLINE=true cargo metadata --locked --offline --all-features \
    --filter-platform <target> --format-version 1 \
    --manifest-path <workspace>/Cargo.toml
```

and takes the union of the resolutions of a workspace's targets by package id.
Normal, build and dev dependencies all count, optional dependencies of members
count as if their features were on, and a package that only other platforms
use, such as a dependency under `cfg(windows)`, is not part of the union
although `Cargo.lock` records it. On the union of each workspace it checks:

- sources: every package is a member of the workspace, a crate of
  `layout.toml` reached through a `path` dependency from a product workspace,
  or a package whose source is exactly crates.io,
  `registry+https://github.com/rust-lang/crates.io-index`, which Cargo reports
  for crates.io with the sparse protocol too. The directions below decide, edge
  by edge, whether a crate of the table may be reached: a crate of another
  workspace that is not an export crate may be reached through an export crate
  of its own workspace, such as a facade that re-exports it, but no crate of
  the workspace being checked may depend on it directly. Git packages, packages
  of other registries, `path` packages that are not crates of the table, inside
  or outside the repository, and any crate of the table in the tool workspace
  `xtask` fail, and are not checked further. No package is named `krepi` or
  starts with `krepi-` or `krepi_`. Every crates.io package has a checksum in
  the workspace's `Cargo.lock`;
- exact requirements: every dependency of a member on a crates.io package, in
  any dependency table, has the requirement `=x.y.z`, with an optional
  pre-release or build suffix, as `cargo metadata` reports it (`"0.13"` in a
  manifest is reported as `^0.13`);
- directions: every resolved edge between crates of the table, for each
  target, follows the directions that the layout step checks on the declared
  edges, and the resolved graph, dev-dependencies included, has no cycle;
- allow entries: the direct dependencies of each crate of the table on
  crates.io packages are exactly its `external` entries in `layout.toml`,
  matched by package, kind and target condition and compared in requirement,
  whether the dependency is optional, default features, the features that the
  declaration turns on and the resolved features of the package. The tool
  workspace `xtask` has no allow entries; its allowlist alone lists its
  packages;
- allowlists: the crates.io packages of the union are exactly the entries of
  the workspace's allowlist, the file that its `lock-allowlist` names, with the
  fields below. A package that the workspace resolves in several versions,
  over all its targets together, has a `duplicate` reason on the entry of each
  version, and only such a package has one;
- licenses: every member has the license of a kosmo crate, compared as
  written: `MIT`, or `MIT AND OFL-1.1` when the crate has font assets, that is,
  when a `.ttf`, `.otf`, `.ttc`, `.woff` or `.woff2` file, in any letter case,
  is tracked in its directory outside the directories of other packages. The
  license expression of every crates.io package is in the allowed set, or the
  workspace's allowlist has a license exception for it, as
  [licenses of dependencies](#licenses-of-dependencies) describes;
- build scripts: the build script of a crates.io package declares no `links`
  and has no build dependency that compiles native code, looks for or binds to
  system libraries or can download, unless the package's allowlist entry
  states the exception, as
  [build scripts of dependencies](#build-scripts-of-dependencies) describes.

The step reports every problem it finds, one per line as
`<path>[:<line>]: <message>`, sorted by path and then by line number; the line
is given for an allowlist whose tables do not have the fields below. When the
allow entries of a crate differ from what Cargo resolves, it also prints every
`external` entry that the crate should have, to replace all its entries in
`layout.toml`, or says that they all go. When an allowlist differs, it prints
the entries to add, each replacing the entry with the same name and version if
there is one, and the entries to remove. The printed entries keep the reasons
of the entries they replace; the other entries and the license exceptions stay
as they are. A workspace for which `cargo metadata` fails is reported with
Cargo's message, indented on the lines that follow, and not checked further. An
allowlist that is missing or cannot be read is reported, and neither its
entries nor the licenses and build scripts of the workspace's crates.io
packages, whose exceptions it holds, are checked.

It also reports, without failing, these facts of the receipt: `drift`, the
crates.io packages whose versions differ between the workspaces, `xtask`
included, or `none`; and for each workspace `<workspace>_members`, the number
of its members, `<workspace>_exports`, of its export crates in the table,
`<workspace>_crates_io`, of its crates.io packages, and
`<workspace>_internal_edges`, of the distinct edges between crates of the
repository, counted once per kind.

An allow entry is a `[[crates.<name>.external]]` table in `layout.toml`. For
example, the crate `kosmo-render` has this entry for `libm`:

```toml
[[crates.kosmo-render.external]]
name = "libm"
version = "=0.2.16"
default-features = false
features = []
resolved-features = ["arch", "default"]
```

Its fields are the package `name`; the requirement `version`; `kind`,
`"build"` or `"dev"`, left out for a normal dependency; `target`, the
condition of a `[target.<condition>.*]` table, left out otherwise;
`optional = true` for an optional dependency, left out otherwise;
`default-features`; `features`, the features that the declaration turns on
after inheritance from the workspace root; and `resolved-features`, the
features of the package after resolution, for all targets of the workspace
together. Both lists are sorted.

An allowlist has one `[[package]]` table for each package, for example:

```toml
[[package]]
name = "serde"
version = "1.0.230"
source = "crates.io"
license = "MIT OR Apache-2.0"
build-script = true
features = ["alloc", "derive", "serde_derive"]
crates = ["xtask"]
```

Its fields are `name`; `version`, as `Cargo.lock` records it, build metadata
included; `source`, always `crates.io`; `license`, the license expression of
the package's manifest as written, left out when it has none; `build-script`,
whether it has a build script; `proc-macro = true` for a procedural-macro
library, left out otherwise; `links`, the value of `links` in its manifest,
which usually names the native library that its build script links, left out
when it declares none; `features`, its resolved features for all targets
together, which an allow entry calls `resolved-features` (its `features` are
those that the declaration turns on); `crates`, the crates of this repository
whose crates.io dependencies bring the package in: each member, or crate of
`layout.toml` reached through a `path` dependency, from which a chain of
crates.io packages alone leads to it; and `duplicate`, why the workspace
resolves several versions of the package. Both lists are sorted. Three more
fields state the exceptions of a build script with their reasons:
`links-exception`, `native-code-exception` and `download-exception`. A
workspace without crates.io packages has an allowlist without entries. The
license exceptions of the workspace follow the entries.

#### Licenses of dependencies

The license expression of a crates.io package, its `license` as
`cargo metadata` reports it, is parsed in the strict mode of the `spdx` crate
at the version that `xtask/Cargo.toml` pins, 0.13.6, with the SPDX License List
3.29.0 that it carries; the check has no parser of its own. The allowed set is
`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib` and
`Unicode-3.0`.

- In the allowed set: a term is in the set when it is one of these
  identifiers, without `+` and without `WITH`. `A OR B` is in the set when one
  of its operands is, and `A AND B` when both are. Parentheses group; without
  them, `+` binds tighter than `WITH`, `WITH` than `AND`, and `AND` than `OR`,
  so `A OR B AND C` reads as `A OR (B AND C)`. `and`, `or` and `with` in lower
  case are the same operators. So `MIT OR Apache-2.0`,
  `(MIT OR Apache-2.0) AND Unicode-3.0`, `Apache-2.0 OR GPL-3.0-only` and
  `Apache-2.0 WITH LLVM-exception OR MIT` are in the set.
- Valid, but outside the set: every other identifier of the list, a term with
  `WITH` or `+`, such as `Apache-2.0 WITH LLVM-exception` or `Apache-2.0+`, and
  `LicenseRef-`, `DocumentRef-` and `AdditionRef-` terms.
- Not valid: identifiers in another letter case or spelling, such as `mit` or
  `Apache 2.0`; deprecated identifiers, such as `GPL-2.0`; operators in mixed
  case, such as `Or`; and the legacy form of crates.io with `/`, such as
  `MIT/Apache-2.0`.

A package whose expression is outside the set or not valid, or that has none
(only a `license-file`, or neither), needs a license exception in the allowlist
of each workspace that resolves it, for example:

```toml
[[license-exception]]
name = "arraydeque"
version = "0.5.1"
license = "MIT/Apache-2.0"
reading = "MIT OR Apache-2.0"
reason = "The legacy form of crates.io for a choice of licenses, in which `/` reads as OR."
```

Its fields are `name` and `version`, as in the package's entry; `license`, the
expression as written, left out for a package without one; `reading`, how the
workspace reads the license, as an expression in the allowed set; and `reason`.
The legacy form, an expression that is not valid as written but is once each
`/` reads as `OR`, has a reading when that expression is in the allowed set,
and the reading is that expression, with each `/` written as ` OR `. The two
are compared after parsing: the letter case of the operators does not matter,
nor do parentheses that leave the grouping as it is. Any other exception may
leave the reading out. The step fails when an exception has no reason, records
another expression than the package declares or has a reading that breaks these
rules, when its package is not resolved for the workspace's targets, and when
the package's expression is in the set. An exception holds for one version of
one package in one workspace.

#### Build scripts of dependencies

For each crates.io package with a build script, the step reads two things from
`cargo metadata`: its `links`, and the packages that its build dependencies
bring in, through every kind of dependency of those packages, for the
workspace's targets. It fails when:

- the package declares `links`, which usually names the native library that its
  build script links; a package that declares it for another reason needs the
  exception too;
- they include `cc`, `cmake`, `cxx-build` or `autotools`, which compile C or
  C++, `nasm-rs`, which assembles native code, `bindgen`, which generates
  bindings to C headers, or `pkg-config`, `vcpkg` or `system-deps`, which look
  for system libraries;
- they include `reqwest`, `ureq`, `curl`, `attohttpc`, `minreq`, `http_req`,
  `hyper`, `isahc` or `git2`, with which a build script can download at build
  time.

Each failure names the build dependency, and the chain of packages that leads
to it. The package's allowlist entry may state an exception to each of the
three, with its reason, in `links-exception`, `native-code-exception` or
`download-exception`. An exception without a reason fails, and so does an
exception that the package does not need. The step judges no other build
script; review reads them.

#### Limits of the fetch and deps steps

The fetch and deps steps have limits:

- They see what Cargo resolves for the targets in `layout.toml`. A package
  that only other platforms use is neither listed nor checked. Build
  dependencies and procedural macros run on the host, but they are resolved
  for the listed targets, `aarch64-unknown-linux-gnu`, the host of CI, and
  `aarch64-apple-darwin`; build dependencies that only another host, such as
  an x86-64 one, uses are not seen.
- The fetch step downloads the packages for the listed targets only, and the
  later Cargo commands run offline. On a host that is not one of them, such as
  an x86-64 or a Windows one, `clippy` and `test` fail when they need a package
  that only that host uses, such as one under `cfg(windows)`; run
  `cargo fetch --locked --manifest-path <workspace>/Cargo.toml` once, without
  `--target`, before the check.
- `cargo metadata` runs with `--all-features`, so every feature of every
  member is on: the resolution has every optional dependency of a member, and
  the resolved features include those that only features off by default turn
  on. Resolved features are those that Cargo's resolver gives a package for
  all its dependents in the resolution together, dev-dependencies included,
  so they can be more than a normal build turns on. The resolution also has
  an optional dependency of a crates.io package that only a weak dependency
  feature of the package names, such as `glifo?/libm` in the `libm` feature
  of vello_cpu, although no feature turns the dependency on: the allowlist
  lists it and the packages that only it brings in, the features that they
  turn on count in the resolved features of the packages they depend on,
  and the build compiles none of those packages. A feature that the
  resolved features list only because of such a package, as they list
  `autohint_shaping` of skrifa only because of glifo, changes neither them
  nor the allowlist when a build turns it on, so these steps see such a
  build only through the declaration that turns it on. In the product
  workspaces only a declaration, which an allow entry compares, can turn it
  on: the layout step lets no feature of a member name a feature of an
  external dependency, and the commands of the check turn on features of
  crates of the repository alone. Review reads
  `cargo tree -e features --all-features --workspace -i <package>` with
  `--target` set to each target, only as a cross-check; the tree without
  `-i` does not show a feature that only a feature of a member turns on.
- Cargo compares a package with the checksum in `Cargo.lock` only when it
  downloads it. It does not compare again the sources that it unpacked
  into a local `CARGO_HOME` or the `.crate` files that it keeps there, so a
  changed cache changes a local build without failing a step. CI starts
  from an empty `CARGO_HOME`, and a local comparison of golden digests
  uses a fresh one.
- `cargo xtask` downloads and builds xtask before any step runs, outside the
  fetch step, so the build scripts and procedural macros of xtask's own
  dependencies run before the check reads `xtask/allowlist.toml` and checks
  their licenses and build scripts.
- The license rules read only the `license` of each package, not its license
  files. The build-script rules read only `links` and the names of the build
  dependencies: a build script that runs a compiler or a download tool itself,
  opens a network connection, prints `cargo:rustc-link-lib` without `links`,
  or reads environment variables to use data from outside the repository is
  not found, nor is a package that does such work under a name the lists do
  not have. Procedural macros also run at build time; the allowlists mark
  them with `proc-macro = true`, but the step does not judge them. Review
  covers these.
- The build scripts of the four icu data packages of the framework read the
  environment variable `ICU4X_DATA_DIR`, and when it is set they compile the
  Unicode data of the directory it names instead of their own;
  `cargo xtask check` and `cargo xtask golden` fail first when it is set, as
  rule 8 of [golden images and determinism](#golden-images-and-determinism)
  states.
  This guard reads the environment of `cargo xtask`, which runs through
  `cargo run`, so an `[env]` table of the Cargo configuration that it reads,
  in a `config.toml` of the Cargo home or of a directory above the
  checkout, sets the variable for it too, and the guard refuses that as
  well. It does not see Cargo configuration that changes these packages
  without the variable in that environment, such as `build.rustflags` that
  set their `cfg` together with a compiler wrapper that gives the variable
  to the compiler alone. The build script of `libm` reads
  `ENSURE_NO_PANIC`, which marks its functions with the `no_panic`
  attribute of one of its development dependencies, so a build that uses
  `libm` as a dependency fails to compile when that build script runs with
  it set and never gives other output; the guard leaves it.
- The build-script rules cover crates.io packages. Which members may have a
  build script is set per crate in `layout.toml`, as the layout step checks,
  and their build dependencies are allow entries there; review reads what
  their build scripts do.
- The checks find dependencies that were added by mistake. They cannot stop a
  build script, a procedural macro or configuration outside the repository
  that hides a change on purpose.

### The determinism lints

Clippy's lints `disallowed_methods` and `disallowed_types`, with the lists of
the root `clippy.toml`, keep deterministic code to the rules of
[transcendental functions](docs/architecture.md#transcendental-functions)
and [hash containers](docs/architecture.md#determinism-rules). Each product
workspace denies both in `[workspace.lints.clippy]`, so the `clippy` step
fails on a call of a listed method or function and on a use of a listed
type in any crate of `display/`, `framework/` and `desktop/`, tests
included; in `xtask`, which reads the same file, the lints keep their
default level, warn, which `-D warnings` of the step makes an error.
Clippy reports by the path that the compiler resolves: a method call such
as `x.sin()`, a path call such as `f32::sin(x)` or `<f32>::sin(x)`, a
function as a value such as `f32::sin`, and a type through any re-export,
such as `std::collections::hash_map::HashMap`; a method of the same name of
another type is not reported. The lists are:

- methods of `f32` and `f64`, in `std` and in `core` outside its unstable
  module `math`, whose documentation has an "Unspecified precision"
  section, calls its result non-deterministic or refers to algebraic
  operators: in toolchain 1.99.0 the 41 methods of each type that the
  [transcendental functions](docs/architecture.md#transcendental-functions)
  list, among them the unstable `gamma`, `ln_gamma`, `erf` and `erfc`;
- every function that `libm` 0.2.16 exports, 124 of them;
- the types `std::collections::HashMap`, `std::collections::HashSet`,
  `std::hash::RandomState` and `libm::Libm`, through which the functions
  of `libm` can be called too.

The layout table marks the crates of the deterministic path
`deterministic`, and in their Rust files the layout step allows no
attribute that lowers either lint, except one in the wrapper module
`det_math` of `kosmo-render`, the one place that calls `libm`, as
[the layout step](#the-layout-step) describes. A crate off the
deterministic path may allow them with a reason.

The methods and functions are generated, in this order, by this command,
run from the repository root with the `rust-src` component of the pinned
toolchain (`rustup component add rust-src`) and with `libm` 0.2.16 in
Cargo's registry, which the fetch step downloads:

```sh
library="$(rustc --print sysroot)/lib/rustlib/src/rust/library"
for type in f32 f64; do
    awk -v type="$type" '
        /^pub mod math / { exit }
        /^ *\/\/\// { if (!doc) text = ""; doc = 1; text = text $0 "\n"; next }
        { doc = 0 }
        /^ *pub (const )?fn / {
            if (text ~ /# Unspecified precision/) why = "its precision is unspecified and differs between hosts; deterministic code calls det_math in kosmo-render"
            else if (text ~ /algebraic-operators/) why = "its result is not deterministic; deterministic code uses the basic operations"
            else if (text ~ /non-deterministic/) why = "it may return either of two inputs that compare equal, such as +0.0 and -0.0; deterministic code compares explicitly"
            else why = ""
            if (why != "") {
                match($0, /fn [a-z0-9_]+/)
                printf "    { path = \"%s::%s\", reason = \"%s\" },\n", type, substr($0, RSTART + 3, RLENGTH - 3), why
            }
        }
        /^ *pub (const )?fn / || /^ *$/ || /^ *}/ { text = "" }
    ' "$library/std/src/num/$type.rs" "$library/core/src/num/$type.rs"
done
set -- "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/libm-0.2.16/src/math/mod.rs
sed -n 's/^pub use self::[a-z0-9_]*::{*\([a-z0-9_, ]*\)}*;$/\1/p' "$1" | tr ',' '\n' | tr -d ' ' |
    awk '{ printf "    { path = \"libm::%s\", reason = \"deterministic code calls libm only through det_math in kosmo-render\" },\n", $0 }'
```

Its output, one entry per line, replaces the entries of `disallowed-methods`
in `clippy.toml`; the four types are written by hand. A pull request that
upgrades the toolchain or `libm` runs the command again and states the
versions in the comment above the list. The tests of the lints are in
`xtask/src/layout/lints/fixture.rs`: they write a crate that denies both
lints into `xtask/target/`, which Git ignores, and run the pinned Clippy on
it with the root `clippy.toml`, offline. A method call, a path call and a
function pointer of methods with unspecified precision, `algebraic_add`,
`f32::max`, `libm::sinf` outside a module that expects the lint and
`std::collections::HashMap`, also through a re-export, are each reported
once, the method `sin` of a type of the crate is not, and every entry of
the lists is reported where the crate names it, except the four unstable
methods, which stable code cannot name. Another test checks that the lists
hold exactly the 41 methods of `f32` and of `f64` and the 124 functions of
libm, so that a regenerated list that drops an entry fails.

The lints have limits:

- Clippy reads the nearest `clippy.toml` at or above a crate's directory,
  or the directory that `CLIPPY_CONF_DIR` names; configuration outside the
  repository can make it read another file, and review covers that.
- Clippy warns about an entry whose crate resolves but whose item does
  not, and `-D warnings` makes that an error. It ignores without a warning
  an entry whose crate does not resolve, such as the functions of `libm`
  in a crate that does not reach it, and a method that `f32` or `f64` does
  not have, among them their methods of `std` in a `no_std` crate, whose
  code cannot call them; the fixture names every entry, so an entry that
  names nothing fails its test.
- The command finds the methods by the words of their documentation; a
  method of a new toolchain that states an unspecified or
  non-deterministic result in other words is not found, so the pull
  request of the upgrade reads the new methods of `f32` and `f64`.
- Only `libm` among the math crates is listed. The methods of traits of
  dependencies that compute transcendental functions, such as the
  `FloatFuncs` trait of kurbo, which vello_cpu re-exports, and the hash
  containers of other crates, such as hashbrown, are not; a direct
  dependency on a crate such as core_maths or hashbrown needs an allow
  entry, which review judges.
- Clippy does not check the examples in documentation comments, which
  `cargo test` runs as doc tests, so a doc test that calls a listed method
  passes the `clippy` step; review covers them.
- The lints see kosmo's code only. Floating point inside dependencies is
  examined when a library is chosen, and the features of the raster
  library and the text stack are compared by the deps step, as the rules
  of [golden images and determinism](#golden-images-and-determinism) state.

## Dependencies

Crates of this repository depend on each other only through `path`
dependencies, in the directions that the
[source layout](docs/architecture.md#source-layout) allows, with the common
version written as `version = "=<the version of kosmo>"`. External
dependencies come only from crates.io, each with an exact version,
`version = "=x.y.z"`, and the workspace's `Cargo.lock` records its checksum.
In a product workspace, each is declared once in the
`[workspace.dependencies]` of its root, and members inherit it with
`workspace = true`; the tool workspace `xtask` declares them in its own
manifest. Git dependencies, other registries, `path` dependencies outside the
repository, `[patch]` and `[replace]` sections and krepi's crates are never
used. kalyx 0.2.0 comes from crates.io too, and only the kalyx adapter crate
`kosmo-math-kalyx` declares it, as the layout step checks. A change that moves
kosmo to another kalyx version also replaces the copy of kalyx's answer
vectors that
[`framework/math-kalyx/tests/data/README.md`](framework/math-kalyx/tests/data/README.md)
describes; no step of the check compares the copy byte for byte with the
package. Before it changes the version, it freezes a corpus of what the old
version makes of its inputs, and afterwards it lists every output that
changed, both as the same page describes: the test `replay` of
`kosmo-math-kalyx` fails for a change that is not listed.

The layout step checks how the manifests declare dependencies, and the deps
step checks what Cargo resolves from them: the sources, the exact requirements,
the allowed packages of each crate and workspace, and their licenses and build
scripts, as [the fetch and deps steps](#the-fetch-and-deps-steps) describes. A
change that adds, removes or updates an external dependency updates the allow
entries of the crate in `layout.toml` and the allowlist of the workspace,
with the license and build-script exceptions that the new packages need, in
the same commit; the deps step prints the entries to add, replace or remove.
When another workspace reaches the crate through an export crate, as
`desktop/` reaches the crates that the facade `kosmo-sdk` re-exports, the
same commit also updates the allowlist and the `Cargo.lock` of that
workspace. The lock file of `desktop/`, whose crates.io packages are
packages of `framework/` too, is made from that of `framework/`: copy
`framework/Cargo.lock` to `desktop/Cargo.lock` and run
`cargo metadata --offline --format-version 1 --manifest-path desktop/Cargo.toml`
once without `--locked`, so that Cargo removes the packages that
`desktop/` does not resolve and adds its own crates, and chooses no new
version; starting from the old lock file of `desktop/` lets Cargo choose,
for each package that it adds, the newest version in its cache, which
can differ from the one of `framework/`.

Security advisories are checked by hand before each version is tagged,
pre-release versions such as `0.1.0-dev.1` included: a maintainer checks the
crates.io packages in every `Cargo.lock` of the repository against the RustSec
advisory database and records, with the release decision, the commit of the
advisory database that was used.

With the framework's raster library and text stack, the allowlists of the
product workspaces together list more than about 20 distinct packages, each
name and version counted once however many allowlists list it, the packages
of the tool workspace `xtask` not counted, so a weekly job checks them too:
the job `security advisories` of `.github/workflows/advisories.yml`. It runs
for `main` only, on a GitHub-hosted `ubuntu-24.04-arm` runner, every Monday
at 09:41 UTC and when a maintainer starts it by hand, with read access to the
contents of the repository and without secrets. It installs the toolchain of
`rust-toolchain.toml` and then cargo-audit 0.23.0 with
`cargo install --locked --no-default-features`, which leaves out the
default feature `binary-scanning` that only audits compiled programs, and
prints the version of cargo-audit. It then runs
`cargo audit --file <workspace>/Cargo.lock` for `display/`, `framework/`,
`desktop/` and `xtask/` in turn. Each run fetches the RustSec advisory
database into `advisory-db` in the Cargo home, and the job prints the commit
of the database after each run. A vulnerability advisory for a package of
any of the four lock files fails the job, once all four have been audited.
An audit that fails for another reason, such as an advisory database that
cannot be fetched, fails the job in the same way; its log shows which.
Versions that crates.io has yanked and informational advisories, such as a
package that is no longer maintained, are reported as warnings and do not
fail it. The job is not required for merging, and it changes neither the
`cargo xtask check` job nor the branch rules of `main`; the check by hand
before each tag stays. GitHub disables a scheduled workflow of a public
repository after 60 days without activity in the repository; the workflow
then runs neither on its schedule nor by hand until a maintainer enables it
again.

The job has a limit: `cargo install --locked` compiles cargo-audit from the
`Cargo.lock` of the cargo-audit package, which lists 363 packages for every
platform and feature, and the job builds those that its target and features
select. No allowlist covers that lock file: the fetch and deps steps never
read it, so they check neither the sources nor the licenses nor the build
scripts of its packages, even of those whose name and version an allowlist
also lists, and their build scripts and procedural macros run on the runner
of this job. They run only there: nothing that the job builds enters a
build of kosmo.

## Commit messages

Commit messages use English Conventional Commits with a header of at most 72
characters, for example `docs(scope): describe the graph view`. The accepted
types are `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`,
`ci`, `chore` and `revert`. Headers that start with `Merge `, `Revert `,
`fixup! ` or `squash! ` are accepted as they are. The `commits` step of the
check applies the same rules to the commits of a branch. Do not bypass the hook
or change global Git configuration.

## Documentation

Documentation and code comments are English and written for a person who uses
or builds on kosmo. A document states what a feature does, how to use it, its
limits, and commands that actually run. Nothing is described as working before
it does.

Mathematics in Markdown is written in LaTeX. Inline formulas are written as
`$...$` on one line, without a backslash followed by ASCII punctuation and
without any of `* | < > & ~`; display formulas go in a fenced block with the
info string `math`, never inside a list item, and `$$` is not used. Commands,
program input and output, identifiers, file paths and option values keep code
formatting. Rust doc comments use plain text, because rustdoc does not render
LaTeX.

[Scope](docs/scope.md) describes the complete target scope of kosmo, one row
per capability, with its status. A change that delivers a feature document,
at `docs/features/<area>/<feature>.md` with its interface, examples,
limitations and tests, sets the status of the matching row in the scope to
`partial` and links the document from that row. A row can link several
feature documents; it becomes `implemented` only when the whole capability
works and is tested as its feature documents describe.

Plans and their records belong to the project's coordination records, kept
outside this repository:
milestone and task numbers, proposal and decision numbers, capability and
interface codes, stage codes, agent narratives, review histories and evidence
ledgers. No document or code comment here uses them. A document states the
technical content:

- an item that does not exist yet is named by the module or file that will hold
  it and marked planned;
- a limit that waits for other work states the condition that lifts it;
- a decision is stated as the rule it made and where the rule applies.

## Tests

Unit tests live in `#[cfg(test)]` modules next to the code they test.
Integration tests of a crate live in that crate's `tests/` directory. The
integration tests of the framework as a whole will live in the unpublished
integration-test crates of `framework/` (layer F4), and the conformance tests
of the display protocol and the display server in the unpublished conformance
crates of `display/` (layer D4). Fixtures stay in the repository. Raw output
belongs under the ignored `artifacts/` or `target/`.

Test editing, layout, commands and focus, the filtering of stale results, and
interface regressions. Test the display protocol and the platform interface
against their conformance suites, rendering against golden images, and
interaction with the shell. Test errors, cancellation and resource limits
beside the successful paths.

Fuzz tests and bounded exhaustive tests (including the fixed-seed protocol
fuzz tests in `display/proto/tests/fuzz_zero_alloc.rs`, the protocol
conformance suite in `kosmo-proto-conformance`, and the server inbound fuzz
constants `FUZZ_INBOUND_RANDOM` and `FUZZ_INBOUND_MUTATED` in
`display/server/tests/d3_inbound_fuzz.rs`) take their number of cases
from named constants, so that a count can be read and changed in one place;
[the time budget](#the-time-budget) states when one may be lowered.

A host run does not replace tests on the device: system-call isolation,
device drivers, memory limits and power loss are tested on krepi. Integration
tests that run on a host with the kalyx release pinned from crates.io belong
to kosmo; joint tests that connect kosmo to krepi's services or to the device
belong to krepi, and the results on the device come from krepi's tests.

Tests produce observations; they do not admit a release. The release decision
is recorded separately in the coordination records. Creating a tag or
publishing is a
separate authorized action.

### Golden images and determinism

Rendering is tested against pixel goldens, layout against layout tree goldens,
and deterministic work counts against work-count goldens, and code on the
deterministic path keeps to these rules, each following the paragraph of the
architecture that it links:

1. Deterministic code calls transcendental functions only through
   `det_math` in `kosmo-render`, which calls `libm` 0.2.16, uses otherwise
   only the basic floating-point operations, `sqrt`, `mul_add` and the
   operations whose result is fully determined, and never calls a method of
   unspecified precision, an `algebraic_*` method or a floating-point `min`,
   `max` or `clamp`, as [the determinism lints](#the-determinism-lints) check
   ([transcendental functions](docs/architecture.md#transcendental-functions)).
2. The raster library and the text stack are built without `std` and with
   the same `libm`, and the deps step compares their resolved features with
   the allow entries and the allowlists, which detects a change such as
   `std` turned on but passes once the entries are rewritten as the step
   prints them, so review rejects `std`, threading features and parley's
   `system` in such a change
   ([transcendental functions](docs/architecture.md#transcendental-functions)).
3. The SIMD level of the pixel and text paths depends only on the
   compilation target and is given to the raster library explicitly, and
   builds add neither `-C target-cpu` nor `-C target-feature`
   ([SIMD and code generation](docs/architecture.md#determinism-rules)).
4. Deterministic code uses ordered containers and never `HashMap`,
   `HashSet` or `RandomState` of the standard library, also through
   re-exports, as the determinism lints check, and the hash containers
   inside dependencies are covered by comparing golden digests across
   separate processes ([hash containers](docs/architecture.md#determinism-rules)).
5. The deterministic path starts no threads, the threading features of the
   libraries stay off, and no package of the rayon or crossbeam families is
   allowed ([threads](docs/architecture.md#determinism-rules)).
6. Colors are 8-bit sRGB-encoded constants without color management, which
   the raster library composites with its `u8_pipeline`, and RGB565 is
   produced only by the conversion function of `kosmo-types` when a buffer is
   submitted, without dithering
   ([color](docs/architecture.md#determinism-rules)).
7. Fonts come only from the asset directory of `kosmo-text` through
   `ResourceProvider`, with system font discovery off: the shell of
   `kosmo-ui` fetches the three fonts by their files `SANS_FILE`, `MONO_FILE`
   and `MATH_FILE` before its first round, and tests that run it give the
   headless backend the files of the asset directory with `include_bytes!`;
   the font set of `kosmo-text` registers only the bytes of these fonts, in
   a collection without system fonts, and parley's default features, which
   would turn on its system font back end `system`, stay off; the deps step
   compares them as rule 2 states
   ([font sources](docs/architecture.md#determinism-rules)).
8. Output depends only on input: nothing reads the locale or environment
   variables, options are constants, and records hold no wall-clock time
   ([environment](docs/architecture.md#determinism-rules)). When the
   environment variable `ICU4X_DATA_DIR` is set, the build scripts of the
   four icu data packages of the text stack, `icu_locale_fallback_data`,
   `icu_normalizer_data`, `icu_properties_data` and `icu_segmenter_data`,
   compile the Unicode data of the directory it names instead of their
   own, which changes line breaking and normalization and with them the
   goldens. So `cargo xtask check` and `cargo xtask golden`, with or
   without `--verify`, fail before they do anything else, without a
   receipt, when it is set in their environment to any value, and CI does
   not set it; [the limits of the fetch and deps
   steps](#limits-of-the-fetch-and-deps-steps) state what this guard does
   not see.
9. Layout trees, display lists and their serialization hold no NaN and no
   infinity ([finite values](docs/architecture.md#determinism-rules)).
10. Pixel goldens come only from the CPU rasterizer and are compared by the
    SHA-256 of the buffer description and the raw bytes, without image
    encoding, as [the goldens step](#the-goldens-step-and-cargo-xtask-golden)
    describes ([digests](docs/architecture.md#determinism-rules)).
11. The toolchain and the chosen libraries are pinned exactly, and each
    upgrade is a pull request of its own that updates the goldens by
    category with `cargo xtask golden` and, for the toolchain, generates the
    lists of the determinism lints again
    ([pinning](docs/architecture.md#determinism-rules)).
12. Pixel, layout tree and work-count goldens have zero tolerance, and the
    check on GitHub-hosted runners is authoritative: the digests that
    `cargo xtask golden --verify` prints on a local host, run with a fresh
    `CARGO_HOME` and reported with whether the volume of the checkout is
    case-sensitive, are compared with those of CI one by one, which are
    those of `MANIFEST`, as
    [the goldens step](#the-goldens-step-and-cargo-xtask-golden) states for
    CI, and a local digest that differs stops the work and goes to the
    maintainers, without taking CI's digest instead
    ([authority](docs/architecture.md#determinism-rules)).

### Call probes

A test of call relations checks that what it runs reaches a fixed list of
public entries. It does so with the call probes of `kosmo-testkit` (in
`framework/` and `desktop/`) and `kosmo-compositor` (in `display/`):
statements at the start of the entries that record their names when a test
build turns them on. kosmo uses no coverage tools, neither
`-C instrument-coverage` nor coverage packages.

- The feature: in `framework/`, a crate with probes has the feature
  `call-probes`, off by default, which turns on an optional dependency on
  `kosmo-testkit` and nothing else, as `call-probes = ["dep:kosmo-testkit"]`
  does in `kosmo-render`, `kosmo-text`, `kosmo-client`, `kosmo-math-model`,
  `kosmo-math-kalyx`, `kosmo-scratchpad`, and `kosmo-jobs`. In `kosmo-text` it
  also compiles the counts of shaping and line breaking of a font set,
  `FontSet::layout_counts`, which are numbers of one font set and no probes.
  Four turn on the `call-probes` of other crates as well: `kosmo-ui` turns on
  `kosmo-text/call-probes`, whose counts the shell gives; `kosmo-math-controls`
  turns on `kosmo-math-layout/call-probes` and `kosmo-ui/call-probes` to report
  laid-out math node counts into `MeasureContext::count_parts`; and, because a
  test checks entries of both, `kosmo-controls` turns on `kosmo-ui/call-probes`
  for the blinking caret in `tests/text_input.rs`, and `kosmo-backend-display`
  turns on `kosmo-client/call-probes` for a clipboard transfer in
  `tests/d3_headless_server.rs`.
  Only the command line turns it on, as
  `--features kosmo-ui/call-probes`: no dependency declaration of any
  manifest turns on the `call-probes` of a crate, dev-dependencies
  included, because Cargo's resolver also merges the features of
  dev-dependencies into ordinary test builds. Seven crates in `framework/`
  and `desktop/` have a feature `call-probes` of another kind. The one of
  `kosmo-testkit` turns on nothing and compiles the probes of the crate's
  own entries. The one of `kosmo-math-layout`, a crate without probes, turns on
  nothing either and compiles the counts of a layout, `MathBoxes::work` and
  `Fitted::laid_out` (summing all passes of `fit`).
  The one of `kosmo-backend-headless`, a crate without probes, turns on the
  `call-probes` of its dev-dependencies `kosmo-testkit` and `kosmo-ui` for
  its test of call relations. The one of the facade
  `kosmo-sdk`, which has no probes either, turns on the `call-probes` of
  the framework crates with probes and its optional dependency on
  `kosmo-testkit`, which it then re-exports, so that the tests of
  `desktop/`, which reach the framework only through the facade, can run
  event scripts, query accessibility trees and check call relations; its
  feature `test-hooks` turns on the test hooks of both
  `kosmo-backend-headless` and `kosmo-backend-display` for them. The one of
  the calculator `kosmo-calc`, a crate without probes, turns on the
  `call-probes` of the facade, and its `test-hooks` the facade's
  `test-hooks`, for its integration tests, which run event scripts, query
  the accessibility tree, and test call relations across both the headless
  and display server paths. The one of the graphical shell `kosmo-shell`
  turns on `kosmo-sdk/call-probes` (adding zero internal dependency edges)
  and compiles the 11 probes of the shell's own entries. The one of
  the `kosmo` binary crate, which has no probes of its own, forwards
  `kosmo-sdk/call-probes`, `kosmo-shell/call-probes`, and
  `kosmo-calc/call-probes`, and its `test-hooks` forwards
  `kosmo-sdk/test-hooks` and `kosmo-calc/test-hooks`, for its cross-process
  shell integration tests and desktop call-relation test. In `display/`,
  `kosmo-compositor` declares `call-probes = []`, `kosmo-server` forwards
  `call-probes = ["kosmo-compositor/call-probes"]`, and
  `kosmo-server-headless` forwards
  `call-probes = ["kosmo-server/call-probes"]`.
- The probe and the record: in `framework/`, a probe is the statement
  `kosmo_testkit::probe!("<crate>::<entry>")`, written `crate::probe!` in
  `kosmo-testkit`, under `#[cfg(feature = "call-probes")]` at the start of
  the entry. In `desktop/shell`, a probe is
  `kosmo_sdk::kosmo_testkit::probe!("kosmo-shell::<entry>")` under
  `#[cfg(feature = "call-probes")]` at the start of the entry. In
  `display/`, a probe is `crate::probe!("<crate>::<entry>")`
  in `kosmo-compositor` and `kosmo-server`, or
  `kosmo_server::probe!("<crate>::<entry>")` in `kosmo-server-headless`.
  Each probe adds the name to one record for the whole process, which
  holds each name once, in the order of the names. `probes::check` takes
  the entries that a test covers and returns `Ok` when the record holds
  all of them, or else `Missing` with the entries that no probe recorded,
  in the order the test listed them; `probes::recorded` returns the
  record. Across process boundaries, the step-mode `kosmo-server-headless`
  binary exposes the read-only control command `CMD_GET_PROBES = 7`, which
  returns the server's sorted `probes::recorded()` list (or an empty list
  when built without `call-probes`).
- One test per binary: the record holds the calls of every test of a test
  binary, so a test of call relations is the only test in its file under
  `tests/`, and the file compiles empty without the features that it
  needs, as `tests/call_relations.rs` of `kosmo-backend-headless`,
  `tests/call_relations.rs`, `tests/display_call_relations.rs`, and
  `tests/reconnect_call_relations.rs` of `kosmo-calc`, and
  `tests/desktop_call_relations.rs`, `tests/menus_dialogs_call_relations.rs`,
  `tests/palette_call_relations.rs`, `tests/logical_outputs_call_relations.rs`,
  `tests/clipboard_call_relations.rs`, `tests/result_call_relations.rs`,
  `tests/two_dimensional_input_call_relations.rs`,
  `tests/history_call_relations.rs`, and `tests/insert_call_relations.rs` of
  `kosmo` do with
  `#![cfg(all(feature = "test-hooks", feature = "call-probes"))]`; review
  checks this, the check does not.
- Work counters: the feature of `kosmo-ui` also compiles
  `Runtime::layout_visits` (controls visited by [layout
  passes](docs/features/framework/runtime.md#the-count-of-layout-visits)),
  `MeasureContext::count_parts` and `Runtime::leaf_parts` (sub-parts reported
  by measured leaves, with `Runtime::set_skip_leaf_reuse` for reuse
  counterexample tests), `Shell::render_work` and `Shell::surface_render_work`
  (monotonic cumulative presented `rects`, `commands`, and `pixels`), and
  `Shell::glyph_counts` (cumulative `filled` and `evicted` counts from
  `FontSet::prepare`; clearing the whole glyph cache on a font-size change via
  `discard_caches` calling `FontSet::clear_glyphs` does not go through
  `prepare` and is not counted as `evicted`). These are per-instance counts
  and not process-wide probe names, so they are omitted from the probe table
  below; their framework tests live in `tests/layout_visits.rs` of `kosmo-ui`
  and `tests/math_relayout.rs` of `kosmo-math-layout`, and calculator work
  gates live in `tests/work_counts.rs` of `kosmo-calc`. `tests/layout_visits.rs`
  also compares all goldens of `kosmo-ui`, and `tests/palette.rs` of
  `kosmo-calc` compares layout and pixel digests of the work-count scenarios,
  both with `call-probes` on and off, so the counters change no layout and no
  pixel.
- Where probes go, by layer of the [source
  layout](docs/architecture.md#source-layout):
  - in `framework/`, a crate of layer F0 other than `kosmo-testkit`
    depends on `kosmo-testkit` through an optional dependency in its own
    layer, which its `same-layer` in `layout.toml` lists, as
    `kosmo-render`, `kosmo-text`, `kosmo-client`, `kosmo-math-model`, and
    `kosmo-jobs` do, and a crate of layers F1 to F3 through an optional
    dependency on layer F0, as `kosmo-ui`, `kosmo-backend-display`,
    `kosmo-math-kalyx`, `kosmo-math-controls`, and `kosmo-scratchpad` do;
  - `kosmo-platform` and the facade `kosmo-sdk` have no probes:
    `kosmo-testkit` depends on `kosmo-platform`, so a dependency the other
    way would close a cycle, and the facade only re-exports;
  - pure-core crates, so far those of layers D0 and D1 of `display/`, have
    no probes, since a pure-core crate depends only on pure-core crates; a
    probe in the crate that calls a pure-core entry, named after that
    entry, counts it. The layout engine `kosmo-math-layout` in
    layer F0, whose `same-layer` lists only `kosmo-math-model`, has no
    probes either, and its entries `layout`, `caret`, `selection` and
    `vertical` count in the same way where `kosmo-math-controls` calls them;
  - in `desktop/`, `kosmo-shell` in layer S0 records probes at its public
    entries plus its internal output-command dispatch entry through
    `kosmo-sdk`'s `call-probes` re-export of
    `kosmo-testkit`, whereas application crates in layer S1 and the `kosmo`
    program crate call probed entries and have none of their own;
  - the server crates of `display/` keep their probes inside `display/`
    itself, because `display/` depends on no other product workspace:
    `kosmo-compositor` hosts the `probes` module and `probe!` macro behind
    its `call-probes` feature (with zero external dependencies) and compiles
    both into its own unit tests, `kosmo-server` re-exports both behind its `call-probes` feature so
    `kosmo-server-headless` records and queries probes with zero new
    internal dependency edges, and the step-mode `kosmo-server-headless`
    binary answers `CMD_GET_PROBES = 7` over its control socket.

  The directions of the layout step reject a dependency of a pure-core
  crate on `kosmo-testkit` and of `display/` on `framework/`. So far the
  119 probes are these, each named after its crate and entry:

  | Probe | Entry |
  | --- | --- |
  | `kosmo-ui::run_round` | `Shell::run_round`, the single-round entry of the shell, which runs the passes of a round |
  | `kosmo-ui::deliver` | `ResultSlot::deliver`, the delivery of a result into a result slot |
  | `kosmo-ui::finish_with` | `Round::finish_with`, the second step of a round with its layout pass |
  | `kosmo-ui::grid` | `layout::lay_grid` (via `Round::finish_with`), laying out grid containers |
  | `kosmo-ui::scroll_list` | `layout::lay_list` (via `Round::finish_with`), laying out the children of a scroll list that are in view |
  | `kosmo-ui::measured_leaf` | `Leaf::measure` (via `Round::finish_with` or `layout`), measuring the content of a measured leaf |
  | `kosmo-ui::frame_clock` | `FrameClock::on_frame_hint`, advancing active animations on a platform frame hint |
  | `kosmo-ui::request_frame` | `Shell::schedule_frame_requests` (via internal `schedule_frame_requests_at`), requesting the next platform frame for active animations |
  | `kosmo-ui::timer_fire` | `Runtime::round` firing a due `TimerTable` entry into `Control::timer` |
  | `kosmo-ui::appearance_switch` | `Shell::run_round` detecting an updated `Tokens::for_appearance(app.appearance())` table and marking views dirty |
  | `kosmo-ui::discard_caches` | `Shell::run_round` dropping the glyph masks and all layouts when the font sizes changed |
  | `kosmo-ui::undo` | `UndoStack::undo`, stepping back one local undo group |
  | `kosmo-ui::redo` | `UndoStack::redo`, reapplying one undone local edit group |
  | `kosmo-ui::surface_open` | `SurfaceManager::{open_popup, open_dialog, open_overlay}`, opening a framework-managed auxiliary surface |
  | `kosmo-ui::focus_check` | `FocusTable::check`, validating `(Epoch, FocusGen, RegionGen)` on key dispatch |
  | `kosmo-ui::focus_nav` | `FocusManager::{request_focus, focus_tab, focus_spatial}`, moving intra-surface keyboard focus |
  | `kosmo-ui::disabled_because` | `CommandState::disabled_because`, disabling a command with the reason that menus and palettes show |
  | `kosmo-ui::menu_execute` | `OpenMenu::execute_at` (also via `OpenMenu::execute_selected`), validating captured `MenuTarget` and executing a menu item |
  | `kosmo-ui::palette_execute` | `OpenPalette::{execute_selected, execute_at}`, validating captured `MenuTarget` and executing a command palette entry |
  | `kosmo-ui::l10n_format` | `Catalog::{format, format_count}`, formatting an externalized `MessageId` from the compiled-in localization catalog |
  | `kosmo-ui::clipboard_negotiate` | `clipboard::negotiate_paste_type`, negotiating the preferred paste media type or `text/plain` fallback |
  | `kosmo-controls::button` | `<Button as Control>::draw`, painting a button control |
  | `kosmo-controls::separator` | `<Separator as Control>::draw`, painting a separator control |
  | `kosmo-controls::group_box` | `<GroupBox as Control>::draw`, painting a titled group-box container |
  | `kosmo-controls::menu` | `<Menu as Control>::draw`, painting a context or application menu panel |
  | `kosmo-controls::submenu` | `<Submenu as Control>::draw`, painting a single-level cascading submenu panel |
  | `kosmo-controls::dialog` | `<Dialog as Control>::draw`, painting an application or system modal dialog |
  | `kosmo-controls::text_input` | `<TextInput as Control>::draw`, painting a token-driven single-line text input with selection and caret |
  | `kosmo-controls::command_palette` | `<CommandPalette as Control>::draw`, painting a modal command palette container |
  | `kosmo-controls::command_reason` | `MenuRow::reason_label` and `PaletteOption::reason_label`, giving the label of the reason that a disabled row shows |
  | `kosmo-math-model::edit` | `EditBuffer::{type_char, complete_function, insert_char, insert_text, insert_fragment, insert_template, delete_backward, delete_forward, clear}`, editing the content of a line |
  | `kosmo-math-model::insert` | `EditBuffer::insert`, inserting a template, a call of a function or a name from a list |
  | `kosmo-math-model::restore` | `EditBuffer::restore`, restoring a line's content, cursor and selection for undo and redo |
  | `kosmo-math-model::completeness` | `EditBuffer::completeness` and `Snapshot::completeness`, parsing a line to find its holes or its invalid part |
  | `kosmo-math-model::parse` | `parse`, reading a formula with its templates into its operation tree from a start symbol |
  | `kosmo-math-model::linear_text` | `linear_text`, writing a formula with its templates as one line of characters, for display, for copying and for kalyx |
  | `kosmo-math-model::judge` | `version::judge`, judging a result against the versions and the latest submission of its region |
  | `kosmo-math-model::render` | `DisplayItem::render_within` (also via `DisplayItem::render`), rendering the first line of a display item, with the value, the state or the error |
  | `kosmo-math-model::parts` | `DisplayItem::parts_in` (also via `DisplayItem::parts`), making a block with its presentation tree for each part of a result |
  | `kosmo-math-model::of_line` | `PresentationTree::of_line`, making the presentation tree of a line of text from its start symbol |
  | `kosmo-math-model::of_structure` | `PresentationTree::of_structure`, making the presentation tree of a formula that is edited from its start symbol, also of one that is not complete |
  | `kosmo-math-model::draw` | `CharacterGrid::draw` and `CharacterGrid::draw_lines`, drawing a presentation tree in rows of characters |
  | `kosmo-math-model::shorten` | `shorten_value`, leaving out parts of the value of a result |
  | `kosmo-math-kalyx::convert` | `convert_from` (also via `convert`), converting a line that is complete from its start symbol into linear text for kalyx |
  | `kosmo-math-kalyx::map_span` | `map_span_from` (also via `map_span` and `RequestLines`), mapping the span of a kalyx error back into the line |
  | `kosmo-math-kalyx::read_back` | `read_back`, reading the display text of a value back into a line |
  | `kosmo-math-kalyx::read_output_line` | `read_output_line` (also via `RequestLines::read_output_line`), reading an output line of kalyx into a display item |
  | `kosmo-math-kalyx::run` | `<KalyxRunner as JobRunner>::run`, running the requests of a job with kalyx on the worker thread of the host stub |
  | `kosmo-math-layout::layout` | `layout`, setting a presentation tree in two dimensions, also as a part of `fit` (probed in `kosmo-math-controls`, which alone calls the engine) |
  | `kosmo-math-layout::fit` | `fit`, setting the formulas of a result in one width, in lines and one step smaller where they need it (probed at its only call site, in `kosmo-math-controls`) |
  | `kosmo-math-layout::caret` | `MathBoxes::caret`, giving the place of the cursor in a formula (probed at its only call site, in `kosmo-math-controls`) |
  | `kosmo-math-layout::selection` | `MathBoxes::selection`, giving the rectangles behind a selection in a formula (probed at its only call site, in `kosmo-math-controls`) |
  | `kosmo-math-layout::vertical` | `MathBoxes::vertical`, giving where the cursor of a formula goes when it moves up or down (probed at its only call site, in `kosmo-math-controls`) |
  | `kosmo-math-layout::boxes_of` | `MathBoxes::boxes_of`, giving the rectangles behind the selected part of a result and where the part beside it is (probed at its only call site, in `kosmo-math-controls`) |
  | `kosmo-math-layout::origin_at` | `MathBoxes::origin_at`, giving what is at the place that a step in a result goes to (probed at its only call site, in `kosmo-math-controls`) |
  | `kosmo-math-controls::formula` | `<Formula as Control>::draw`, painting the formula editing control in two dimensions, or as a line of text |
  | `kosmo-math-controls::result_view` | `<ResultView as Control>::draw`, painting the result view |
  | `kosmo-math-controls::math_view` | `<MathView as Control>::draw`, painting the read-only formula control |
  | `kosmo-math-controls::insert_panel` | `InsertPanel::view`, building the view of an open panel of templates or functions |
  | `kosmo-math-controls::argument_hint` | `argument_hint`, making the line about the argument that is being written |
  | `kosmo-math-controls::settings_line` | `<SettingsLine as Control>::draw`, painting the line that says how results are shown |
  | `kosmo-scratchpad::edit` | the editing operations of `Scratchpad`: `insert_char`, `insert_text`, `delete_backward`, `delete_forward` and `clear`, their `_at` forms, `type_char_at`, `insert_fragment_at` and `insert_at` (via internal `record_edit`, which the reuse of an entry reaches too), editing the current line with local undo |
  | `kosmo-scratchpad::undo` | `Scratchpad::undo`, undoing the latest edit of the current line or else the latest deletion in the history |
  | `kosmo-scratchpad::recall` | `Scratchpad::recall_at`, putting the input of a history entry in the place of the current line |
  | `kosmo-scratchpad::redo` | `Scratchpad::redo`, redoing the deletion or the edit that was undone last |
  | `kosmo-scratchpad::reuse` | `Scratchpad::reuse_at` (also via `Scratchpad::reuse`), `Scratchpad::reuse_whole_at` and `Scratchpad::reuse_last_result_at`, copying the input or the result of a history entry, or a part of either, into the current line |
  | `kosmo-scratchpad::can_reuse` | `Scratchpad::can_reuse`, saying whether the input or the result of a history entry can be copied into the current line |
  | `kosmo-scratchpad::delete_entry` | `Scratchpad::delete_entry`, deleting one entry of the history |
  | `kosmo-scratchpad::clear_history` | `Scratchpad::clear_history`, deleting every entry of the history |
  | `kosmo-scratchpad::prepare` | `Scratchpad::prepare_with_operands`, which `Scratchpad::prepare` calls: the first step of a submission, which converts the current line and the operands beside it into a job |
  | `kosmo-scratchpad::accept` | `Scratchpad::accept`, the second step of a submission, which takes the job layer's answer |
  | `kosmo-scratchpad::deliver` | `Scratchpad::deliver`, the delivery of a job's terminal state into its history entry |
  | `kosmo-jobs::open_session` | `JobLayer::open_session`, opening a session for a submitter |
  | `kosmo-jobs::submit` | `JobLayer::submit`, submitting a job and handing it to the backend |
  | `kosmo-jobs::submit_group` | `JobLayer::submit_group`, submitting the jobs of a group together, all or none, and handing them to the backend |
  | `kosmo-jobs::cancel` | `JobLayer::cancel`, cancelling one job |
  | `kosmo-jobs::cancel_session` | `JobLayer::cancel_session` (also via `SessionCancel::cancel_session`), cancelling every unfinished job of a session |
  | `kosmo-jobs::poll` | `JobLayer::poll`, applying the reports that have arrived without waiting |
  | `kosmo-jobs::take` | `JobLayer::take`, taking the terminal state of a job |
  | `kosmo-jobs::wait` | `JobLayer::wait`, waiting for the terminal state of a job and taking it |
  | `kosmo-jobs::shutdown` | `JobLayer::shutdown` (also when a `JobLayer` is dropped), cancelling the unfinished jobs and stopping the backend |
  | `kosmo-render::finish` | `ListBuilder::finish`, which ends a display list |
  | `kosmo-render::render` | `Rasterizer::render` of `VelloRasterizer`, which rasterizes a display list |
  | `kosmo-text::prepare` | `FontSet::prepare`, which fills the glyph cache for a display list |
  | `kosmo-text::math` | `FontSet::math`, giving the math font of the font set with its fallback |
  | `kosmo-testkit::find` | `query::find`, the query of an accessibility tree by role and name |
  | `kosmo-testkit::run` | `Script::run`, the entry of the script runner |
  | `kosmo-client::call` | `HostClientTransport::call`, the client-side Unix-socket RPC call |
  | `kosmo-client::reconnect` | `ReconnectLoop::reconnect_from` (via internal `reconnect`), reconnecting a display client session on a strictly newer epoch |
  | `kosmo-client::add_logical_output` | `ClientSession::add_logical_output`, issuing `ShellManager.AddLogicalOutput` over a v2 shell session |
  | `kosmo-client::remove_logical_output` | `ClientSession::remove_logical_output`, issuing `ShellManager.RemoveLogicalOutput` over a v2 shell session |
  | `kosmo-client::clipboard_set` | `ClientSession::clipboard_set_snapshot`, encoding and sending `Clipboard.SetSnapshot` over `ClientTransport` |
  | `kosmo-client::clipboard_read` | `ClientSession::clipboard_read_snapshot`, sending `Clipboard.ReadSnapshot` and consuming `Clipboard.SnapshotData` |
  | `kosmo-backend-display::present` | `DisplayBackend::present`, presenting a damaged surface buffer to the display server |
  | `kosmo-backend-display::reconnect` | `DisplayBackend::reconnect`, reconnecting the display backend and emitting `SurfaceLost` for rebuild |
  | `kosmo-backend-display::subscribe_output_updates` | `DisplayBackend::subscribe_output_updates`, subscribing to `InterfaceId::Output` updates for `PlatformEvent::CapsChanged` |
  | `kosmo-backend-display::set_clipboard` | `DisplayBackend::set_clipboard`, validating focus/bounds and bridging `ClipboardPort::set_clipboard` to `ClientSession` |
  | `kosmo-backend-display::get_clipboard` | `DisplayBackend::get_clipboard`, validating focus/type and bridging `ClipboardPort::get_clipboard` to `ClientSession` |
  | `kosmo-compositor::step_slice` | `OutputFrameState::step_slice`, advancing a budgeted compositing slice |
  | `kosmo-scene::step` | `ViewTree::step` (probed at `ServerCore` call sites for view registration and placement) |
  | `kosmo-focus::step` | `Focus::step` (probed at `ServerCore` call sites for view registration, focus decisions, and key delivery) |
  | `kosmo-surface::step` | `Surfaces::step` (probed at `ServerCore` call sites for buffer creation, surface creation, and commits) |
  | `kosmo-clipboard::step` | `Clipboard::step` (probed at `ServerCore::step_clipboard` call sites for clipboard mediation) |
  | `kosmo-server::open_session` | `ServerCore::open_session`, opening an authenticated client session |
  | `kosmo-server::add_logical_output` | `ServerCore::handle_add_logical_output`, registering a new logical output via `ShellManager.AddLogicalOutput` |
  | `kosmo-server::remove_logical_output` | `ServerCore::handle_remove_logical_output`, removing a logical output and migrating views via `ShellManager.RemoveLogicalOutput` |
  | `kosmo-server::keymap_lookup` | `Keymap::lookup`, translating a physical HID usage and modifiers into a key entry |
  | `kosmo-server::tick_timers` | `InputPipeline::tick_timers`, advancing server-clock repeat and long-press timers |
  | `kosmo-server-headless::run_until_idle` | `ServerRunner::run_until_idle`, draining the 4-priority server event loop to quiescence |
  | `kosmo-server-headless::display_commit` | `HeadlessDisplayDevice::commit`, committing a composited scan-out to the headless display device |
  | `kosmo-server-headless::input_take_records` | `HeadlessInputDevice::take_records`, draining injected raw input records from the headless input device |
  | `kosmo-shell::connect` | `ShellClient::connect`, connecting the privileged shell client and committing the cold-start status bar |
  | `kosmo-shell::poll_events` | `ShellClient::poll_events`, draining transport events, applying shell-extension events, and reaping retired buffers |
  | `kosmo-shell::render_and_commit` | `ShellClient::render_and_commit`, rendering and committing the status-bar surface |
  | `kosmo-shell::render` | `ShellRenderer::render`, laying out and rasterizing the status bar on the CPU |
  | `kosmo-shell::apply_extension_event` | `ShellState::apply_extension_event`, applying a `ShellExtensionEvent` to the shell view model |
  | `kosmo-shell::activate_app` | `ShellClient::activate_app`, activating the live view bound to an application identifier |
  | `kosmo-shell::request_stop` | `ShellClient::request_stop`, sending `ShellManager.RequestStop` to the server |
  | `kosmo-shell::set_placement` | `ShellClient::set_placement`, sending `ShellSurface.SetPlacement` to the server |
  | `kosmo-shell::handle_action` | `ShellState::handle_action`, advancing the non-trusted switch/stop entry menu state machine |
  | `kosmo-shell::report_liveness` | `ShellState::report_liveness`, updating an application's liveness state between `Running` and `Unresponsive` |
  | `kosmo-shell::execute_output_command` | `ShellClient::execute_output_command`, executing the Shell command palette `Add Logical Output` or `Remove Logical Output` action |
- No probe code in ordinary builds: without the feature, the compiler
  removes a probe before it resolves the macro's path, and the crate does
  not depend on `kosmo-testkit`, so ordinary builds compile no probe code
  and ordinary tests no probe at an entry. The layout step checks the
  manifests for this, as the bullet on call probes and test hooks of [the layout
  step](#the-layout-step) states: a dependency on `kosmo-testkit` other
  than a dev-dependency is optional and turned on only by the crate's
  `call-probes`; no dependency declaration turns on the `call-probes` of a
  crate; none but a dev-dependency, and the dependency of `kosmo-testkit`
  on `kosmo-platform`, turns on the `test-hooks` of a crate; the
  `test-hooks` of a crate turns on no call probes, its own or those of a
  dependency; no other feature, the default features included, turns on
  call probes or test hooks; and the default features do not turn on
  `kosmo-testkit`.
- The probe pass: `cargo xtask check` covers each workspace with crates
  with probes or with tests of call relations once more with every probe
  on — `display/`, `framework/`, and `desktop/` — as step 4 of [building
  and checking](#building-and-checking) describes. `clippy` lints the whole
  workspace, and `test` runs the tests that `PROBE_TEST_TARGETS` lists for
  `display/` and `framework/` and every test of `desktop/`, with
  `--features` naming the `call-probes` of
  every member that has the feature and the `test-hooks` that its tests of
  call relations need, those of `kosmo-backend-headless` in `framework/`
  and those of `kosmo-calc` and `kosmo` in `desktop/`, as `PROBE_PASSES` in
  `xtask/src/check.rs` lists; a test of `xtask` checks that the list names
  exactly the workspaces that have members with the feature `call-probes`
  and, in each, the `call-probes` of exactly the members that have one.
  The other commands of the step compile no probe into an entry. The pass
  builds again the crates whose features it changes — in `display/`
  `kosmo-compositor`, `kosmo-server`, `kosmo-server-headless`, and the
  crates that depend on them, in `framework/` `kosmo-testkit`,
  `kosmo-render`, `kosmo-text`, `kosmo-client`, `kosmo-ui`,
  `kosmo-controls`, `kosmo-math-model`, `kosmo-math-kalyx`,
  `kosmo-math-layout`, `kosmo-math-controls`, `kosmo-scratchpad`,
  `kosmo-jobs`, `kosmo-backend-display`, and the crates that depend on them,
  and in `desktop/` these framework crates together with both backends with
  their test hooks, the facade, `kosmo-shell`, `kosmo-calc`, and `kosmo` — and
  runs the tests again that it covers, so its time adds to the check;
  the receipt records it as `<workspace>_call-probes_ms` in both steps, in
  `desktop/` the four parts of its tests in `test`.
- A new test that depends on call probes in `display/` or `framework/` is an
  integration test that names the feature in its own file, and its name is
  added to `PROBE_TEST_TARGETS`; the `layout` step fails until it is.

When call probes were first introduced on `framework/`, the hosted check took
these times, in milliseconds, as the receipts of those early runs recorded
them: the ten steps together, the test command of `framework/` (`framework_ms`
of the `test` step, which then also built the tests) and the passes with call
probes.

| Commit | Run | Ten steps | Test of `framework/` | Passes with call probes |
| --- | --- | --- | --- | --- |
| `7f1d039` on `main`, before call probes | 45872455784 | 73,677 | 34,344 | None |
| `7b7e11e` on `main`, with call probes in a pass of the headless backend | 45931895261 | 101,205 | 37,352 | `kosmo-backend-headless` with `test-hooks,call-probes`: 4,499 in `test` and 736 in `clippy` |
| `d3d2daf`, in the pull request that adds the probe pass over `framework/` | 45943120576 | 119,459 | 36,884 | `framework/` with every probe on: 25,897 in `test` and 858 in `clippy` |

At `d3d2daf`, the probe pass over `framework/` added 26,755 ms across the ten
steps (compared with 5,235 ms for the single-crate pass at `7b7e11e`). The
passes over `display/` and `framework/` have since been narrowed to the tests
that depend on call probes; [the time budget](#the-time-budget) states what the
check may take now.

## License

kosmo is released under the [MIT License](LICENSE). The copyright holders are
the casξ Authors, listed in [AUTHORS](AUTHORS). Contributions are accepted
under the same license. The fonts that `kosmo-text` bundles keep their own
license, OFL-1.1, as [the font assets](#the-font-assets) describes.
