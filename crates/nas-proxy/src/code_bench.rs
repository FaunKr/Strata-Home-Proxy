//! The code benchmark: the active model solves four fixed tasks with
//! opencode in the container `code-bench` (tools/code-bench): three Python
//! tasks, and a real feature of this repo on a checkout in the runner's
//! image. The proxy
//! hands the runner a key of its own for the run, which goes through the
//! proxy like any client's requests, and keeps each model's last result.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::json;
use strata_admin_ui::api::{
    CodeBenchAll, CodeBenchModelRuns, CodeBenchPage, CodeBenchQuality, CodeBenchRun,
    CodeBenchState, CodeBenchSuite, CodeBenchTaskInfo, RunSettings,
};
use strata_pc_protocol::{StrataInfo, StrataJobRequest, StrataJobState};
use tokio::sync::watch;

use crate::{
    api_keys::{KeyError, ModelName},
    clock,
    events::EventKind,
    files::write_private,
    speed_history::run_settings,
    state::{ActivityGuard, AppState},
    timeouts,
};

pub(crate) mod judge;

const RESULTS_FILE: &str = "code-bench.json";
/// The extended suite keeps its runs apart from the code benchmark's.
const EXTENDED_RESULTS_FILE: &str = "code-bench-extended.json";
/// The grades a running run already has, so a restart does not ask again.
const GRADES_FILE: &str = "code-bench-grades.json";
/// Runs kept per model; the oldest go first.
const KEPT: usize = 20;
/// The prefix of the run's key, so a restarted proxy still knows which key
/// is its own.
const KEY_FILE: &str = "code-bench-key";
/// The suite of the run the key belongs to, so a restarted proxy follows it
/// as the suite it is.
const SUITE_FILE: &str = "code-bench-suite";
/// The model active before a run over all models, so a restarted proxy brings
/// it back after the run it was following.
const RESTORE_FILE: &str = "code-bench-restore";
/// The name of the run's key under Access; it is revoked when the run ends.
pub const KEY_NAME: &str = "Code benchmark";
const POLL: Duration = Duration::from_secs(2);
/// Unanswered polls after which the run counts as lost, e.g. after the
/// container restarted.
const LOST_AFTER: u32 = 30;
const NO_URL: &str =
    "No code benchmark is set up. Set its address (CODE_BENCH_URL) under Strata → Connection.";
/// The extended suite's own instruction, after the shared prompt: clean code
/// that fits the codebase, nothing more.
const EXTENDED_PROMPT: &str = "Write clean, readable code that fits the conventions of the \
     codebase and change nothing the task does not need.";

/// A suite of the code benchmark: its tasks and its kept results. The runs,
/// the key, the model to bring back and the hold of other keys are shared:
/// only one run goes at a time over both suites.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suite {
    /// The four tasks of the code benchmark, as before.
    Code,
    /// The extended code benchmark's heavier tasks.
    Extended,
}

impl Suite {
    const ALL: [Self; 2] = [Self::Code, Self::Extended];

    fn tasks(self) -> &'static [Task] {
        match self {
            Self::Code => &TASKS,
            Self::Extended => &EXTENDED_TASKS,
        }
    }

    /// The suite's name without an article: "code benchmark", "extended code
    /// benchmark".
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Code => "code benchmark",
            Self::Extended => "extended code benchmark",
        }
    }

    /// How a sentence names the suite mid-sentence: "the code benchmark",
    /// "the extended code benchmark".
    pub(crate) fn the(self) -> &'static str {
        match self {
            Self::Code => "the code benchmark",
            Self::Extended => "the extended code benchmark",
        }
    }

    /// How a sentence starts with the suite, with its article: "A code
    /// benchmark", "An extended code benchmark".
    pub(crate) fn sentence(self) -> &'static str {
        match self {
            Self::Code => "A code benchmark",
            Self::Extended => "An extended code benchmark",
        }
    }

    fn results_file(self) -> &'static str {
        match self {
            Self::Code => RESULTS_FILE,
            Self::Extended => EXTENDED_RESULTS_FILE,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Code => 0,
            Self::Extended => 1,
        }
    }

    /// The suite as the key file's text: "code" or "extended".
    fn text(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Extended => "extended",
        }
    }

    fn from_text(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.text() == text)
    }
}

impl From<CodeBenchSuite> for Suite {
    /// The suite a server function names.
    fn from(suite: CodeBenchSuite) -> Self {
        match suite {
            CodeBenchSuite::Code => Self::Code,
            CodeBenchSuite::Extended => Self::Extended,
        }
    }
}

/// The parts of a repo task's repo.json the proxy reads, as the image's
/// prepare_repo_task.py reads them: one source for the refused names.
#[derive(Deserialize)]
struct RepoSpec {
    #[serde(default)]
    refused_packages: Vec<String>,
}

/// A task as the runner takes it: the brief opencode reads, and how it is
/// scored.
struct Task {
    name: &'static str,
    title: &'static str,
    /// TASK.md, the brief.
    task: &'static str,
    /// The language its change is measured in: `python`, `rust` or
    /// `typescript`, which picks the linters the runner runs.
    language: &'static str,
    kind: Kind,
    /// Its repo.json, which the image builds the task from; empty for a task
    /// the image does not make from one.
    repo_json: &'static str,
    /// Its time limit, in multiples of the per-task limit.
    limit_factor: u32,
}

/// A reference solution, by path in the task folder.
type Reference = &'static [(&'static str, &'static str)];

enum Kind {
    /// Python: the example tests opencode sees, the hidden ones that score.
    Files {
        example: &'static str,
        hidden: &'static str,
        /// The solution the change is measured against; the proxy sends it
        /// with the run, so the runner's image need not hold it.
        reference: Reference,
    },
    /// A checkout in the runner's image (tools/code-bench/prepare_repo_task.py),
    /// scored there by the tests the reference change makes pass.
    Repo,
    /// A project built from TASK.md, scored black-box by the runner's hidden
    /// tests (tools/code-bench/prepare_new_repo_task.py).
    NewRepo { reference: Reference },
}

const TASKS: [Task; 4] = [
    Task {
        name: "roman",
        title: "Roman numerals",
        task: include_str!("../../../tools/code-bench/tasks/roman/TASK.md"),
        language: "python",
        kind: Kind::Files {
            example: include_str!("../../../tools/code-bench/tasks/roman/example_test.py"),
            hidden: include_str!("../../../tools/code-bench/tasks/roman/hidden_test.py"),
            reference: &[(
                "roman.py",
                include_str!("../../../tools/code-bench/tasks/roman/reference/roman.py"),
            )],
        },
        repo_json: "",
        limit_factor: 1,
    },
    Task {
        name: "csv-summary",
        title: "CSV summary",
        task: include_str!("../../../tools/code-bench/tasks/csv-summary/TASK.md"),
        language: "python",
        kind: Kind::Files {
            example: include_str!("../../../tools/code-bench/tasks/csv-summary/example_test.py"),
            hidden: include_str!("../../../tools/code-bench/tasks/csv-summary/hidden_test.py"),
            reference: &[(
                "summary.py",
                include_str!(
                    "../../../tools/code-bench/tasks/csv-summary/reference/csv-summary.py"
                ),
            )],
        },
        repo_json: "",
        limit_factor: 1,
    },
    Task {
        name: "lru-cache",
        title: "LRU cache",
        task: include_str!("../../../tools/code-bench/tasks/lru-cache/TASK.md"),
        language: "python",
        kind: Kind::Files {
            example: include_str!("../../../tools/code-bench/tasks/lru-cache/example_test.py"),
            hidden: include_str!("../../../tools/code-bench/tasks/lru-cache/hidden_test.py"),
            reference: &[(
                "lru.py",
                include_str!("../../../tools/code-bench/tasks/lru-cache/reference/lru-cache.py"),
            )],
        },
        repo_json: "",
        limit_factor: 1,
    },
    // A change in Rust in a large codebase takes a local model far longer.
    Task {
        name: "pc-force-endpoints",
        title: "Forced sleep and restart (Rust, this repo)",
        task: include_str!("../../../tools/code-bench/tasks/pc-force-endpoints/TASK.md"),
        language: "rust",
        kind: Kind::Repo,
        repo_json: include_str!("../../../tools/code-bench/tasks/pc-force-endpoints/repo.json"),
        limit_factor: 2,
    },
];

/// The extended code benchmark's tasks. Every one gets the same limit.
const EXTENDED_TASKS: [Task; 8] = [
    Task {
        name: "bookmarks",
        title: "Bookmarks HTTP service (Python, new repo)",
        task: include_str!("../../../tools/code-bench/tasks/bookmarks/TASK.md"),
        language: "python",
        kind: Kind::NewRepo {
            reference: &[(
                "server.py",
                include_str!("../../../tools/code-bench/tasks/bookmarks/reference/server.py"),
            )],
        },
        repo_json: "",
        limit_factor: 1,
    },
    Task {
        name: "access-log",
        title: "Access-log analyser (Python, new repo)",
        task: include_str!("../../../tools/code-bench/tasks/access-log/TASK.md"),
        language: "python",
        kind: Kind::NewRepo {
            reference: &[
                (
                    "accesslog/__init__.py",
                    include_str!(
                        "../../../tools/code-bench/tasks/access-log/reference/accesslog/__init__.py"
                    ),
                ),
                (
                    "accesslog/__main__.py",
                    include_str!(
                        "../../../tools/code-bench/tasks/access-log/reference/accesslog/__main__.py"
                    ),
                ),
                (
                    "accesslog/cli.py",
                    include_str!(
                        "../../../tools/code-bench/tasks/access-log/reference/accesslog/cli.py"
                    ),
                ),
                (
                    "accesslog/records.py",
                    include_str!(
                        "../../../tools/code-bench/tasks/access-log/reference/accesslog/records.py"
                    ),
                ),
                (
                    "accesslog/report.py",
                    include_str!(
                        "../../../tools/code-bench/tasks/access-log/reference/accesslog/report.py"
                    ),
                ),
            ],
        },
        repo_json: "",
        limit_factor: 1,
    },
    Task {
        name: "cache-proxy",
        title: "Caching reverse proxy (TypeScript, new repo)",
        task: include_str!("../../../tools/code-bench/tasks/cache-proxy/TASK.md"),
        language: "typescript",
        kind: Kind::NewRepo {
            reference: &[
                (
                    "src/node.d.ts",
                    include_str!(
                        "../../../tools/code-bench/tasks/cache-proxy/reference/src/node.d.ts"
                    ),
                ),
                (
                    "src/cache.ts",
                    include_str!(
                        "../../../tools/code-bench/tasks/cache-proxy/reference/src/cache.ts"
                    ),
                ),
                (
                    "src/proxy.ts",
                    include_str!(
                        "../../../tools/code-bench/tasks/cache-proxy/reference/src/proxy.ts"
                    ),
                ),
                (
                    "src/server.ts",
                    include_str!(
                        "../../../tools/code-bench/tasks/cache-proxy/reference/src/server.ts"
                    ),
                ),
                (
                    "tsconfig.json",
                    include_str!(
                        "../../../tools/code-bench/tasks/cache-proxy/reference/tsconfig.json"
                    ),
                ),
            ],
        },
        repo_json: "",
        limit_factor: 1,
    },
    Task {
        name: "cron",
        title: "Cron next runs (Rust, new repo)",
        task: include_str!("../../../tools/code-bench/tasks/cron/TASK.md"),
        language: "rust",
        kind: Kind::NewRepo {
            reference: &[
                (
                    "Cargo.toml",
                    include_str!("../../../tools/code-bench/tasks/cron/reference/Cargo.toml"),
                ),
                (
                    "src/main.rs",
                    include_str!("../../../tools/code-bench/tasks/cron/reference/src/main.rs"),
                ),
                (
                    "src/expression.rs",
                    include_str!(
                        "../../../tools/code-bench/tasks/cron/reference/src/expression.rs"
                    ),
                ),
                (
                    "src/schedule.rs",
                    include_str!("../../../tools/code-bench/tasks/cron/reference/src/schedule.rs"),
                ),
                (
                    "src/tzif.rs",
                    include_str!("../../../tools/code-bench/tasks/cron/reference/src/tzif.rs"),
                ),
            ],
        },
        repo_json: "",
        limit_factor: 1,
    },
    // A change in Rust in a large codebase takes a local model far longer.
    Task {
        name: "strata-tool-call-counters",
        title: "Tool-call counters on the metrics endpoint (Rust, this repo)",
        task: include_str!("../../../tools/code-bench/tasks/strata-tool-call-counters/TASK.md"),
        language: "rust",
        kind: Kind::Repo,
        repo_json: include_str!(
            "../../../tools/code-bench/tasks/strata-tool-call-counters/repo.json"
        ),
        limit_factor: 1,
    },
    // Every crate published from toml-rs's repository, so the relay cannot
    // hand the agent a newer release with the parser fix.
    Task {
        name: "toml-recursion-limit",
        title: "Recursion limit for dotted keys (Rust, toml-rs)",
        task: include_str!("../../../tools/code-bench/tasks/toml-recursion-limit/TASK.md"),
        language: "rust",
        kind: Kind::Repo,
        repo_json: include_str!("../../../tools/code-bench/tasks/toml-recursion-limit/repo.json"),
        limit_factor: 1,
    },
    // A pip project: the checkout carries its own venv of locked dependencies.
    Task {
        name: "filelock",
        title: "Dropped async lock stays held (Python, filelock)",
        task: include_str!("../../../tools/code-bench/tasks/filelock/TASK.md"),
        language: "python",
        kind: Kind::Repo,
        repo_json: include_str!("../../../tools/code-bench/tasks/filelock/repo.json"),
        limit_factor: 1,
    },
    // An npm project: the checkout carries its own node_modules.
    Task {
        name: "ky",
        title: "beforeRetry options (TypeScript, ky)",
        task: include_str!("../../../tools/code-bench/tasks/ky/TASK.md"),
        language: "typescript",
        kind: Kind::Repo,
        repo_json: include_str!("../../../tools/code-bench/tasks/ky/repo.json"),
        limit_factor: 1,
    },
];

/// The tasks of `suite` with their limits now.
fn task_infos(state: &AppState, suite: Suite) -> Vec<CodeBenchTaskInfo> {
    let base = match suite {
        Suite::Code => timeouts::code_bench_task(state),
        Suite::Extended => timeouts::code_bench_extended_task(state),
    };
    suite
        .tasks()
        .iter()
        .map(|t| CodeBenchTaskInfo {
            name: t.name.into(),
            title: t.title.into(),
            limit_secs: base.as_secs() * u64::from(t.limit_factor),
        })
        .collect()
}

/// Where a run over all models stands: the models in order, the one being
/// benchmarked now and the task being solved, for the card's progress.
struct All {
    api: CodeBenchAll,
    /// The models in the order the run goes through them.
    ids: Vec<String>,
    /// The suite the run is of.
    suite: Suite,
}

/// How long a judge request may take; a test sets shorter ones.
#[derive(Clone, Copy)]
struct JudgeTimeouts {
    chat: Duration,
    models_connect: Duration,
    models: Duration,
}

impl Default for JudgeTimeouts {
    fn default() -> Self {
        Self {
            chat: Duration::from_secs(120),
            models_connect: Duration::from_secs(10),
            models: Duration::from_secs(30),
        }
    }
}

/// One task's grade, kept so a restart does not ask the judge again; the
/// run it belongs to is `model` and `started` from the runner.
#[derive(Clone, Serialize, Deserialize)]
struct GradeRecord {
    suite: String,
    model: String,
    started: u64,
    task: String,
    judge_model: Option<String>,
    quality: Option<CodeBenchQuality>,
    error: Option<String>,
}

pub struct CodeBench {
    /// The two suites, in `Suite::index` order.
    suites: [SuiteState; 2],
    /// A start is on its way to the runner, with its suite; only one goes
    /// over both suites.
    starting: Mutex<Option<Suite>>,
    /// The prefix of the key the proxy made for the run.
    key: Mutex<Option<String>>,
    dir: Option<PathBuf>,
    /// A run over all models is going, or was the last one.
    all: Mutex<Option<All>>,
    /// A run over all models was cancelled: stop after the model that runs now.
    cancelled: AtomicBool,
    /// The model active before a run over all models, kept so a restarted proxy
    /// brings it back.
    restore: Mutex<Option<String>>,
    /// How long the proxy waits between asks of the runner.
    poll: Mutex<Duration>,
    /// How long the judge may take.
    judge_timeouts: Mutex<JudgeTimeouts>,
    /// The grades already noted, by run and task, also across a restart.
    grades: Mutex<Vec<GradeRecord>>,
    /// The tasks the judge was asked about and has not answered yet.
    grading: Mutex<HashSet<String>>,
    /// Refused package names a test sets per task, in place of the shipped
    /// task's own; empty in a real run.
    refused: Mutex<HashMap<String, Vec<String>>>,
    /// A run over all models holds the requests of other keys: true while
    /// it goes. Not kept over a restart, so a restarted proxy holds no one.
    holding: watch::Sender<bool>,
}

/// One suite's running run and kept results; the rest is shared.
struct SuiteState {
    /// The running run, or the last one that did not finish.
    run: Mutex<Option<CodeBenchRun>>,
    /// The kept runs, finished and failed, at most `KEPT` per model.
    kept: Mutex<Vec<CodeBenchRun>>,
    /// The id the next kept run of this suite gets.
    next_id: AtomicU64,
}

/// A suite's kept runs as `new` read them, and whether they changed.
fn load_suite(data_dir: Option<&PathBuf>, suite: Suite) -> (SuiteState, bool) {
    let results: Vec<CodeBenchRun> = data_dir
        .and_then(|dir| std::fs::read(dir.join(suite.results_file())).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let (results, migrated) = from_older(results);
    let next_id = results.iter().map(|r| r.id).max().unwrap_or(0) + 1;
    (
        SuiteState {
            run: Mutex::new(None),
            kept: Mutex::new(results),
            next_id: AtomicU64::new(next_id),
        },
        migrated,
    )
}

impl CodeBench {
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        let [(code, code_changed), (extended, extended_changed)] =
            Suite::ALL.map(|suite| load_suite(data_dir.as_ref(), suite));
        let key = data_dir
            .as_ref()
            .and_then(|dir| std::fs::read_to_string(dir.join(KEY_FILE)).ok())
            .map(|prefix| prefix.trim().to_string())
            .filter(|prefix| !prefix.is_empty());
        let restore = data_dir
            .as_ref()
            .and_then(|dir| std::fs::read_to_string(dir.join(RESTORE_FILE)).ok())
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty());
        let grades = data_dir
            .as_ref()
            .and_then(|dir| std::fs::read(dir.join(GRADES_FILE)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let bench = Self {
            suites: [code, extended],
            starting: Mutex::new(None),
            key: Mutex::new(key),
            dir: data_dir,
            all: Mutex::new(None),
            cancelled: AtomicBool::new(false),
            restore: Mutex::new(restore),
            poll: Mutex::new(POLL),
            judge_timeouts: Mutex::new(JudgeTimeouts::default()),
            grades: Mutex::new(grades),
            grading: Mutex::new(HashSet::new()),
            refused: Mutex::new(HashMap::new()),
            holding: watch::Sender::new(false),
        };
        for (suite, changed) in [
            (Suite::Code, code_changed),
            (Suite::Extended, extended_changed),
        ] {
            if changed {
                let results = bench.suites[suite.index()].kept.lock().unwrap().clone();
                bench.save(suite, &results);
            }
        }
        bench
    }

    fn suite(&self, suite: Suite) -> &SuiteState {
        &self.suites[suite.index()]
    }

    /// Whether a request with `raw_key` waits: a run over all models goes and
    /// the key is not the run's own.
    pub fn holds(&self, raw_key: &str) -> bool {
        *self.holding.borrow()
            && !self
                .key
                .lock()
                .unwrap()
                .as_deref()
                .is_some_and(|prefix| raw_key.starts_with(prefix))
    }

    /// Waits until the run over all models ends, at most `limit`; whether it
    /// ended.
    pub async fn wait_for_end(&self, limit: Duration) -> bool {
        let mut ended = self.holding.subscribe();
        tokio::time::timeout(limit, ended.wait_for(|holding| !*holding))
            .await
            .is_ok_and(|r| r.is_ok())
    }

    /// Shortens the wait between asks of the runner, so a test need not sit
    /// through `POLL`.
    pub fn set_poll(&self, poll: Duration) {
        *self.poll.lock().unwrap() = poll;
    }

    /// Shortens how long a judge request may take, so a test need not sit
    /// through the real timeouts.
    pub fn set_judge_timeouts(&self, chat: Duration, models_connect: Duration, models: Duration) {
        *self.judge_timeouts.lock().unwrap() = JudgeTimeouts {
            chat,
            models_connect,
            models,
        };
    }

    fn judge_timeouts(&self) -> JudgeTimeouts {
        *self.judge_timeouts.lock().unwrap()
    }

    /// Sets the package names a task's registry relay refuses, so a test can
    /// send a non-empty list while no shipped task names one yet.
    pub fn set_refused_packages(&self, task: &str, names: Vec<String>) {
        self.refused.lock().unwrap().insert(task.to_string(), names);
    }

    /// A task's refused package names: what a test set for it, else the ones
    /// its repo.json names.
    fn refused_packages(&self, task: &Task) -> Vec<String> {
        if let Some(names) = self.refused.lock().unwrap().get(task.name) {
            return names.clone();
        }
        if task.repo_json.is_empty() {
            return Vec::new();
        }
        let spec: RepoSpec = serde_json::from_str(task.repo_json)
            .unwrap_or_else(|e| panic!("{}: repo.json: {e}", task.name));
        spec.refused_packages
    }

    /// Whether a run is on its way or going, single or over all models, in
    /// either suite: Strata jobs wait meanwhile.
    pub fn busy(&self) -> bool {
        self.busy_suite().is_some()
    }

    /// The suite that keeps the proxy busy now, if one does: a start on its
    /// way, a run over all models or a run; Strata jobs and the update
    /// summary name it.
    pub fn busy_suite(&self) -> Option<Suite> {
        if let Some(suite) = *self.starting.lock().unwrap() {
            return Some(suite);
        }
        self.busy_elsewhere()
    }

    /// The suite whose start or run goes, apart from a start on its way:
    /// `begin` holds that lock already.
    fn busy_elsewhere(&self) -> Option<Suite> {
        if let Some(all) = self.all.lock().unwrap().as_ref() {
            return Some(all.suite);
        }
        Suite::ALL.into_iter().find(|s| self.is_running(*s))
    }

    /// Marks a start on its way, e.g. after a restart; `None` clears it.
    fn set_starting(&self, suite: Option<Suite>) {
        *self.starting.lock().unwrap() = suite;
    }

    fn any_running(&self) -> bool {
        Suite::ALL.into_iter().any(|s| self.is_running(s))
    }

    fn is_running(&self, suite: Suite) -> bool {
        self.suite(suite)
            .run
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|r| r.state == CodeBenchState::Running)
    }

    /// Takes the start guard, or says which run is in the way. The guard's
    /// lock stays held across the check, so two starts cannot both pass it.
    fn begin(&self, suite: Suite) -> Result<(), String> {
        let mut starting = self.starting.lock().unwrap();
        if let Some(starting_suite) = *starting {
            return Err(starting_already(starting_suite));
        }
        if let Some(running) = self.busy_elsewhere() {
            return Err(running_already(running));
        }
        *starting = Some(suite);
        Ok(())
    }

    /// The suite's running run, or the last one that did not finish.
    fn run_of(&self, suite: Suite) -> Option<CodeBenchRun> {
        self.suite(suite).run.lock().unwrap().clone()
    }

    fn set_run(&self, suite: Suite, mut run: Option<CodeBenchRun>) {
        if let Some(run) = run.as_mut() {
            self.apply_grades(suite, run);
        }
        *self.suite(suite).run.lock().unwrap() = run;
    }

    /// Fills in the grades already noted for this run, so a snapshot from
    /// the runner, which holds none, keeps them.
    fn apply_grades(&self, suite: Suite, run: &mut CodeBenchRun) {
        let records: Vec<GradeRecord> = self
            .grades
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.suite == suite.text() && same_run(run, r))
            .cloned()
            .collect();
        for record in &records {
            apply_record(run, record);
        }
    }

    /// Keeps one grade on disk; a task is graded once, so an earlier result
    /// is not replaced.
    fn remember_grade(&self, record: &GradeRecord) {
        let mut grades = self.grades.lock().unwrap();
        match grades.iter_mut().find(|r| same_grade(r, record)) {
            Some(existing) if existing.quality.is_none() && existing.error.is_none() => {
                *existing = record.clone();
            }
            Some(_) => {}
            None => grades.push(record.clone()),
        }
        if let Some(dir) = &self.dir {
            let bytes = serde_json::to_vec_pretty(&*grades).expect("grades serialize");
            if let Err(e) = write_private(dir, GRADES_FILE, &bytes) {
                tracing::error!("{GRADES_FILE} not saved: {e}");
            }
        }
    }

    /// Merges a grade into the run the proxy follows and the one it kept, so
    /// the page shows it as soon as the judge answers.
    fn merge_grade(&self, suite: Suite, record: GradeRecord) {
        self.remember_grade(&record);
        {
            let mut run = self.suite(suite).run.lock().unwrap();
            if let Some(run) = run.as_mut()
                && same_run(run, &record)
            {
                apply_record(run, &record);
            }
        }
        let mut results = self.suite(suite).kept.lock().unwrap();
        let mut changed = false;
        for run in results.iter_mut() {
            if same_run(run, &record) {
                apply_record(run, &record);
                changed = true;
            }
        }
        if changed {
            self.save(suite, &results);
        }
    }

    /// Marks a task as being graded; false when it already is.
    fn start_grading(&self, key: &str) -> bool {
        self.grading.lock().unwrap().insert(key.to_string())
    }

    fn finish_grading(&self, key: &str) {
        self.grading.lock().unwrap().remove(key);
    }

    fn set_key(&self, prefix: Option<String>) {
        if let Some(dir) = &self.dir {
            let text = prefix.clone().unwrap_or_default();
            if let Err(e) = write_private(dir, KEY_FILE, text.as_bytes()) {
                tracing::error!("{KEY_FILE} not saved: {e}");
            }
        }
        *self.key.lock().unwrap() = prefix;
    }

    /// Keeps the suite of the run the key belongs to, for a restart.
    fn set_suite(&self, suite: Suite) {
        if let Some(dir) = &self.dir
            && let Err(e) = write_private(dir, SUITE_FILE, suite.text().as_bytes())
        {
            tracing::error!("{SUITE_FILE} not saved: {e}");
        }
    }

    /// The suite of the run a restarted proxy was following.
    fn last_suite(&self) -> Suite {
        self.dir
            .as_ref()
            .and_then(|dir| std::fs::read_to_string(dir.join(SUITE_FILE)).ok())
            .and_then(|text| Suite::from_text(text.trim()))
            .unwrap_or(Suite::Code)
    }

    /// Keeps a run with what the model ran with; a model's oldest runs go
    /// beyond `KEPT`.
    fn keep(&self, suite: Suite, mut run: CodeBenchRun, settings: Option<RunSettings>) {
        self.apply_grades(suite, &mut run);
        run.id = self.suite(suite).next_id.fetch_add(1, Ordering::SeqCst);
        run.settings = settings;
        let mut results = self.suite(suite).kept.lock().unwrap();
        let model = run.model.clone();
        results.push(run);
        let mut of_model: Vec<(u64, u64)> = results
            .iter()
            .filter(|r| r.model == model)
            .map(|r| (ended_or_started(r), r.id))
            .collect();
        if of_model.len() > KEPT {
            of_model.sort();
            let dropped: Vec<u64> = of_model[..of_model.len() - KEPT]
                .iter()
                .map(|(_, id)| *id)
                .collect();
            results.retain(|r| !dropped.contains(&r.id));
        }
        self.save(suite, &results);
    }

    /// Deletes the suite's kept run `id`; whether there was one, or why the
    /// delete was not saved.
    pub fn delete(&self, suite: Suite, id: u64) -> Result<bool, String> {
        self.delete_where(suite, |r| r.id == id)
    }

    /// Deletes every kept run of `model` in `suite`; whether there was one,
    /// or why the delete was not saved.
    pub fn delete_model(&self, suite: Suite, model: &str) -> Result<bool, String> {
        self.delete_where(suite, |r| r.model == model)
    }

    fn delete_where(
        &self,
        suite: Suite,
        gone: impl Fn(&CodeBenchRun) -> bool,
    ) -> Result<bool, String> {
        let mut runs = self.suite(suite).kept.lock().unwrap();
        let left: Vec<CodeBenchRun> = runs.iter().filter(|r| !gone(r)).cloned().collect();
        if left.len() == runs.len() {
            return Ok(false);
        }
        // Kept only once it is on disk: a run that comes back after a
        // restart was not deleted.
        self.write(suite, &left)?;
        *runs = left;
        Ok(true)
    }

    fn save(&self, suite: Suite, results: &[CodeBenchRun]) {
        if let Err(e) = self.write(suite, results) {
            tracing::error!("{e}");
        }
    }

    fn write(&self, suite: Suite, results: &[CodeBenchRun]) -> Result<(), String> {
        let Some(dir) = &self.dir else { return Ok(()) };
        let bytes = serde_json::to_vec_pretty(results).expect("results serialize");
        write_private(dir, suite.results_file(), &bytes)
            .map_err(|e| format!("{} not saved: {e}", suite.results_file()))
    }

    /// A model that failed to load, or whose run failed: a run of its own,
    /// next to the results it has.
    fn note_failure(&self, suite: Suite, model: &str, error: &str, settings: Option<RunSettings>) {
        self.keep(suite, failed_run(model, error, clock::unix_now()), settings);
    }

    /// The runs `model` keeps in `suite`, newest first.
    pub fn runs_of(&self, suite: Suite, model: &str) -> Vec<CodeBenchRun> {
        self.history(suite, None)
            .into_iter()
            .find(|m| m.model == model)
            .map(|m| m.runs)
            .unwrap_or_default()
    }

    /// Each model's runs in `suite`, newest first; `info` says which models
    /// are installed.
    pub fn history(&self, suite: Suite, info: Option<&StrataInfo>) -> Vec<CodeBenchModelRuns> {
        let results = self.suite(suite).kept.lock().unwrap();
        let mut models: Vec<CodeBenchModelRuns> = Vec::new();
        for run in results.iter() {
            match models.iter_mut().find(|m| m.model == run.model) {
                Some(m) => m.runs.push(run.clone()),
                None => models.push(CodeBenchModelRuns {
                    model: run.model.clone(),
                    installed: info.is_some_and(|i| i.models.iter().any(|m| m.id == run.model)),
                    runs: vec![run.clone()],
                }),
            }
        }
        for m in &mut models {
            m.runs
                .sort_by_key(|r| std::cmp::Reverse((ended_or_started(r), r.id)));
        }
        models
    }

    /// The model active before a run over all models, kept for a restart.
    fn set_restore(&self, model: &str) {
        if let Some(dir) = &self.dir
            && let Err(e) = write_private(dir, RESTORE_FILE, model.as_bytes())
        {
            tracing::error!("{RESTORE_FILE} not saved: {e}");
        }
        *self.restore.lock().unwrap() = Some(model.to_string());
    }

    /// The run over all models ended: no model to bring back after a restart.
    fn clear_restore(&self) {
        if let Some(dir) = &self.dir {
            let _ = std::fs::remove_file(dir.join(RESTORE_FILE));
        }
        *self.restore.lock().unwrap() = None;
    }

    fn restore_model(&self) -> Option<String> {
        self.restore.lock().unwrap().clone()
    }

    /// The run over all models of `suite` for the card, or `None` when none
    /// was started.
    fn all_progress(&self, suite: Suite) -> Option<CodeBenchAll> {
        self.all
            .lock()
            .unwrap()
            .as_ref()
            .filter(|all| all.suite == suite)
            .map(|all| all.api.clone())
    }

    fn mark_task(&self, suite: Suite, task: usize) {
        if let Some(all) = self.all.lock().unwrap().as_mut()
            && all.suite == suite
        {
            all.api.task = task;
        }
    }
}

/// Whether `run` is the run `record` graded.
fn same_run(run: &CodeBenchRun, record: &GradeRecord) -> bool {
    run.model == record.model && run.started == record.started
}

/// Whether both records are about the same task of the same run.
fn same_grade(a: &GradeRecord, b: &GradeRecord) -> bool {
    a.suite == b.suite && a.model == b.model && a.started == b.started && a.task == b.task
}

/// The key that keeps one task of one run from being graded twice at once.
fn grade_key(suite: Suite, model: &str, started: u64, task: &str) -> String {
    format!("{}:{model}:{started}:{task}", suite.text())
}

/// Puts one grade on a run, pinning the judge model of its first grade and
/// noting a later grade another model made.
fn apply_record(run: &mut CodeBenchRun, record: &GradeRecord) {
    if let Some(task) = run.tasks.iter_mut().find(|t| t.name == record.task)
        && task.quality.is_none()
        && task.quality_error.is_none()
    {
        task.quality = record.quality.clone();
        task.quality_error = record.error.clone();
    }
    if let Some(judge) = &record.judge_model {
        match &run.judge_model {
            None => run.judge_model = Some(judge.clone()),
            Some(current) if current != judge => run.judge_mixed = true,
            _ => {}
        }
    }
}

/// When a run ended, or started if it has no end.
pub fn ended_or_started(run: &CodeBenchRun) -> u64 {
    run.ended.unwrap_or(run.started)
}

/// A run of `model` that failed with `error` at `at`, without tasks.
fn failed_run(model: &str, error: &str, at: u64) -> CodeBenchRun {
    CodeBenchRun {
        model: model.to_string(),
        state: CodeBenchState::Failed,
        error: Some(error.to_string()),
        started: at,
        ended: Some(at),
        tasks: vec![],
        at_text: String::new(),
        id: 0,
        settings: None,
        failed_later: None,
        failed_at: None,
        judge_model: None,
        judge_mixed: false,
    }
}

/// Runs as an older proxy kept them, one per model with a later failure
/// noted on it, as runs of their own with ids; whether any changed.
fn from_older(runs: Vec<CodeBenchRun>) -> (Vec<CodeBenchRun>, bool) {
    let mut changed = false;
    let mut next = runs.iter().map(|r| r.id).max().unwrap_or(0) + 1;
    let mut out = Vec::new();
    for mut run in runs {
        if run.id == 0 {
            run.id = next;
            next += 1;
            changed = true;
        }
        if let Some(error) = run.failed_later.take() {
            let at = run
                .failed_at
                .take()
                .unwrap_or_else(|| ended_or_started(&run));
            out.push(CodeBenchRun {
                id: next,
                ..failed_run(&run.model, &error, at)
            });
            next += 1;
            changed = true;
        }
        run.failed_at = None;
        out.push(run);
    }
    (out, changed)
}

/// What `model` runs with: from the PC service now, which a run keeps
/// awake, else from its last report.
async fn settings_now(state: &AppState, model: &str) -> Option<RunSettings> {
    let info = match state.agent().strata().await {
        Some((info, _)) => Some(info),
        None => state.strata.last_info(),
    };
    info.map(|info| run_settings(&info, model, None))
}

pub async fn page(state: &AppState, suite: Suite, fresh: bool) -> CodeBenchPage {
    let problem = match state.cfg().code_bench_url.clone() {
        None => Some(NO_URL.to_string()),
        // While a run goes, `follow` asks the runner already.
        Some(_) if state.code_bench.is_running(suite) => None,
        Some(url) => health(state, &url).await.err(),
    };
    let with_time = |mut run: CodeBenchRun| {
        run.at_text = clock::local_text(ended_or_started(&run));
        run
    };
    // The first render, and the render after a model job ended, read the
    // PC service's report now, not the cached last one: `strata` page
    // fetches keep the cache up mid-request, so two renders of one load
    // can disagree and the client would hydrate a card against a stale
    // copy. A progress poll keeps the report the page took over instead,
    // so a long run does not make the PC service rescan its model store
    // every few seconds. Falls back to the last report when the service
    // is away.
    let info = if fresh {
        match state.agent().strata().await {
            Some((info, _)) => Some(info),
            None => state.strata.last_info(),
        }
    } else {
        state.strata.last_info()
    };
    let mut history = state.code_bench.history(suite, info.as_ref());
    for m in &mut history {
        m.runs = m.runs.drain(..).map(with_time).collect();
    }
    // By the latest finished run: its score, then its quality (none lowest),
    // then the time it took; models with none last.
    let key = |m: &CodeBenchModelRuns| {
        m.runs
            .iter()
            .find(|r| r.state == CodeBenchState::Done)
            .map(|r| {
                let secs: f64 = r.tasks.iter().filter_map(|t| t.total_secs).sum();
                (r.score(), r.quality(), secs)
            })
    };
    history.sort_by(|a, b| {
        match (key(a), key(b)) {
            (Some((a_tests, a_quality, a_secs)), Some((b_tests, b_quality, b_secs))) => b_tests
                .cmp(&a_tests)
                .then_with(|| match (a_quality, b_quality) {
                    (Some(a), Some(b)) => b.total_cmp(&a),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                })
                .then_with(|| a_secs.total_cmp(&b_secs)),
            (a, b) => b.is_some().cmp(&a.is_some()),
        }
        .then_with(|| a.model.cmp(&b.model))
    });
    let models = info.map(|info| info.models.len()).unwrap_or(0);
    CodeBenchPage {
        problem,
        run: state.code_bench.run_of(suite).map(with_time),
        history,
        all: state.code_bench.all_progress(suite),
        models,
        tasks: task_infos(state, suite),
    }
}

/// Whether the runner answers.
async fn health(state: &AppState, url: &str) -> Result<(), String> {
    let down = || format!("The code-bench container does not answer at {url}.");
    let resp = state
        .probe_client()
        .get(format!("{url}/health"))
        .send()
        .await
        .map_err(|_| down())?;
    if !resp.status().is_success() {
        return Err(down());
    }
    let body: serde_json::Value = resp.json().await.map_err(|_| down())?;
    if body["opencode"].is_null() {
        return Err("opencode is missing in the code-bench container.".into());
    }
    // E.g. its firewall for the agent could not be set.
    if let Some(problem) = body["problem"].as_str() {
        return Err(problem.to_string());
    }
    Ok(())
}

/// Why a start is refused while `suite`'s run goes: every start says it the
/// same way.
fn running_already(suite: Suite) -> String {
    format!(
        "The {} is running already. Start another run once it ends.",
        suite.title()
    )
}

/// Why a start is refused while `suite`'s start is on its way to the runner.
fn starting_already(suite: Suite) -> String {
    format!(
        "The {} is starting already. Start another run once it goes.",
        suite.title()
    )
}

/// Why the PC is woken for a run of `suite`, in the history.
fn wake_by(suite: Suite) -> String {
    format!("for {}", suite.the())
}

/// Why a Strata job cannot start while `suite`'s run goes.
fn strata_job_running(suite: Suite) -> String {
    format!(
        "A Strata job is running. Start {} once it ends.",
        suite.the()
    )
}

const GAMING: &str = "Gaming mode is on.";
const FEWER: &str =
    "A run over all models needs at least two models. Fewer than two installed models are there.";

/// Clears the start guard however `start` ends.
struct Starting<'a>(&'a Mutex<Option<Suite>>);

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        *self.0.lock().unwrap() = None;
    }
}

pub async fn start(state: &std::sync::Arc<AppState>, suite: Suite) -> Result<(), String> {
    let url = state.cfg().code_bench_url.clone().ok_or(NO_URL)?;
    state.code_bench.begin(suite)?;
    let _starting = Starting(&state.code_bench.starting);
    health(state, &url).await?;
    // A run the proxy lost, e.g. by a restart, goes on: follow it again.
    if let Some(why) = follow_lost(state, &url).await {
        return Err(why);
    }
    if state.strata.job_running() {
        return Err(strata_job_running(suite));
    }
    // The extended card refuses a run in gaming mode, as a run over all models
    // does. The code benchmark's single run keeps its own rule.
    if suite == Suite::Extended && crate::strata::page(state).await.gaming {
        return Err(GAMING.into());
    }
    let model = active_model(state).await?;
    hold_learning(state).await?;
    revoke_key(state);
    let key = new_key(state)?;
    state.code_bench.set_suite(suite);
    // After `active_model`, so the limit comes from the speeds the PC service
    // just reported.
    let answer = post_run(state, suite, &url, &model, &key).await;
    let run = match answer {
        Ok(run) => run,
        Err(e) => {
            revoke_key(state);
            lift_learning_hold(state).await;
            return Err(e);
        }
    };
    state.code_bench.set_run(suite, Some(run));
    drop(_starting);
    let state = std::sync::Arc::clone(state);
    tokio::spawn(async move { follow(&state, &url, suite).await });
    Ok(())
}

/// The run's key under Access, its prefix kept so a restart can revoke it.
fn new_key(state: &AppState) -> Result<String, String> {
    let (key, info) = state
        .api_keys
        // opencode works on the model it is told to, under its real name.
        .create(KEY_NAME, ModelName::Show)
        .map_err(|e| match e {
        KeyError::DuplicateName => format!(
            "A key named \"{KEY_NAME}\" exists under Access. Rename it: the code benchmark makes a key of that name for each run."
        ),
        e => e.to_string(),
    })?;
    state.code_bench.set_key(Some(info.prefix));
    Ok(key)
}

/// Starts a run over all installed models: each is activated unless the PC
/// service reports it as active already, and solves the tasks once; the model
/// active before the run goes first and comes back at the end. One key serves
/// the whole run and is revoked then.
pub async fn start_all(state: &Arc<AppState>, suite: Suite) -> Result<(), String> {
    let url = state.cfg().code_bench_url.clone().ok_or(NO_URL)?;
    state.code_bench.begin(suite)?;
    let _starting = Starting(&state.code_bench.starting);
    health(state, &url).await?;
    // A run the proxy lost, e.g. by a restart, goes on: follow it again.
    if let Some(why) = follow_lost(state, &url).await {
        return Err(why);
    }
    let page = crate::strata::page(state).await;
    if page.gaming {
        return Err(GAMING.into());
    }
    if state.strata.job_running() {
        return Err(strata_job_running(suite));
    }
    let info = page.info.ok_or_else(|| {
        String::from(
            "Which models are installed is not known. Open the Strata page while the PC is awake.",
        )
    })?;
    let mut ids: Vec<String> = info.models.iter().map(|m| m.id.clone()).collect();
    if ids.len() < 2 {
        return Err(FEWER.into());
    }
    let restore = info
        .models
        .iter()
        .find(|m| m.active)
        .map(|m| m.id.clone())
        .ok_or_else(|| {
            String::from(
                "Which model is active is not known. Open the Strata page while the PC is awake.",
            )
        })?;
    // The model active now runs first, so it needs no Activate; the others
    // follow in the order the page lists them.
    if let Some(first) = ids.iter().position(|id| *id == restore) {
        let first = ids.remove(first);
        ids.insert(0, first);
    }
    hold_learning(state).await?;
    revoke_key(state);
    let key = new_key(state)?;
    state.code_bench.set_suite(suite);
    state.code_bench.set_restore(&restore);
    state.code_bench.cancelled.store(false, Ordering::SeqCst);
    state.code_bench.holding.send_replace(true);
    *state.code_bench.all.lock().unwrap() = Some(All {
        api: CodeBenchAll {
            models: ids.len(),
            model: 0,
            tasks: suite.tasks().len(),
            task: 0,
            restore: restore.clone(),
        },
        ids,
        suite,
    });
    let state = Arc::clone(state);
    let url = url.clone();
    tokio::spawn(async move {
        // Other keys are held until the run ends, also if it panics.
        let _holding = Holding(&state.code_bench.holding);
        run_all(&state, &url, &key, suite).await;
    });
    Ok(())
}

/// Ends the hold of other keys when dropped.
struct Holding<'a>(&'a watch::Sender<bool>);

impl Drop for Holding<'_> {
    fn drop(&mut self) {
        self.0.send_replace(false);
    }
}

/// Goes through the models in the order the run keeps, the one active at the
/// start first, then brings back the one active before the run. A model that
/// fails to load or whose run fails gets its error row and the run goes on; a
/// Cancel stops it after the model that runs now.
async fn run_all(state: &Arc<AppState>, url: &str, key: &str, suite: Suite) {
    // A person started it: the PC stays awake to its end, also while the
    // tests run or a model loads and no request goes through.
    let _active = ActivityGuard::new(state);
    let ids = {
        let all = state.code_bench.all.lock().unwrap();
        all.as_ref()
            .map(|all| (all.ids.clone(), all.api.restore.clone()))
    };
    let Some((ids, restore)) = ids else {
        return;
    };
    for (n, id) in ids.iter().enumerate() {
        if state.code_bench.cancelled.load(Ordering::SeqCst) {
            break;
        }
        {
            let mut all = state.code_bench.all.lock().unwrap();
            let all = all.as_mut().expect("the run is over all models");
            all.api.model = n + 1;
            all.api.task = 0;
        }
        if let Err(e) = activate(state, id, suite).await {
            state
                .code_bench
                .note_failure(suite, id, &e, settings_now(state, id).await);
            continue;
        }
        if state.code_bench.cancelled.load(Ordering::SeqCst) {
            break;
        }
        if let Err(e) = run_model(state, url, suite, id, key).await {
            state
                .code_bench
                .note_failure(suite, id, &e, settings_now(state, id).await);
            continue;
        }
    }
    bring_back(state, &restore, suite).await;
    lift_learning_hold(state).await;
    *state.code_bench.all.lock().unwrap() = None;
    revoke_key(state);
    state.overview.refresh_now();
}

/// Activates the model active before a run over all models again. A failure is
/// noted under Events: the model's own result row stays as it is.
async fn bring_back(state: &Arc<AppState>, model: &str, suite: Suite) {
    if let Err(e) = activate(state, model, suite).await {
        state.events.record(
            EventKind::StrataJobFailed,
            Some(format!("Activate {model}: {e}")),
        );
    }
    state.code_bench.clear_restore();
}

/// Activates one model through the PC service, waking the PC first, and waits
/// for the job. A model the PC service already reports as active gets no job:
/// it would refuse it. Strata's status poll notes the job's end under Events
/// and clears its guard, as for a job started by hand.
async fn activate(state: &Arc<AppState>, model: &str, suite: Suite) -> Result<(), String> {
    let agent = state.agent();
    if !agent.configured() {
        return Err("The PC is not set up.".into());
    }
    if state.ask_pc(&agent).await.is_none() {
        crate::strata::wake(state, &wake_by(suite)).await?;
    }
    // A job still running, e.g. an Activate from before a proxy restart:
    // the PC service takes no second one, so wait for its end first.
    if agent
        .strata_job()
        .await
        .is_some_and(|job| job.state == StrataJobState::Running)
    {
        let _ = job_end(state, &agent).await;
    }
    // A model that is active already needs no load. Without an answer from the
    // PC service, or without a model it marks as active, the job goes out.
    if active_now(&agent, model).await {
        return Ok(());
    }
    let request = StrataJobRequest::Activate {
        model: model.to_string(),
    };
    agent.start_strata_job(&request).await?;
    state.strata.set_job_running(true);
    state.events.record(
        EventKind::StrataJobStarted,
        Some(format!("Activate {model}")),
    );
    job_end(state, &agent).await
}

/// Holds learning on the PC for the run when an expert profile learns, so
/// the run's prompts teach it nothing; waits for the restart.
async fn hold_learning(state: &AppState) -> Result<(), String> {
    let agent = state.agent();
    crate::expert_learning::hold_for_code_bench(state, async || job_end(state, &agent).await).await
}

/// Lifts the hold of [`hold_learning`] after the run, if it set one.
async fn lift_learning_hold(state: &AppState) {
    let agent = state.agent();
    crate::expert_learning::lift_code_bench_hold(state, async || job_end(state, &agent).await)
        .await;
}

/// Whether the PC service's Strata report marks `model` as the active one.
async fn active_now(agent: &crate::agent::AgentClient, model: &str) -> bool {
    agent
        .strata()
        .await
        .is_some_and(|(info, _)| info.models.iter().any(|m| m.active && m.id == model))
}

/// Waits for the PC service's Strata job to end; whether it succeeded.
async fn job_end(state: &AppState, agent: &crate::agent::AgentClient) -> Result<(), String> {
    let mut missed = 0;
    loop {
        let poll = *state.code_bench.poll.lock().unwrap();
        tokio::time::sleep(poll).await;
        let Some(job) = agent.strata_job().await else {
            missed += 1;
            if missed < LOST_AFTER {
                continue;
            }
            return Err("The PC service stopped answering.".into());
        };
        missed = 0;
        match job.state {
            StrataJobState::Running => {}
            StrataJobState::Done => return Ok(()),
            _ => {
                return Err(job
                    .error
                    .as_deref()
                    .unwrap_or("the model did not load")
                    .to_string());
            }
        }
    }
}

/// A reference solution as the runner takes it, by path: a task's solution
/// travels with the run, so the image holds no copy of it.
fn reference_json(files: Reference) -> serde_json::Value {
    json!(
        files
            .iter()
            .copied()
            .collect::<std::collections::BTreeMap<&str, &str>>()
    )
}

/// Hands the runner the tasks of `suite` for `model` with the run's key, the
/// model's context and the extended suite's own instruction; the run as the
/// runner took it.
async fn post_run(
    state: &AppState,
    suite: Suite,
    url: &str,
    model: &str,
    key: &str,
) -> Result<CodeBenchRun, String> {
    let base = match suite {
        Suite::Code => timeouts::code_bench_task(state),
        Suite::Extended => timeouts::code_bench_extended_task(state),
    }
    .as_secs();
    let tasks: Vec<_> = suite
        .tasks()
        .iter()
        .map(|t| {
            let mut task = json!({
                "name": t.name,
                "title": t.title,
                "language": t.language,
                "timeout_secs": base * u64::from(t.limit_factor),
            });
            match t.kind {
                Kind::Files {
                    example,
                    hidden,
                    reference,
                } => {
                    task["files"] = json!({"TASK.md": t.task, "example_test.py": example});
                    task["hidden_test"] = json!(hidden);
                    // Its solution, for the change's size and the judge; the
                    // image holds no reference of a files task.
                    task["reference"] = reference_json(reference);
                }
                Kind::Repo => {
                    task["kind"] = json!("repo");
                    // The runner's checkout of the same name.
                    task["repo"] = json!(t.name);
                    task["files"] = json!({"TASK.md": t.task});
                }
                Kind::NewRepo { reference } => {
                    task["kind"] = json!("new-repo");
                    // The runner's hidden tests of the same name.
                    task["repo"] = json!(t.name);
                    task["files"] = json!({"TASK.md": t.task});
                    task["reference"] = reference_json(reference);
                }
            }
            if suite == Suite::Extended {
                // Only extended tasks may use the registry relay, and each
                // names the packages it refuses.
                task["registry"] = json!(true);
                task["refused_packages"] = json!(state.code_bench.refused_packages(t));
            }
            task
        })
        .collect();
    // From the PC service's report, so it is known while the PC sleeps;
    // without it the runner leaves opencode's limit out.
    let context = settings_now(state, model).await.and_then(|s| s.context);
    let mut body = json!({
        "model": model,
        "api_key": key,
        "context": context,
        "tasks": tasks,
        // The default for a task without its own; older runners know only it.
        "timeout_secs": base,
    });
    if suite == Suite::Extended {
        // The runner puts it after the shared prompt; a code run has none.
        body["prompt"] = json!(EXTENDED_PROMPT);
    }
    let resp = state
        .probe_client()
        .post(format!("{url}/runs"))
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("The code-bench container does not answer: {e}"))?;
    let code = resp.status();
    let value: serde_json::Value = resp.json().await.unwrap_or_default();
    if !code.is_success() {
        return Err(value["reason"].as_str().map_or_else(
            || format!("The code-bench container answered {code}."),
            String::from,
        ));
    }
    serde_json::from_value::<CodeBenchRun>(value)
        .map_err(|e| format!("The code-bench container answered something unknown: {e}"))
}

/// One model's run inside a run over all models, followed to its end.
async fn run_model(
    state: &Arc<AppState>,
    url: &str,
    suite: Suite,
    model: &str,
    key: &str,
) -> Result<(), String> {
    let run = post_run(state, suite, url, model, key).await?;
    state.code_bench.set_run(suite, Some(run));
    follow_run(state, url, suite, true).await;
    Ok(())
}

/// After a restart: follows a run that went on meanwhile, or revokes the key
/// a run left behind. A run over all models is not resumed; when the run the
/// proxy was following ends, the model active before it comes back.
pub fn resume(state: &Arc<AppState>) {
    let Some(url) = state.cfg().code_bench_url.clone() else {
        return;
    };
    if state.code_bench.key.lock().unwrap().is_none() {
        return;
    }
    // The suite of the run the proxy was following, from the key's time.
    let suite = state.code_bench.last_suite();
    // No run starts until the model is back and the old key revoked.
    state.code_bench.set_starting(Some(suite));
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let _starting = Starting(&state.code_bench.starting);
        let _active = ActivityGuard::new(&state);
        if let Some(run) = current(&state, &url).await
            && run.state == CodeBenchState::Running
        {
            state.code_bench.set_run(suite, Some(run));
            let was_over_all = state.code_bench.restore_model().is_some();
            follow_run(&state, &url, suite, was_over_all).await;
        }
        if let Some(restore) = state.code_bench.restore_model() {
            bring_back(&state, &restore, suite).await;
        }
        lift_learning_hold(&state).await;
        revoke_key(&state);
        state.overview.refresh_now();
    });
}

pub async fn cancel(state: &AppState, suite: Suite) -> Result<(), String> {
    let url = state.cfg().code_bench_url.clone().ok_or(NO_URL)?;
    // A run over all models: stop after the model that runs now, then bring
    // back the model active before the run and revoke the key.
    if state.code_bench.all.lock().unwrap().is_some() {
        state.code_bench.cancelled.store(true, Ordering::SeqCst);
    }
    // Asked of the runner even when the proxy knows of no run: it may have
    // lost one, e.g. by a restart.
    let resp = state
        .probe_client()
        .post(format!("{url}/runs/current/cancel"))
        .send()
        .await
        .map_err(|e| format!("The code-bench container does not answer: {e}"))?;
    // 409: no run, or it ended meanwhile and the next poll notes how. A run
    // over all models is cancelled by its flag, so 409 is fine while one goes.
    if resp.status().as_u16() == 409
        && !state.code_bench.any_running()
        && state.code_bench.all.lock().unwrap().is_none()
    {
        return Err(format!("No {} is running.", suite.title()));
    }
    if !resp.status().is_success() && resp.status().as_u16() != 409 {
        return Err(format!(
            "The code-bench container answered {}.",
            resp.status()
        ));
    }
    Ok(())
}

/// The model the PC service reports as active, now or when it last answered.
async fn active_model(state: &std::sync::Arc<AppState>) -> Result<String, String> {
    let page = crate::strata::page(state).await;
    page.info
        .and_then(|info| info.models.into_iter().find(|m| m.active))
        .map(|m| m.id)
        .ok_or_else(|| {
            "Which model is active is not known. Open the Strata page while the PC is awake.".into()
        })
}

/// Asks the runner for the run until it ends, then revokes its key and keeps
/// the result.
async fn follow(state: &Arc<AppState>, url: &str, suite: Suite) {
    // The PC stays awake to the run's end, also while the tests run.
    let _active = ActivityGuard::new(state);
    follow_run(state, url, suite, false).await;
    lift_learning_hold(state).await;
    revoke_key(state);
    state.overview.refresh_now();
}

/// One run to its end. As part of a run over all models (`in_all`) it keeps a
/// failed run as its error row and leaves the shared key for the whole run.
async fn follow_run(state: &Arc<AppState>, url: &str, suite: Suite, in_all: bool) {
    let mut missed = 0;
    loop {
        let poll = *state.code_bench.poll.lock().unwrap();
        tokio::time::sleep(poll).await;
        let Some(mut run) = current(state, url).await else {
            missed += 1;
            if missed < LOST_AFTER {
                continue;
            }
            let lost = {
                let mut current = state.code_bench.suite(suite).run.lock().unwrap();
                current.as_mut().map(|run| {
                    run.state = CodeBenchState::Failed;
                    run.error = Some("The code-bench container stopped answering.".into());
                    run.ended = Some(clock::unix_now());
                    run.clone()
                })
            };
            if let Some(run) = lost {
                state.code_bench.note_failure(
                    suite,
                    &run.model,
                    run.error.as_deref().unwrap_or_default(),
                    settings_now(state, &run.model).await,
                );
            }
            break;
        };
        missed = 0;
        // The runner's snapshot has no grades; the tasks that ended get theirs
        // from the grades noted so far, and the judge is asked for the rest
        // beside this poll, so a grade never holds up the run's end.
        if matches!(run.state, CodeBenchState::Running | CodeBenchState::Done) {
            carry_grades(&mut run, state.code_bench.run_of(suite).as_ref());
            state.code_bench.apply_grades(suite, &mut run);
        }
        match run.state {
            CodeBenchState::Running => {
                if in_all {
                    state.code_bench.mark_task(
                        suite,
                        run.tasks
                            .iter()
                            .position(|t| t.state == "running")
                            .unwrap_or(0)
                            + 1,
                    );
                }
                state.code_bench.set_run(suite, Some(run.clone()));
                schedule_grades(state, suite, &run);
            }
            CodeBenchState::Done => {
                let settings = settings_now(state, &run.model).await;
                state.code_bench.keep(suite, run.clone(), settings);
                state.code_bench.set_run(suite, None);
                schedule_grades(state, suite, &run);
                break;
            }
            CodeBenchState::Cancelled | CodeBenchState::Failed => {
                if run.state == CodeBenchState::Failed {
                    let why = run.error.clone().unwrap_or_else(|| "the run failed".into());
                    state.code_bench.note_failure(
                        suite,
                        &run.model,
                        &why,
                        settings_now(state, &run.model).await,
                    );
                }
                state.code_bench.set_run(suite, Some(run));
                break;
            }
        }
    }
}

/// Carries the grades and errors an earlier poll of the same run noted onto
/// the runner's snapshot, which holds neither: a task is graded once, however
/// often the proxy asks.
fn carry_grades(run: &mut CodeBenchRun, earlier: Option<&CodeBenchRun>) {
    let Some(earlier) = earlier else {
        return;
    };
    for task in &mut run.tasks {
        if let Some(previous) = earlier.tasks.iter().find(|t| t.name == task.name) {
            task.quality = previous.quality.clone();
            task.quality_error = previous.quality_error.clone();
        }
    }
    if run.judge_model.is_none() {
        run.judge_model = earlier.judge_model.clone();
    }
    if earlier.judge_mixed {
        run.judge_mixed = true;
    }
}

/// Asks the judge about every finished task that has no grade yet, each in a
/// task of its own; the run's end, its key and the next model do not wait for
/// them.
fn schedule_grades(state: &Arc<AppState>, suite: Suite, run: &CodeBenchRun) {
    let cfg = state.cfg();
    if cfg.code_bench_judge_model.is_none() || cfg.code_bench_judge_url.is_none() {
        for task in run
            .tasks
            .iter()
            .filter(|t| judge::finished(t) && t.quality.is_none() && t.quality_error.is_none())
        {
            state.code_bench.merge_grade(
                suite,
                GradeRecord {
                    suite: suite.text().to_string(),
                    model: run.model.clone(),
                    started: run.started,
                    task: task.name.clone(),
                    judge_model: None,
                    quality: None,
                    error: Some(judge::NO_JUDGE.to_string()),
                },
            );
        }
        return;
    }
    for task in run
        .tasks
        .iter()
        .filter(|t| judge::finished(t) && t.quality.is_none() && t.quality_error.is_none())
    {
        let key = grade_key(suite, &run.model, run.started, &task.name);
        if !state.code_bench.start_grading(&key) {
            continue;
        }
        let state = Arc::clone(state);
        let model = run.model.clone();
        let started = run.started;
        let task = task.clone();
        tokio::spawn(async move {
            let (judge_model, result) = judge::grade_task(&state, suite, started, &task).await;
            state.code_bench.finish_grading(&key);
            let record = GradeRecord {
                suite: suite.text().to_string(),
                model,
                started,
                task: task.name.clone(),
                judge_model,
                quality: result.as_ref().ok().cloned(),
                error: result.err(),
            };
            state.code_bench.merge_grade(suite, record);
        });
    }
}

/// A run the proxy lost, e.g. by a restart, goes on: follow it again as the
/// suite it was started with (`last_suite`, from the run the proxy followed
/// last), not as the suite whose start arrives now. Answers why the start
/// stops there.
async fn follow_lost(state: &Arc<AppState>, url: &str) -> Option<String> {
    let run = current(state, url).await?;
    if run.state != CodeBenchState::Running {
        return None;
    }
    let suite = state.code_bench.last_suite();
    state.code_bench.set_run(suite, Some(run));
    let state = Arc::clone(state);
    let url = url.to_string();
    tokio::spawn(async move { follow(&state, &url, suite).await });
    Some(running_already(suite))
}

/// The runner's current run; `None` when it does not answer or had none yet.
async fn current(state: &AppState, url: &str) -> Option<CodeBenchRun> {
    let resp = state
        .probe_client()
        .get(format!("{url}/runs/current"))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<CodeBenchRun>().await.ok()
}

/// Revokes the key the proxy made for the run, also one left over from a run
/// the proxy lost; never a key someone else named alike.
fn revoke_key(state: &AppState) {
    let Some(prefix) = state.code_bench.key.lock().unwrap().clone() else {
        return;
    };
    let ours = state
        .api_keys
        .list()
        .into_iter()
        .find(|k| k.name == KEY_NAME && k.prefix == prefix);
    if let Some(key) = ours
        && let Err(e) = state.api_keys.revoke(&key.name, &key.prefix)
    {
        tracing::error!("Code benchmark key not revoked: {e}");
        return;
    }
    state.code_bench.set_key(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wake_reason_names_the_suite_of_the_run() {
        assert_eq!(wake_by(Suite::Code), "for the code benchmark");
        assert_eq!(wake_by(Suite::Extended), "for the extended code benchmark");
    }

    #[test]
    fn a_second_start_names_the_suite_that_is_starting() {
        let bench = CodeBench::new(None);
        bench.begin(Suite::Extended).unwrap();
        assert_eq!(
            bench.begin(Suite::Code).unwrap_err(),
            "The extended code benchmark is starting already. Start another run once it goes."
        );
    }
}
