# Code benchmark

The **Run code benchmark** button under Strata → Version & benchmark has the
active model solve four fixed programming tasks: three small Python tasks and
a real feature of this repo in Rust (the *repo task*). The **extended code
benchmark** on its own card next to it has the same model solve heavier
tasks: two Rust bug fixes in existing repositories (repo tasks) and the
bookmarks HTTP service (a *new-repo task*). **Benchmark all models** does the
same for each installed model in turn, on either card.
For this a second container, `code-bench`, runs on the NAS next to the proxy:

- `runner.py` accepts a run from the proxy (`POST /runs`), lets `opencode run`
  work on each task in a fresh folder and afterwards checks what is left with
  the hidden tests. The proxy polls `GET /runs/current` until the run ends.
- opencode talks through the relay to the proxy's OpenAI endpoint (`PROXY_URL`), with a
  key the proxy creates for the run and revokes afterwards. So the run wakes
  the PC like any client.
- The proxy sends the model's context with the run (`context`, from the PC
  service's list of models). The runner writes it into opencode's config as
  `limit.context`, with `limit.output` a quarter of it, at most 32000, so
  opencode compacts at context minus output while there is still room.
  Without a `limit` opencode takes the context as unknown and compacts only
  after Strata refuses a prompt that does not fit. When the PC service does
  not report the context (`null`), the config has no `limit`.
- opencode sends no sampling settings; Strata takes the set from the model card.
  With `temperature: 0` every answer would be greedy, and Qwen models get
  stuck in loops with that.
- The proxy embeds the tasks in `tasks/` and sends them with the run; the
  hidden tests are put into the folder only after opencode.
- The coding agent may read, write and run `bash`, but not `webfetch`.
  opencode and the hidden tests run as user `agent` in this container, not on
  the NAS. At start the runner (root) sets up a firewall for `agent` only:
  allowed are a relay in the runner (`RELAY_ADDR`, 127.0.0.1:8097) that
  forwards only `/v1` to the proxy (`PROXY_URL`), not its web UI, Docker's
  DNS, and loopback except the runner's API port, so the tests' own servers
  work. Everything else is rejected, the internet included: the repo is
  public, so with internet the repo task could be solved by fetching the
  real commit. For this the container needs `NET_ADMIN`; without it the runner
  refuses runs and the card names the reason.
- The registry relay (`REGISTRY_ADDR`, 127.0.0.1:8098, extended tasks only)
  is a plain HTTP mirror for an extended task's pip, npm and cargo: PyPI's
  simple index and files, npm's metadata and tarballs and crates.io's sparse
  index and downloads. It listens on loopback, which the firewall already
  admits for the tests' own servers, so the firewall is not its barrier: the
  run body must mark the task, `RegistryState.allowed()` must hold, a request
  path must have its registry's canonical shape, and the package name derived
  from that path must not be one the task refuses. It fetches only from the
  fixed registries in the runner's configuration over HTTPS, with the total
  deadline, per-read timeout, answer size and request cap it bounds, and
  rewrites their file and tarball URLs to itself. pip, npm and cargo in the
  task folder point at it. Every other package of PyPI, npm and crates.io is
  mirrored; each extended repo task names the package names it refuses. The
  toml task refuses every crate toml-rs publishes (`toml`, `toml_parser`,
  `toml_edit`, `toml_datetime`, `toml_writer`, `serde_spanned`, `serde_toml`);
  the other tasks refuse none. A request for a refused package answers 403
  with a body naming the package as not available in this benchmark.
- Before each run and on each request to `/health` the runner checks that it
  really is the proxy that answers under `PROXY_URL` (its login page, which
  never wakes the PC). If another service answers there, or none, it refuses
  runs and the card names the address and the answer.
- The prompt asks the model to save intermediate state: a first working
  version of each file early and again after each improvement, so a task
  stopped at the limit still leaves something to score, and its plan and
  progress in `NOTES.md`, so it finds its place again after opencode compacts
  the context. Every file the agent leaves goes into the result except the
  task's own files, `TASK.md`, `NOTES.md`, `opencode.json` and generated
  folders, so `NOTES.md` does not. Results from before this prompt are not
  strictly comparable; a new run replaces a model's old result.

Measured per task: total time, steps of the model, input and output tokens,
output tokens per second (over the time of the steps), passed tests, the
change, the warnings it adds, its size against the reference, and the
reference itself. After the limit per task opencode is stopped; what it has
written is checked all the same. The proxy sends the limit at the start
(`timeout_secs`): for the code benchmark `CODE_BENCH_TASK_TIMEOUT_SECS` under
Strata → Timeouts, otherwise a suggestion from the slowest installed model in
"Compare models"; for the extended benchmark
`CODE_BENCH_EXTENDED_TASK_TIMEOUT_SECS`, 45 minutes by default and the same
for every extended task.

The change is `diff`: against the checkout for a repo task, against an empty
folder for a files or new-repo task, whose whole project is new.

The warnings are the change's linter and compiler warnings, by fixed rules:
ruff with its default rules and `--isolated` on Python (a task's own ruff
config changes nothing), `cargo clippy` with its default lints on Rust,
ESLint with its recommended rules on JavaScript and `tsc --strict --noEmit`
on TypeScript. A task names its language, and the
tools run as `agent`, on the task folder. Their versions are pinned in
`tools/code-bench/lint-versions`, which the image installs from and
`scripts/lint-versions.sh` reads (CI takes its ESLint from there too). In a
repo task `warnings_added` holds only the warnings the change adds, compared
by text without line numbers, so an old warning is never charged to the
model; in a files or new-repo task every warning counts.

Its size is `lines_changed`, the non-test source lines the change adds and
removes, and `reference_lines_changed` is the same for the reference: their
ratio is what the card shows as "1.8× reference". Test files (a `tests` or
`test` folder, `test_*`, `*_test.py`, `*.test.ts` and the like), lock files
(`Cargo.lock`, `package-lock.json`, `yarn.lock`, …) and generated files
(`target/`, `node_modules/`, `dist/`, `*.min.js`, …) are left out.

`reference_diff` is the reference itself: a repo task's commit range, or the
files of a files or new-repo task (`tasks/<name>/reference/`), shown as a
change against an empty folder. A files or new-repo task's reference solution
comes with the run, so the image holds no copy of it; a repo task's is
`reference.diff` in the image, root's only.

With a judge set under Strata → Connection, the proxy grades each task's
change after the task ended, one chat completion per task at temperature 0
against a fixed rubric; the judge sees the brief, the reference (labelled as
one possible solution) and the change. The quality score takes half a point
off per warning the change added, at most 3, and 1 or 2 points for a change
over twice or three times the reference's size; it never goes below 0. The
size penalty uses the ratio the card shows, rounded to one decimal. The proxy
calls the judge, and the judge's key is never part of the run body.

Every judge request sends `User-Agent: strata-home-proxy/<version>` and a chat
call also sends `x-opencode-session`, an id stable for its run and task.
OpenCode Go's docs (<https://opencode.ai/docs/go/>) name
`https://opencode.ai/inference/go` as its base, `{base}/v1/models` for the
model list and OpenAI-format endpoints under `{base}/openai/v1/...`: with that
base the chat completions go to `{base}/openai/v1/chat/completions`, every
other base keeps `{base}/v1/chat/completions`. These routes come from the docs;
no live call to OpenCode Go was made while building this.

A run body names its tasks; the runner has no notion of a suite. Only one run
goes at a time over both suites: the proxy refuses a start while the other
suite runs and names it.

## The repo task

A repo task is a change in an existing repository. The code benchmark's is
`tasks/pc-force-endpoints`, the commit "PC service: forced sleep and forced
Strata restart endpoints". The extended suite adds
`tasks/strata-tool-call-counters` (this repo, the range 7fba71a^..0e0da47,
issue #428) and `tasks/toml-recursion-limit` (toml-rs/toml at 686780b).

Its `repo.json` names the git URL, the commit range of the reference change
(one commit or several, from the first to the last review fix), the test
command, the language, the number of counted tests it expects (`counted`) and,
optionally, the files that are laid over as hidden tests; without that list
they are the files the range adds or changes in a `tests` folder. The hidden
list is self-contained: it holds the test modules, their harness
(`tests/main.rs`, `tests/common/mod.rs`) and fixtures, so an agent's edit to
the test wiring is replaced before scoring. The build fails when the computed
counted tests are not the number `counted` pins. The checkout, its vendored crates and its test lists are made
at image build by `prepare_repo_task.py`: it clones the URL at the pinned
commits, puts the tree before the range into
`/opt/code-bench/repos/<name>/checkout` as one fresh commit without history,
vendors the locked dependencies to `/opt/code-bench/vendor/<name>`, sets
cargo offline and prebuilds the test binaries. The Rust toolchain sits in
`/opt/rust`. The prebuilt target carries no debug info and no incremental
build data, and a run builds with the same settings: the image stays smaller,
and a run builds only what the agent changed.

The counted tests are fail-to-pass: those that fail on the unmodified
checkout with the hidden test files laid over and pass with the reference
change. That includes a test whose expected snapshot the change updates,
which passes on the plain checkout and fails once the hidden expected files
are laid over. A test that passed on the plain checkout stays out when the
hidden test files stop its test binary from building there, because they use
code the change adds: it is an earlier test, not one the change makes pass.
After `task.json` exists, the build scores a fresh copy of the reference
again against the stored list, and the plain checkout, printing both counts.
It fails unless the reference passes every counted test and breaks none, and
the untouched checkout passes fewer. An earlier test the reference removes or
renames is not a test it breaks.

To check a repo task without Docker (a new one, or after changing
`prepare_repo_task.py`): `python3 tools/code-bench/prepare_repo_task.py
tools/code-bench/tasks/<name> . <empty folder>` in a clone that has the
commit, or with `-` in place of the clone to clone the task's own URL. It
runs the same checks as the image build, with the local Rust toolchain, in a
few minutes.

A run copies the checkout into the task folder; opencode gets only
`TASK.md`, which the proxy sends. Afterwards the runner records the diff
against the checkout (what the agent committed included), lays the hidden
test files over the folder and runs the test command. The score is the
counted tests that pass; tests that passed on the checkout and fail now are
listed as broken. The image also keeps what the checkout warns already
(`task.json`) and the reference change (`reference.diff`, root's only): a run
charges only the warnings the change adds, and shows its size against the
reference. Code that does not build scores 0 with the compiler's output.
cargo's home is the task's own (`target/cargo-home`), so nothing reaches the
next run. The proxy gives the code benchmark's repo task twice the limit of
the others.

## The extended code benchmark

The proxy keeps the extended suite's runs in `code-bench-extended.json` next
to `code-bench.json`, so the cards, histories and deletes stay apart. The
extended run body carries one extra field, `prompt`: a sentence the runner
puts after its own prompt, asking for clean, readable code that fits the
conventions of the codebase. A code benchmark run has no such field, so its
prompt and results stay comparable with earlier runs.

The suite's three tasks so far are the two Rust repo tasks above and the
bookmarks HTTP service below. Every extended task may use the registry relay,
and each repo task names the package names its relay refuses.

`tasks/bookmarks` is the first new-repo task: `TASK.md` is the spec and names
the build and start commands, `hidden/` holds pytest tests that drive the
service over HTTP, and `reference/` is a working project. At image build
`prepare_new_repo_task.py` copies the hidden tests to
`/opt/code-bench/new-repos/bookmarks/hidden` (root's only) and checks with the
runner's own scoring that the reference passes every hidden test and an empty
folder passes none; otherwise the build fails. The build's copies of the
hidden tests and the reference are deleted afterwards (`rm -rf /build`), and
the reference only ever ran in a folder of its own, so neither stays where
`agent` could read it. A run gets the reference from the proxy with the rest
of the task, for the change's size.

During a run the folder starts empty apart from `TASK.md`; after opencode the
hidden tests are laid over it and run with pytest, as user `agent`. The score
is the hidden tests that pass. The tests start and stop the service themselves
with the commands `TASK.md` names, so the model's chosen structure is its own.

To check a new-repo task without Docker (a new one, or after changing
`prepare_new_repo_task.py` or the hidden tests): `python3
tools/code-bench/prepare_new_repo_task.py tools/code-bench/tasks/<name> <empty
folder>`. It runs the same checks as the image build, with the local pytest,
in seconds.

## Benchmark all models

The proxy activates each installed model in turn (a Strata job, waking the PC
if needed), runs the suite's tasks with one key for the whole run, and activates
the model active before at the end or after a cancel. A model that fails
keeps its earlier result with the failure noted; without one it gets an error
row. While the run goes, requests with any other key wait until it ends, like
a request waiting for the PC to wake, with the same time limit and answer. A
single run holds no one, and a restarted proxy holds no one either.

Tests: `python3 tools/code-bench/test_runner.py` (with a faked opencode;
`scripts/check.sh` runs them).

## Threat model

What opencode, the model's commands and the code in the task folders do is
untrusted code. It does not reach:

| What | Protected by |
| --- | --- |
| the runner's API (cancelling or starting runs) | user `agent`, the firewall rejects the API port |
| the NAS, the home network, the internet, the proxy's web UI | the firewall rejects everything but the `/v1` relay, Docker's DNS and loopback; the `/v1` relay forwards only `/v1/*` |
| the repo task's real commit | no internet; the checkout has no history |
| a repo task's checkout under `/opt/code-bench/repos/<name>/checkout` | the starting tree only, the same one a run copies into the agent's folder; the `hidden/`, `task.json` and `reference.diff` next to it are root's only (700/600) |
| a repo task's dependency sources under `/opt/code-bench/vendor/<name>` | world-readable by design, since cargo reads them as `agent`, and they hold only the crates the task depends on, never the task's own package or the reference change: no task's fix is there |
| the repo task's hidden tests, counted list and reference change | `hidden/`, `task.json` and `reference.diff` are root's only (700/600) |
| a new-repo task's hidden tests | `new-repos/<name>/hidden` is root's only (700); laid over only after opencode |
| a new-repo task's reference solution | not in the image: the build's copy under `/build` is deleted after the check; the check runs it in a folder of its own |
| a files or new-repo task's reference solution during a run | the proxy sends it with the run, like the hidden tests; the runner holds it in memory and never writes it into a task folder |
| keys other than the run's | the proxy creates one key per run and revokes only that one |
| files of the runner and of other tasks | user `agent` owns only its own task folder |
| the scoring | hidden tests only after opencode, `python -I`, a process group of their own; writing without following symlinks (`O_NOFOLLOW`); marker only from stdout |
| processes outliving the task | opencode's process group ends with opencode, the tests' after scoring |
| a task's config reaching root's files or another task's folder | the linters run as `agent`, in a process group of their own, on the task folder; their versions come from `lint-versions` |
| the repo task's real fix on a registry | the run body's marker, `RegistryState.allowed()`, the canonical-path check and the exact-name refusal: only a marked task gets the relay, a path must have its registry's canonical shape, and the package name derived from it must not be one the task refuses (403, naming the package). Every other package of PyPI, npm and crates.io is mirrored; each extended repo task names the refused names, and the toml task refuses every crate toml-rs publishes |
| the judge's key | the proxy calls the judge itself and never tells the runner about it: no judge field in the run body, and the relay forwards only `/v1` with the run's own key |

Known gap: the code under test runs in the test run's process and can print a
marker itself on exit. That cannot be prevented in this process; the score is
a measure, not a check against cheating. The same holds for the repo task,
more so: the agent controls the build (`build.rs`, `.cargo/config.toml`, a
`rustc-wrapper`) and could print passing test lines itself. The diff shows
such a change; the score does not catch it.
