# Code benchmark

The **Run code benchmark** button under Strata → Version & benchmark has the
active model solve four fixed programming tasks: three small Python tasks and
a real feature of this repo in Rust (the *repo task*). The **extended code
benchmark** on its own card next to it has the same model solve heavier
tasks: two Rust bug fixes, a Python bug fix and a TypeScript feature in
existing repositories (repo tasks) and four projects built from written specs
(*new-repo tasks*). **Benchmark all models** does the same for each installed
model in turn, on either card.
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
  the filelock task refuses `filelock` and the ky task refuses `ky`; the
  other tasks refuse none. A request for a refused package answers 403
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
folder for a files or new-repo task, whose whole project is new. The package
relay's cargo config the runner writes (`target/cargo-home/config.toml`) is
no part of it, also in a checkout whose `.gitignore` does not name `target/`;
what the agent writes beside it is.

`last_message` is the model's last text in opencode's events, as the page
shows it under *The agent's last message*: why it stopped, also when it
changed nothing. None when it wrote no text.

The warnings are the change's linter and compiler warnings, by fixed rules:
ruff with its default rules and `--isolated` on Python (a task's own ruff
config changes nothing), `cargo clippy` with its default lints on Rust,
ESLint with its recommended rules on JavaScript and `tsc --strict --noEmit`
on TypeScript. A task names its language, and the
tools run as `agent`, on the task folder. In a repo task they leave out what
the checkout in the image ignores, such as a build's output (ky's
`distribution/`, which the agent's `npm run build` writes); a file it tracks
stays. Their versions are pinned in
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
issue #428), `tasks/toml-recursion-limit` (toml-rs/toml at 686780b),
`tasks/filelock` (tox-dev/filelock at b894b17, Python) and `tasks/ky`
(sindresorhus/ky at 242c327, TypeScript).

Its `repo.json` names the git URL, the commit range of the reference change
(one commit or several, from the first to the last review fix), the test
command, the language, how its dependencies are installed (`install`) and the
number of counted tests it expects (`counted`); it optionally names the files
that are laid over as hidden tests. Without that list they are the files the
range adds or changes in a `tests` folder. The hidden list is self-contained:
it holds the test modules, their harness (`tests/main.rs`, `tests/common/mod.rs`,
a `conftest.py` or ava's helpers) and fixtures, so an agent's edit to the test
wiring is replaced before scoring. The build fails when the computed counted
tests are not the number `counted` pins.

`install` is `cargo` for Rust, `pip` for Python and `npm` for TypeScript; a
task's language picks the default. `prepare_repo_task.py` clones the URL at
the pinned commits, puts the tree before the range into
`/opt/code-bench/repos/<name>/checkout` as one fresh commit without history,
and installs the project's locked dependencies: it vendors the crates to
`/opt/code-bench/vendor/<name>` and sets cargo offline, or makes a `.venv`
from the project's `pylock.toml` (the task names its `pip_group`) and builds
the project once, or runs `npm install` into a `node_modules`. Both dependency
folders stay in the checkout, which a run copies with it, so the tests need no
network. The Rust toolchain sits in `/opt/rust`; the prebuilt target carries
no debug info and no incremental build data, and a run builds with the same
settings, so the image stays smaller and a run builds only what the agent
changed.

The test command is the tool's own arguments: cargo's, pytest's or ava's. The
runner prepends the tool: `cargo`, the checkout's `.venv/bin/python` (pytest,
started isolated) or its `node_modules/.bin/ava`. It reads cargo's
`Running`/`test ...` lines, pytest's verbose node ids
(`tests/test_x.py::test_y[param]`) and ava's TAP lines (`file › test`). The
filelock task's test command runs the test file the fix's commit changes.
The ky task's runs ava serially on the root node tests and leaves out the
browser test file, which needs a browser the image does not have, and 51
earlier tests of ky's `test/retry*.ts` files, each a `--match '!<title>'`.
They were picked by keyword, as the tests with a fixed title whose body
works with time (a `totalTimeout` or a numeric `timeout`, `Date.now`,
`performance.now`, an elapsed time, or `withPerformance`, which waits in
real time); some of them fake the clock and would not flake. Several run
against a budget of a few hundred milliseconds and failed at random when
every core was busy, which changed the counted tests at image build and
would score a run as breaking them. The strata-tool-call-counters task runs
the proxy's tests on two threads, since one of its counted tests waits 5
seconds for a scraped value and ran out of time at image build with every
core busy.

The counted tests are fail-to-pass: those that fail on the unmodified
checkout with the hidden test files laid over and pass with the reference
change. That includes a test whose expected snapshot the change updates,
which passes on the plain checkout and fails once the hidden expected files
are laid over. A test that passed on the plain checkout stays out when the
hidden test files stop its test binary or test file from running there,
because they use code the change adds: it is an earlier test, not one the
change makes pass. After `task.json` exists, the build scores a fresh copy of
the reference again against the stored list, and the plain checkout, printing
both counts. It fails unless the reference passes every counted test and
breaks none, and the untouched checkout passes fewer. An earlier test the
reference removes or renames is not a test it breaks.

To check a repo task without Docker (a new one, or after changing
`prepare_repo_task.py`): `python3 tools/code-bench/prepare_repo_task.py
tools/code-bench/tasks/<name> . <empty folder>` in a clone that has the
commit, or with `-` in place of the clone to clone the task's own URL. It
runs the same checks as the image build, with the local toolchain. A Rust
task takes a few minutes; the ky task's serial ava suite takes about ten.

A run copies the checkout into the task folder; opencode gets only
`TASK.md`, which the proxy sends. Afterwards the runner records the diff
against the checkout (what the agent committed included), lays the hidden
test files over the folder and runs the test command. Just before that score
it puts the image's own `.venv` or `node_modules` back over the agent's copy,
so a patched `pytest` or `ava` there decides nothing; a pip task's pytest runs
isolated (`-I`) and the task's import paths join `sys.path` only after
startup, so a `sitecustomize.py` the agent wrote in them is never imported.
The score is the
counted tests that pass; tests that passed on the checkout and fail now are
listed as broken. The image also keeps what the checkout warns already
(`task.json`) and the reference change (`reference.diff`, root's only): a run
charges only the warnings the change adds, and shows its size against the
reference. Code that does not build scores 0 with the compiler's or test
tool's output. cargo's home is the task's own (`target/cargo-home`), so
nothing reaches the next run; a pip task's venv and an npm task's
node_modules belong to the copied folder and change nothing of the next run.
The proxy gives the code benchmark's repo task twice the limit of the others.

## The extended code benchmark

The proxy keeps the extended suite's runs in `code-bench-extended.json` next
to `code-bench.json`, so the cards, histories and deletes stay apart. The
extended run body carries one extra field, `prompt`: a sentence the runner
puts after its own prompt, asking for clean, readable code that fits the
conventions of the codebase. A code benchmark run has no such field, so its
prompt and results stay comparable with earlier runs.

The suite's eight tasks are the four repo tasks above and four new-repo
tasks below. Every extended task may use the registry relay, and each repo
task names the package names its relay refuses.

The new-repo tasks span the image's three languages:

- `tasks/bookmarks`: a bookmarks HTTP service with Python's built-in HTTP
  server, SQLite, validation, pagination, `ETag`s and conditional requests.
- `tasks/access-log`: an access-log analyser CLI in Python: nginx's combined
  format and JSON lines, filters, UTC time buckets, top lists, CSV and JSON.
- `tasks/cache-proxy`: a caching reverse proxy in TypeScript that honours
  `Cache-Control`, `ETag`/`If-None-Match`, `Vary`, revalidation and coalesced
  concurrent misses.
- `tasks/cron`: a cron expression CLI in Rust that explains an expression and
  names its next run times in a zone across DST, reading the machine's
  zoneinfo files.

The image builds the TypeScript project with the `tsc` it already installed
for the linters (on `PATH` as `tsc`) and the Rust one with its toolchain, and
carries `tzdata` for the cron task's zones. Every new-repo reference is built
and checked as user `agent` at image build, as a run builds it.

`tasks/bookmarks` is the first new-repo task: `TASK.md` is the spec and names
the build and start commands, `hidden/` holds pytest tests that drive the
service over HTTP, and `reference/` is a working project. `tasks/access-log`,
`tasks/cache-proxy` and `tasks/cron` follow the same shape; their hidden
tests drive the command line or HTTP interface their `TASK.md` names and
their references are projects of several files. At image build
`prepare_new_repo_task.py` copies the hidden tests to
`/opt/code-bench/new-repos/<name>/hidden` (root's only) and checks with the
runner's own scoring that each reference passes every hidden test and an
empty folder passes none; otherwise the build fails. The build's copies of
the hidden tests and the references are deleted afterwards (`rm -rf /build`),
and each reference only ever ran in a folder of its own, so neither stays
where `agent` could read it. A run gets the reference from the proxy with the
rest of the task, for the change's size.

During a run the folder starts empty apart from `TASK.md`; after opencode the
hidden tests are laid over it and run with pytest, as user `agent`. The score
is the hidden tests that pass. The tests start and stop the service themselves
with the commands `TASK.md` names, so the model's chosen structure is its own.
They have a limit of their own, 15 minutes by default
(`NEW_REPO_TEST_TIMEOUT_SECS`), because each task builds its project first and
the cron task's Rust build is a cold release build.

To check a new-repo task without Docker (a new one, or after changing
`prepare_new_repo_task.py` or the hidden tests): `python3
tools/code-bench/prepare_new_repo_task.py tools/code-bench/tasks/<name> <empty
folder>`. It runs the same checks as the image build, with the local pytest,
in seconds. The TypeScript task needs `tsc` on `PATH` at the version
`lint-versions` pins, and the Rust one its toolchain.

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
| a pip repo task's dependencies under `/opt/code-bench/repos/<name>/checkout/.venv` | world-readable by design, since the tests and the agent's pip read it; it holds the project's locked dependencies and its own package built from the starting checkout, never the reference change, and the tests read the checkout through `pythonpath`, so no task's fix is there |
| an npm repo task's dependencies under `/opt/code-bench/repos/<name>/checkout/node_modules` | world-readable by design, since ava and the agent's npm read it; it holds the packages `package.json` names, never the task's own package or the reference change, and the tests import the checkout's source: no task's fix is there |
| the tool that scores a pip or npm repo task | the agent's `.venv`/`node_modules` is replaced with the image's own root-owned copy just before the score, so a patched `pytest`/`ava` there decides nothing; pytest runs `-I` and the task's import paths join `sys.path` only after startup, so no `sitecustomize.py` or `usercustomize.py` the agent wrote in them is imported |
| the repo task's hidden tests, counted list and reference change | `hidden/`, `task.json` and `reference.diff` are root's only (700/600) |
| a new-repo task's hidden tests | `new-repos/<name>/hidden` is root's only (700); laid over only after opencode |
| a new-repo task's reference solution | not in the image: the check runs each reference in a `mkdtemp` under `/opt/code-bench` that `prepare_new_repo_task.py` removes, and the build's copy under `/build` is deleted after the check |
| the image's read-only tools and data the agent can use: `/usr/local/bin/tsc` and `/usr/share/zoneinfo` | root-owned and read-only for `agent`; they hold a compiler and the zones a new-repo task builds and reads, never a task's hidden tests or reference, so using them changes no score |
| a files or new-repo task's reference solution during a run | the proxy sends it with the run, like the hidden tests; the runner holds it in memory and never writes it into a task folder |
| keys other than the run's | the proxy creates one key per run and revokes only that one |
| files of the runner and of other tasks | user `agent` owns only its own task folder |
| the scoring | hidden tests only after opencode, `python -I`, a process group of their own; writing without following symlinks (`O_NOFOLLOW`); marker only from stdout |
| processes outliving the task | opencode's process group ends with opencode, the tests' after scoring |
| a task's config reaching root's files or another task's folder | the linters run as `agent`, in a process group of their own, on the task folder; their versions come from `lint-versions` |
| the repo task's real fix on a registry | the run body's marker, `RegistryState.allowed()`, the canonical-path check and the exact-name refusal: only a marked task gets the relay, a path must have its registry's canonical shape, and the package name derived from it must not be one the task refuses (403, naming the package). Every other package of PyPI, npm and crates.io is mirrored; each extended repo task names the refused names, and the toml task refuses every crate toml-rs publishes |
| the lint's ignore rules | a repo task's linters leave out only what the root-owned checkout in the image ignores (`git check-ignore` there, no global excludes file): a `.gitignore`, `.git/info/exclude` or `core.excludesFile` the agent writes in its folder hides no file from `warnings_added` |
| the judge's key | the proxy calls the judge itself and never tells the runner about it: no judge field in the run body, and the relay forwards only `/v1` with the run's own key |

Known gap: the code under test runs in the test run's process and can print a
marker itself on exit. That cannot be prevented in this process; the score is
a measure, not a check against cheating. The same holds for the repo task,
more so: the agent controls the build (`build.rs`, `.cargo/config.toml`, a
`rustc-wrapper`) and could print passing test lines itself. The diff shows
such a change; the score does not catch it.
