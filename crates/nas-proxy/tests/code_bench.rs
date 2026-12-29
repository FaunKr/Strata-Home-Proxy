//! The code benchmark against a simulated runner (tools/code-bench/runner.py):
//! what the proxy sends it, the run's own key, and the kept results.

use crate::common;

use std::{
    sync::{Arc, Mutex, atomic::Ordering},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use common::*;
use serde_json::{Value, json};
use strata_admin_ui::api::CodeBenchState;
use strata_nas_proxy::{
    code_bench,
    code_bench::{KEY_NAME, Suite},
    events::EventKind,
    state::AppState,
};

/// The code benchmark's suite, as the card and the server functions name it.
const SUITE_CODE: [(&str, &str); 1] = [("suite", "code")];
/// The extended code benchmark's suite.
const SUITE_EXTENDED: [(&str, &str); 1] = [("suite", "extended")];

/// The runner as the proxy sees it.
#[derive(Clone, Default)]
struct Runner {
    /// The run bodies as the proxy sent them, in order.
    started: Arc<Mutex<Vec<Value>>>,
    /// What `GET /runs/current` answers.
    current: Arc<Mutex<Option<Value>>>,
    cancels: Arc<Mutex<u32>>,
    starts: Arc<Mutex<u32>>,
    /// Whether `POST /runs/current/cancel` answers 409, as with no run.
    cancel_refused: Arc<Mutex<bool>>,
    /// Why the runner refuses runs, as its `/health` names it.
    problem: Arc<Mutex<Option<String>>>,
    /// The run `POST /runs` starts and answers; a running run with all tasks
    /// done if unset.
    first: Arc<Mutex<Option<Value>>>,
}

/// The judge model the fake's requests name.
const JUDGE_MODEL: &str = "judge-a";
/// The judge's key, which must never reach the runner.
const JUDGE_KEY: &str = "judge-secret";

/// One request the fake judge got.
#[derive(Clone, Debug)]
struct JudgeRequest {
    path: String,
    body: Value,
    authorization: Option<String>,
    user_agent: Option<String>,
    session: Option<String>,
}

/// The judge as the proxy sees it: an OpenAI-compatible service that answers
/// `/v1/models` and `/v1/chat/completions` with a set grade or a set failure
/// and records each request.
#[derive(Clone)]
struct Judge {
    /// The base URL this service answers under.
    addr: Arc<Mutex<String>>,
    requests: Arc<Mutex<Vec<JudgeRequest>>>,
    /// The grade the answer gives each criterion.
    grades: Arc<Mutex<[f64; 5]>>,
    /// Answer every chat request with this status.
    failure: Arc<Mutex<Option<StatusCode>>>,
    /// Answer this text instead of the grades' JSON.
    answer: Arc<Mutex<Option<String>>>,
    /// The ids `/v1/models` lists.
    models: Arc<Mutex<Vec<String>>>,
    /// The authorization headers the `/v1/models` requests carried.
    model_auth: Arc<Mutex<Vec<Option<String>>>>,
    /// The User-Agent headers the `/v1/models` requests carried.
    model_agent: Arc<Mutex<Vec<Option<String>>>>,
    /// Hold every chat request without answering.
    hang: Arc<Mutex<bool>>,
}

impl Default for Judge {
    fn default() -> Self {
        Self {
            addr: Arc::default(),
            requests: Arc::default(),
            grades: Arc::new(Mutex::new([8.0; 5])),
            failure: Arc::default(),
            answer: Arc::default(),
            models: Arc::new(Mutex::new(vec![JUDGE_MODEL.into(), "judge-b".into()])),
            model_auth: Arc::default(),
            model_agent: Arc::default(),
            hang: Arc::default(),
        }
    }
}

/// The criteria's names, in the order the fake answers them.
const JUDGE_CRITERIA: [&str; 5] = [
    "readability",
    "structure",
    "conventions",
    "error handling",
    "scope",
];

/// An answer with `grades` per criterion, as the judge is asked for it.
fn judge_answer(grades: [f64; 5]) -> String {
    let entries: serde_json::Map<String, Value> = JUDGE_CRITERIA
        .iter()
        .zip(grades)
        .map(|(criterion, grade)| {
            (
                criterion.to_string(),
                json!({"grade": grade, "reason": format!("{criterion} is clear")}),
            )
        })
        .collect();
    Value::Object(entries).to_string()
}

fn authorization(headers: &HeaderMap) -> Option<String> {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

fn header(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

async fn judge_models_route(State(j): State<Judge>, headers: HeaderMap) -> Json<Value> {
    j.model_auth.lock().unwrap().push(authorization(&headers));
    j.model_agent
        .lock()
        .unwrap()
        .push(header(&headers, "user-agent"));
    let data: Vec<Value> = j
        .models
        .lock()
        .unwrap()
        .iter()
        .map(|id| json!({"id": id, "object": "model"}))
        .collect();
    Json(json!({"object": "list", "data": data}))
}

async fn judge_chat(
    State(j): State<Judge>,
    uri: Uri,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    j.requests.lock().unwrap().push(JudgeRequest {
        path: uri.path().to_string(),
        body,
        authorization: authorization(&headers),
        user_agent: header(&headers, "user-agent"),
        session: header(&headers, "x-opencode-session"),
    });
    if *j.hang.lock().unwrap() {
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
    if let Some(status) = *j.failure.lock().unwrap() {
        return (
            status,
            Json(json!({"error": {"message": "no grading today"}})),
        )
            .into_response();
    }
    let content = j
        .answer
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_else(|| judge_answer(*j.grades.lock().unwrap()));
    Json(json!({"choices": [{"message": {"role": "assistant", "content": content}}]}))
        .into_response()
}

fn task(name: &str, passed: u32) -> Value {
    json!({"name": name, "title": name, "state": "done", "total_secs": 61.5, "steps": 7,
           "input_tokens": 9000, "output_tokens": 1200, "output_tps": 40.0,
           "passed": passed, "total": 8, "timed_out": false,
           "files": {"roman.py": "def to_roman(n): ..."}, "test_output": "Ran 8 tests", "error": null,
           "diff": "diff --git a/roman.py b/roman.py", "warnings_added": [], "lines_changed": 9,
           "reference_lines_changed": 5, "reference_diff": "--- /dev/null\n+++ b/roman.py"})
}

fn run(model: &str, state: &str) -> Value {
    json!({"id": 1, "model": model, "state": state, "error": null,
           "started": 1_760_000_000u64, "ended": null,
           "tasks": [task("roman", 8), task("csv-summary", 5), task("lru-cache", 0)]})
}

async fn health(State(r): State<Runner>) -> Json<Value> {
    Json(json!({"opencode": "1.19.3", "problem": *r.problem.lock().unwrap()}))
}

async fn start(State(r): State<Runner>, Json(body): Json<Value>) -> Response {
    // Slow enough for a second start to arrive meanwhile.
    tokio::time::sleep(Duration::from_millis(300)).await;
    *r.starts.lock().unwrap() += 1;
    let model = body["model"].as_str().unwrap_or("IQ3_XXS").to_string();
    r.started.lock().unwrap().push(body);
    let running = r
        .first
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_else(|| run(&model, "running"));
    *r.current.lock().unwrap() = Some(running.clone());
    (StatusCode::ACCEPTED, Json(running)).into_response()
}

async fn current(State(r): State<Runner>) -> Response {
    match r.current.lock().unwrap().clone() {
        Some(run) => Json(run).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn cancel(State(r): State<Runner>) -> Response {
    if *r.cancel_refused.lock().unwrap() {
        return (StatusCode::CONFLICT, Json(json!({"reason": "No run yet."}))).into_response();
    }
    *r.cancels.lock().unwrap() += 1;
    let model = r
        .current
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|run| run["model"].as_str())
        .unwrap_or("IQ3_XXS")
        .to_string();
    *r.current.lock().unwrap() = Some(run(&model, "cancelled"));
    (StatusCode::ACCEPTED, Json(run(&model, "cancelled"))).into_response()
}

/// The simulated runner on the net.
async fn runner_server(runner: &Runner) -> String {
    let addr = serve(
        Router::new()
            .route("/health", get(health))
            .route("/runs", post(start))
            .route("/runs/current", get(current))
            .route("/runs/current/cancel", post(cancel))
            .with_state(runner.clone()),
    )
    .await;
    format!("http://{addr}")
}

async fn with_runner() -> (Setup, Runner) {
    // A DATA_DIR per test: tests run side by side in one process.
    let n = NEXT_DIR.fetch_add(1, Ordering::SeqCst);
    let (s, runner, _) = with_runner_kept(&format!("code-bench-{n}")).await;
    (s, runner)
}

static NEXT_DIR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A proxy with a runner and a DATA_DIR of its own; the directory, for the
/// files it writes.
async fn with_runner_kept(name: &str) -> (Setup, Runner, std::path::PathBuf) {
    with_runner_seeded(name, &[]).await
}

/// [`with_runner_kept`], with `files` as the kept results before it starts.
async fn with_runner_seeded(
    name: &str,
    files: &[(&str, &Value)],
) -> (Setup, Runner, std::path::PathBuf) {
    let dir = data_dir(name);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, value) in files {
        std::fs::write(dir.join(file), value.to_string()).unwrap();
    }
    let runner = Runner::default();
    let addr = runner_server(&runner).await;
    let s = setup(true, |c| {
        c.code_bench_url = Some(addr);
        c.data_dir = Some(dir.clone());
    })
    .await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    s.state.code_bench.set_poll(Duration::from_millis(20));
    (s, runner, dir)
}

/// A run over all models needs at least two installed models: the PC reports
/// `ids`, the second active.
async fn with_models(ids: &[&str]) -> (Setup, Runner) {
    let (s, runner) = with_runner().await;
    let mut info = strata_info(true);
    // The second model is active, so the run's restore differs from the first.
    info.info.models = ids
        .iter()
        .enumerate()
        .map(|(i, id)| model(id, Some("qwen"), 81_000_000_000, i == 1))
        .collect();
    *s.pc.strata_info.lock().unwrap() = Some(info);
    (s, runner)
}

/// A proxy with a runner, a judge and a DATA_DIR of its own; the directory,
/// for the files it writes.
async fn with_judge(name: &str) -> (Setup, Runner, Judge, std::path::PathBuf) {
    with_judge_seeded(name, &[]).await
}

/// [`with_judge`], with `files` as the kept results before it starts.
async fn with_judge_seeded(
    name: &str,
    files: &[(&str, &Value)],
) -> (Setup, Runner, Judge, std::path::PathBuf) {
    let dir = data_dir(name);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, value) in files {
        std::fs::write(dir.join(file), value.to_string()).unwrap();
    }
    let runner = Runner::default();
    let runner_url = runner_server(&runner).await;
    let judge = Judge::default();
    let judge_addr = serve(
        Router::new()
            .route("/v1/models", get(judge_models_route))
            .route("/v1/chat/completions", post(judge_chat))
            .route("/openai/v1/chat/completions", post(judge_chat))
            .route("/inference/go/v1/models", get(judge_models_route))
            .route("/inference/go/openai/v1/chat/completions", post(judge_chat))
            .with_state(judge.clone()),
    )
    .await;
    *judge.addr.lock().unwrap() = format!("http://{judge_addr}");
    let s = setup(true, |c| {
        c.code_bench_url = Some(runner_url);
        c.data_dir = Some(dir.clone());
        c.code_bench_judge_url = Some(format!("http://{judge_addr}"));
        c.code_bench_judge_key = Some(JUDGE_KEY.into());
        c.code_bench_judge_model = Some(JUDGE_MODEL.into());
    })
    .await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    s.state.code_bench.set_poll(Duration::from_millis(20));
    (s, runner, judge, dir)
}

/// [`with_judge`] with `ids` installed, the second active.
async fn with_judge_models(name: &str, ids: &[&str]) -> (Setup, Runner, Judge, std::path::PathBuf) {
    let (s, runner, judge, dir) = with_judge_seeded(name, &[]).await;
    let mut info = strata_info(true);
    info.info.models = ids
        .iter()
        .enumerate()
        .map(|(i, id)| model(id, Some("qwen"), 81_000_000_000, i == 1))
        .collect();
    *s.pc.strata_info.lock().unwrap() = Some(info);
    (s, runner, judge, dir)
}

/// A run as the runner would report one for `model`, with `passed` per task
/// and each task's time.
fn done_run(model: &str, passed: [u32; 3], secs: [f64; 3]) -> Value {
    let names = ["roman", "csv-summary", "lru-cache"];
    let tasks = (0..3)
        .map(|i| {
            let mut t = task(names[i], passed[i]);
            t["total_secs"] = json!(secs[i]);
            t
        })
        .collect::<Vec<_>>();
    json!({"id": 1, "model": model, "state": "done", "error": null,
           "started": 1_760_000_000u64, "ended": 1_760_000_100u64, "tasks": tasks})
}

/// `run` with `names` as the earlier tests task `task` broke.
fn with_broken(mut run: Value, task: usize, names: &[&str]) -> Value {
    run["tasks"][task]["broken"] = json!(names);
    run
}

/// The last Activate the PC service was asked for.
fn last_activate(s: &Setup) -> String {
    s.pc.job_bodies
        .lock()
        .unwrap()
        .last()
        .and_then(|b| b["model"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// The last run the runner was asked for.
fn last_run(runner: &Runner) -> String {
    runner
        .started
        .lock()
        .unwrap()
        .last()
        .and_then(|b| b["model"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// Drives one model of a run over all models: ends its Activate job if it gets
/// one, waits for its run, then ends that run.
async fn drive(s: &Setup, runner: &Runner, model: &str) {
    drive_model(s, runner, model, run(model, "done")).await;
}

/// Ends the run that the runner has started for `model` with `final`, and waits
/// until the proxy kept its result.
async fn drive_end(s: &Setup, runner: &Runner, model: &str, end_run: Value) {
    drive_end_in(s, runner, Suite::Code, model, end_run).await;
}

/// [`drive_end`] for `suite`.
async fn drive_end_in(s: &Setup, runner: &Runner, suite: Suite, model: &str, end_run: Value) {
    *runner.current.lock().unwrap() = Some(end_run);
    eventually_for(
        Duration::from_secs(10),
        &format!("result for {model}"),
        || has_result_in(&s.state.code_bench, suite, model),
    )
    .await;
}

/// Drives `model`'s run through the simulated PC: ends its Activate job if it
/// gets one (the model active already gets none), waits for its run to start,
/// then ends that run.
async fn drive_model(s: &Setup, runner: &Runner, model: &str, end_run: Value) {
    drive_model_in(s, runner, Suite::Code, model, end_run).await;
}

/// [`drive_model`] for `suite`.
async fn drive_model_in(s: &Setup, runner: &Runner, suite: Suite, model: &str, end_run: Value) {
    eventually_for(
        Duration::from_secs(10),
        &format!("Activate {model} or its run"),
        || activate_running(s, model) || last_run(runner) == model,
    )
    .await;
    if activate_running(s, model) {
        end_activate(s, model).await;
    }
    eventually_for(
        Duration::from_secs(10),
        &format!("run for {model} started"),
        || last_run(runner) == model,
    )
    .await;
    drive_end_in(s, runner, suite, model, end_run).await;
}

/// A model that does not load: its Activate ends with an error, so the run
/// goes on without a run for it.
async fn drive_load_fail(s: &Setup, model: &str) {
    wait_for_activate(s, model).await;
    s.pc.update_job(|j| {
        j.state = StrataJobState::Failed;
        j.error = Some("the model did not load".into());
    });
}

/// Whether the job that activates `model` runs on the simulated PC.
fn activate_running(s: &Setup, model: &str) -> bool {
    s.pc.strata_job
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|j| j.state == StrataJobState::Running && j.model.as_deref() == Some(model))
}

/// Waits until the job that activates `model` runs on the simulated PC. The
/// request alone is not enough: bringing a model back after its failed load
/// asks for the same model again.
async fn wait_for_activate(s: &Setup, model: &str) {
    eventually_for(
        Duration::from_secs(10),
        &format!("Activate {model}"),
        || activate_running(s, model),
    )
    .await;
}

/// Ends the job that activates `model` once it runs, e.g. the one that brings
/// the active model back after a run over all models. Ending the job before
/// it started would end the one before it instead.
async fn end_activate(s: &Setup, model: &str) {
    wait_for_activate(s, model).await;
    s.pc.update_job(|j| j.state = StrataJobState::Done);
}

fn has_key(s: &Setup) -> bool {
    has_key_state(&s.state)
}

fn has_key_state(state: &Arc<AppState>) -> bool {
    state.api_keys.list().iter().any(|k| k.name == KEY_NAME)
}

/// Whether `model` keeps a result with tasks.
fn has_result(bench: &code_bench::CodeBench, model: &str) -> bool {
    bench
        .runs_of(Suite::Code, model)
        .iter()
        .any(|r| !r.tasks.is_empty())
}

/// Whether `model` keeps a result with tasks in `suite`.
fn has_result_in(bench: &code_bench::CodeBench, suite: Suite, model: &str) -> bool {
    bench
        .runs_of(suite, model)
        .iter()
        .any(|r| !r.tasks.is_empty())
}

/// Whether `model` has only failed runs.
fn only_failed(bench: &code_bench::CodeBench, model: &str) -> bool {
    let runs = bench.runs_of(Suite::Code, model);
    !runs.is_empty() && runs.iter().all(|r| r.state == CodeBenchState::Failed)
}

async fn page(b: &mut Browser) -> Value {
    page_of(b, "code").await
}

/// The card's data for `suite`, as its first render serves it: the model
/// report is asked for, which a progress poll keeps.
async fn page_of(b: &mut Browser, suite: &str) -> Value {
    let resp = b
        .call("code-bench", &[("suite", suite), ("fresh", "true")])
        .await;
    assert_eq!(resp.status(), 200);
    resp.json().await.unwrap()
}

/// The page once task `task` of the running run has its grade; a judge runs
/// beside the poll, so the page can come before its answer.
async fn page_with_running_quality(b: &mut Browser, task: usize) -> Value {
    let mut last = Value::Null;
    for _ in 0..100 {
        last = page(b).await;
        if last["run"]["tasks"][task]["quality"].is_object() {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("task {task} got no grade while the run goes: {last}");
}

#[tokio::test]
async fn needs_a_login() {
    let (s, runner) = with_runner().await;
    let mut b = Browser::new(&s.url);
    for name in ["code-bench-start", "code-bench-cancel"] {
        assert_eq!(b.call(name, &SUITE_CODE).await.status(), 401, "{name}");
    }
    assert_eq!(
        b.call("code-bench", &[("suite", "code"), ("fresh", "true")])
            .await
            .status(),
        401
    );
    assert!(runner.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn without_an_address_there_is_no_code_benchmark() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let v = page(&mut b).await;
    assert!(
        v["problem"].as_str().unwrap().contains("CODE_BENCH_URL"),
        "{v}"
    );
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 400);
}

#[tokio::test]
async fn a_runner_that_does_not_answer_is_a_problem() {
    let s = setup(true, |c| {
        c.code_bench_url = Some("http://127.0.0.1:9".into())
    })
    .await;
    let mut b = logged_in(&s.url).await;
    let v = page(&mut b).await;
    assert!(
        v["problem"].as_str().unwrap().contains("does not answer"),
        "{v}"
    );
}

#[tokio::test]
async fn a_progress_poll_reuses_the_last_model_report() {
    let (s, _runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    // The strata server function takes the report over when the page reads it.
    assert_eq!(b.call("strata", &[]).await.status(), 200);
    assert_eq!(
        s.pc.strata_info_queries.load(Ordering::SeqCst),
        1,
        "the page read asked the PC service"
    );
    // A poll of the card reuses that report: the PC service is not asked
    // to enumerate its models again.
    let resp = b
        .call("code-bench", &[("suite", "code"), ("fresh", "false")])
        .await;
    assert_eq!(resp.status(), 200);
    let poll: Value = resp.json().await.unwrap();
    assert_eq!(poll["models"], 1);
    assert_eq!(
        s.pc.strata_info_queries.load(Ordering::SeqCst),
        1,
        "a poll kept the report the page took over"
    );
    // The render after a model job ended asks the PC service again.
    let resp = b
        .call("code-bench", &[("suite", "code"), ("fresh", "true")])
        .await;
    assert_eq!(resp.status(), 200);
    let fresh: Value = resp.json().await.unwrap();
    assert_eq!(fresh["models"], 1);
    assert_eq!(
        s.pc.strata_info_queries.load(Ordering::SeqCst),
        2,
        "a fresh render asked the PC service"
    );
}

#[tokio::test]
async fn a_run_gets_the_tasks_the_active_model_and_a_key_of_its_own() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    assert_eq!(body["model"], "IQ3_XXS");
    // The suggestion at the assumed speeds: no model has a benchmark.
    assert_eq!(body["timeout_secs"], 3360);
    let tasks = body["tasks"].as_array().unwrap();
    let names: Vec<&str> = tasks.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        ["roman", "csv-summary", "lru-cache", "pc-force-endpoints"]
    );
    // The Rust task in the repo checkout gets twice the time of the others.
    let limits: Vec<u64> = tasks
        .iter()
        .map(|t| t["timeout_secs"].as_u64().unwrap())
        .collect();
    assert_eq!(limits, [3360, 3360, 3360, 6720]);
    let repo = &tasks[3];
    assert_eq!(repo["kind"], "repo", "{repo}");
    assert_eq!(repo["repo"], "pc-force-endpoints", "{repo}");
    assert!(
        repo["files"]["TASK.md"]
            .as_str()
            .unwrap()
            .contains("/sleep/force"),
        "{repo}"
    );
    assert_eq!(repo["files"].as_object().unwrap().len(), 1, "{repo}");
    assert!(repo.get("hidden_test").is_none(), "{repo}");
    for t in &tasks[..3] {
        assert!(t["files"]["TASK.md"].as_str().unwrap().len() > 100, "{t}");
        assert!(t["files"]["example_test.py"].is_string(), "{t}");
        // The hidden tests are not among the files opencode sees.
        assert!(t["files"].get("hidden_test.py").is_none(), "{t}");
        assert!(
            t["hidden_test"].as_str().unwrap().contains("class Hidden"),
            "{t}"
        );
    }
    // The key works for the API while the run lasts.
    let key = body["api_key"].as_str().unwrap();
    assert!(has_key(&s));
    let resp = reqwest::Client::new()
        .post(format!("{}/v1/chat/completions", s.url))
        .bearer_auth(key)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(page(&mut b).await["run"]["state"], "running");
    // A second run waits for the first.
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 400);
}

/// Gives the simulated PC's models these start contexts, in order.
fn set_contexts(s: &Setup, contexts: &[Option<u32>]) {
    let mut info = s.pc.strata_info.lock().unwrap();
    let models = &mut info.as_mut().expect("the PC reports Strata").info.models;
    for (m, context) in models.iter_mut().zip(contexts) {
        m.context = *context;
    }
}

#[tokio::test]
async fn a_run_hands_the_runner_the_active_models_context() {
    let (s, runner) = with_runner().await;
    set_contexts(&s, &[Some(65536)]);
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    assert_eq!(body["context"], 65536);
}

#[tokio::test]
async fn a_model_without_a_reported_context_sends_null() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    assert!(body["context"].is_null(), "{body}");
}

#[tokio::test]
async fn a_run_over_all_models_hands_each_model_its_own_context() {
    let ids = ["IQ3_XXS", "coder-IQ1_M", "swift-IQ2_XS"];
    let contexts = [Some(32768), Some(262144), None];
    let (s, runner) = with_models(&ids).await;
    set_contexts(&s, &contexts);
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    // The model active at the start first, then the others in list order.
    for id in [ids[1], ids[0], ids[2]] {
        drive(&s, &runner, id).await;
    }
    let sent: Vec<(String, Value)> = runner
        .started
        .lock()
        .unwrap()
        .iter()
        .map(|b| {
            (
                b["model"].as_str().unwrap().to_string(),
                b["context"].clone(),
            )
        })
        .collect();
    let expected: Vec<(String, Value)> = vec![
        (ids[1].to_string(), json!(contexts[1])),
        (ids[0].to_string(), json!(contexts[0])),
        (ids[2].to_string(), json!(contexts[2])),
    ];
    assert_eq!(sent, expected);
}

#[tokio::test]
async fn a_finished_run_is_kept_per_model_and_its_key_revoked() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    b.call("code-bench-start", &SUITE_CODE).await;
    *runner.current.lock().unwrap() = Some(run("IQ3_XXS", "done"));
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let v = page(&mut b).await;
    assert!(v["run"].is_null(), "{v}");
    let model = &v["history"][0];
    assert_eq!(model["model"], "IQ3_XXS");
    let result = &model["runs"][0];
    assert_eq!(result["tasks"][1]["passed"], 5);
    assert_eq!(
        result["tasks"][0]["files"]["roman.py"],
        "def to_roman(n): ..."
    );
    assert!(!result["at_text"].as_str().unwrap().is_empty());
    let html = b.page("/admin/benchmarks").await;
    assert!(html.contains("Code benchmark"), "{html}");
    // A column per task; the fourth was not part of the run.
    assert!(
        html.contains("Forced sleep and restart (Rust, this repo)</th>"),
        "{html}"
    );
    assert!(html.contains("<td>13/24</td>"), "{html}");
    assert!(html.contains("8/8"), "{html}");
    assert!(html.contains(r#"<span class="muted">–</span>"#), "{html}");
}

#[tokio::test]
async fn a_repo_task_shows_its_change_and_the_tests_it_broke() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    b.call("code-bench-start", &SUITE_CODE).await;
    let mut end = run("IQ3_XXS", "done");
    let mut repo = task("pc-force-endpoints", 3);
    repo["title"] = json!("Forced sleep and restart (Rust, this repo)");
    repo["kind"] = json!("repo");
    repo["files"] = json!({});
    repo["diff"] = json!("diff --git a/crates/pc-agent/src/lib.rs b/crates/pc-agent/src/lib.rs");
    repo["broken"] = json!(["pc_agent::status_reports_gaming"]);
    end["tasks"].as_array_mut().unwrap().push(repo);
    drive_end(&s, &runner, "IQ3_XXS", end).await;
    let v = page(&mut b).await;
    let repo = &v["history"][0]["runs"][0]["tasks"][3];
    assert!(
        repo["diff"]
            .as_str()
            .unwrap()
            .contains("diff --git a/crates/pc-agent/src/lib.rs"),
        "{v}"
    );
    assert_eq!(repo["broken"][0], "pc_agent::status_reports_gaming", "{v}");
    // The details open in the browser (scripts/ui-check.js); the row has
    // the totals, the broken test taken off.
    let html = b.page("/admin/benchmarks").await;
    assert!(html.contains("<td>15/32</td>"), "{html}");
}

#[tokio::test]
async fn a_task_keeps_the_warnings_it_added_and_its_size_against_the_reference() {
    let (s, runner, dir) = with_runner_kept("code-bench-task-fields").await;
    let mut b = logged_in(&s.url).await;
    b.call("code-bench-start", &SUITE_CODE).await;
    let mut end = run("IQ3_XXS", "done");
    let first = &mut end["tasks"][0];
    first["warnings_added"] =
        json!(["roman.py: F841 local variable `value` is assigned to but never used"]);
    first["lines_changed"] = json!(27);
    first["reference_lines_changed"] = json!(15);
    first["reference_diff"] =
        json!("--- /dev/null\n+++ b/roman.py\n@@ -0,0 +1,2 @@\n+def to_roman(n):\n+    ...\n");
    drive_end(&s, &runner, "IQ3_XXS", end).await;
    let v = page(&mut b).await;
    let kept = &v["history"][0]["runs"][0]["tasks"][0];
    // A files task's change is against an empty folder, kept with its size.
    assert_eq!(kept["diff"], "diff --git a/roman.py b/roman.py", "{v}");
    assert_eq!(
        kept["warnings_added"],
        json!(["roman.py: F841 local variable `value` is assigned to but never used"]),
        "{v}"
    );
    assert_eq!(kept["lines_changed"], 27, "{v}");
    assert_eq!(kept["reference_lines_changed"], 15, "{v}");
    assert!(
        kept["reference_diff"]
            .as_str()
            .unwrap()
            .contains("+def to_roman(n):"),
        "{v}"
    );
    // The results file keeps them, so a restarted proxy shows them too.
    let file = std::fs::read_to_string(dir.join("code-bench.json")).unwrap();
    for field in [
        "\"warnings_added\"",
        "\"lines_changed\"",
        "\"reference_lines_changed\"",
        "\"reference_diff\"",
    ] {
        assert!(file.contains(field), "{field} missing in {file}");
    }
}

#[tokio::test]
async fn a_task_keeps_the_agents_last_message() {
    let (s, runner, dir) = with_runner_kept("code-bench-last-message").await;
    let mut b = logged_in(&s.url).await;
    b.call("code-bench-start", &SUITE_CODE).await;
    let mut end = run("IQ3_XXS", "done");
    end["tasks"][0]["last_message"] = json!("I could not find where the counters are read.");
    drive_end(&s, &runner, "IQ3_XXS", end).await;
    let v = page(&mut b).await;
    assert_eq!(
        v["history"][0]["runs"][0]["tasks"][0]["last_message"],
        "I could not find where the counters are read.",
        "{v}"
    );
    // The results file keeps it, so a restarted proxy shows it too.
    let file = std::fs::read_to_string(dir.join("code-bench.json")).unwrap();
    assert!(
        file.contains("I could not find where the counters are read."),
        "{file}"
    );
}

#[tokio::test]
async fn a_run_sends_each_tasks_reference_solution() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    let tasks = body["tasks"].as_array().unwrap();
    let roman = &tasks[0];
    assert_eq!(roman["language"], "python", "{body}");
    // The reference travels with the run, next to the hidden tests; the image
    // holds no copy of it.
    let reference = roman["reference"]["roman.py"].as_str().unwrap();
    assert!(reference.contains("def to_roman"), "{body}");
    assert!(
        !roman["files"].as_object().unwrap().contains_key("roman.py"),
        "{body}"
    );
    // A repo task's reference is the change of its own checkout, in the image.
    assert_eq!(tasks[3]["language"], "rust", "{body}");
    assert!(tasks[3].get("reference").is_none(), "{body}");
}

#[tokio::test]
async fn cancelling_reaches_the_runner_and_keeps_no_result() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    b.call("code-bench-start", &SUITE_CODE).await;
    assert_eq!(b.call("code-bench-cancel", &SUITE_CODE).await.status(), 200);
    assert_eq!(*runner.cancels.lock().unwrap(), 1);
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let v = page(&mut b).await;
    assert_eq!(v["run"]["state"], "cancelled", "{v}");
    assert_eq!(v["history"], json!([]));
}

#[tokio::test]
async fn a_strata_job_waits_while_a_run_is_starting() {
    let (s, _runner) = with_runner().await;
    let mut a = logged_in(&s.url).await;
    let mut b = Browser {
        base: a.base.clone(),
        cookie: a.cookie.clone(),
    };
    // The runner takes 300 ms to answer the start; the job comes meanwhile.
    let (started, job) = tokio::join!(a.call("code-bench-start", &SUITE_CODE), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        b.call("strata-job", &[("kind", "benchmark")]).await
    });
    assert_eq!(started.status(), 200);
    assert_eq!(job.status(), 400);
}

#[tokio::test]
async fn a_runner_without_its_firewall_is_a_problem() {
    let (s, runner) = with_runner().await;
    *runner.problem.lock().unwrap() = Some("It needs the NET_ADMIN capability.".into());
    let mut b = logged_in(&s.url).await;
    let v = page(&mut b).await;
    assert_eq!(v["problem"], "It needs the NET_ADMIN capability.", "{v}");
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 400);
    assert!(runner.started.lock().unwrap().is_empty());
    assert!(!has_key(&s));
}

#[tokio::test]
async fn a_key_someone_named_alike_stays_and_the_start_says_why() {
    let (s, runner) = with_runner().await;
    let (_, theirs) = s
        .state
        .api_keys
        .create("code benchmark", Default::default())
        .unwrap();
    let mut b = logged_in(&s.url).await;
    let resp = b.call("code-bench-start", &SUITE_CODE).await;
    assert_eq!(resp.status(), 400);
    assert!(resp.text().await.unwrap().contains("Rename it"));
    assert!(
        s.state
            .api_keys
            .list()
            .iter()
            .any(|k| k.prefix == theirs.prefix)
    );
    assert!(runner.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn two_starts_at_once_make_one_run_with_a_working_key() {
    let (s, runner) = with_runner().await;
    let mut a = logged_in(&s.url).await;
    let mut b = Browser {
        base: a.base.clone(),
        cookie: a.cookie.clone(),
    };
    let (first, second) = tokio::join!(
        a.call("code-bench-start", &SUITE_CODE),
        b.call("code-bench-start", &SUITE_CODE)
    );
    let mut codes = [first.status().as_u16(), second.status().as_u16()];
    codes.sort();
    assert_eq!(codes, [200, 400]);
    assert_eq!(*runner.starts.lock().unwrap(), 1);
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    let key = body["api_key"].as_str().unwrap();
    assert_eq!(
        s.state.api_keys.check(key).map(|k| k.name).as_deref(),
        Some(KEY_NAME)
    );
}

#[tokio::test]
async fn a_run_the_proxy_lost_is_followed_again_and_can_be_cancelled() {
    let (s, runner) = with_runner().await;
    // The runner works on a run the proxy does not know, e.g. after a restart.
    *runner.current.lock().unwrap() = Some(run("IQ3_XXS", "running"));
    let mut b = logged_in(&s.url).await;
    let resp = b.call("code-bench-start", &SUITE_CODE).await;
    assert_eq!(resp.status(), 400);
    assert!(resp.text().await.unwrap().contains("running already"));
    assert!(runner.started.lock().unwrap().is_empty());
    assert_eq!(page(&mut b).await["run"]["state"], "running");
    assert_eq!(b.call("code-bench-cancel", &SUITE_CODE).await.status(), 200);
    assert_eq!(*runner.cancels.lock().unwrap(), 1);
}

#[tokio::test]
async fn a_lost_run_of_the_other_suite_is_followed_as_that_suite() {
    let (s, runner, dir) = with_runner_kept("code-bench-lost-suite").await;
    // The extended suite's run was the last the proxy followed.
    std::fs::write(dir.join("code-bench-suite"), "extended").unwrap();
    *runner.current.lock().unwrap() = Some(extended_running_run("IQ3_XXS"));
    let mut b = logged_in(&s.url).await;
    let resp = b.call("code-bench-start", &SUITE_CODE).await;
    assert_eq!(resp.status(), 400);
    let text = resp.text().await.unwrap();
    assert!(
        text.contains("The extended code benchmark is running already"),
        "{text}"
    );
    assert!(runner.started.lock().unwrap().is_empty());
    // Followed under its own suite, not the one the start asked for.
    assert_eq!(page_of(&mut b, "extended").await["run"]["state"], "running");
    assert!(page(&mut b).await["run"].is_null());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn the_update_summary_waits_for_the_code_benchmark() {
    let (s, _runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let resp = b.call("strata-update-summary", &[]).await;
    assert_eq!(resp.status(), 400);
    assert!(
        resp.text()
            .await
            .unwrap()
            .contains("code benchmark is running")
    );
    assert!(s.pc.chat_bodies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_strata_job_and_the_code_benchmark_wait_for_each_other() {
    let (s, _runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let resp = b.call("strata-job", &[("kind", "benchmark")]).await;
    assert_eq!(resp.status(), 400);
    assert!(
        resp.text()
            .await
            .unwrap()
            .contains("code benchmark is running")
    );

    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("strata-job", &[("kind", "benchmark")])
            .await
            .status(),
        200
    );
    let resp = b.call("code-bench-start", &SUITE_CODE).await;
    assert_eq!(resp.status(), 400);
    assert!(resp.text().await.unwrap().contains("Strata job is running"));
    assert!(runner.started.lock().unwrap().is_empty());
}

#[tokio::test]
async fn each_task_gets_the_suggested_or_the_saved_limit() {
    let (s, runner) = with_runner().await;
    {
        let mut report = s.pc.strata_info.lock().unwrap();
        let mut bench = benchmark("IQ3_XXS", "20 Token/s");
        bench.decode_tps = Some(20.0);
        report.as_mut().unwrap().info.benchmarks = vec![bench];
    }
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    // 50 000 / 20 × 2 = 5000 s, up to the full minute.
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    assert_eq!(body["timeout_secs"], 5040);
    b.call("code-bench-cancel", &SUITE_CODE).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;

    assert_eq!(
        save_settings(&mut b, &[("CODE_BENCH_TASK_TIMEOUT_SECS", "45")])
            .await
            .status(),
        200
    );
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let body = runner.started.lock().unwrap().last().cloned().unwrap();
    assert_eq!(body["timeout_secs"], 45);
}

async fn eventually_for(limit: Duration, what: &str, check: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !check() {
        assert!(started.elapsed() < limit, "{what} not reached");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

// --- A run over all models ---

#[tokio::test]
async fn a_run_over_all_models_goes_through_them_and_brings_the_active_one_back() {
    let ids = ["IQ3_XXS", "coder-IQ1_M", "swift-IQ2_XS"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    // The model active at the start runs first and needs no Activate.
    for id in [ids[1], ids[0], ids[2]] {
        drive(&s, &runner, id).await;
    }
    // The model active before the run is activated again at the end.
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    // Each model that needed a load, then the one active before the run.
    let order: Vec<String> =
        s.pc.job_bodies
            .lock()
            .unwrap()
            .iter()
            .map(|b| b["model"].as_str().unwrap().to_string())
            .collect();
    assert_eq!(order, vec![ids[0], ids[2], ids[1]]);
    for id in ids {
        assert!(has_result(&s.state.code_bench, id), "no result for {id}");
    }
    // One key for the whole run, gone at the end.
    assert!(!has_key(&s));
    let v = page(&mut b).await;
    assert!(v["all"].is_null(), "{v}");
}

#[tokio::test]
async fn the_model_active_at_the_start_runs_first() {
    let ids = ["IQ3_XXS", "coder-IQ1_M", "swift-IQ2_XS"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    for id in [ids[1], ids[0], ids[2]] {
        drive(&s, &runner, id).await;
    }
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let ran: Vec<String> = runner
        .started
        .lock()
        .unwrap()
        .iter()
        .map(|b| b["model"].as_str().unwrap().to_string())
        .collect();
    // The model active at the start, then the others in list order.
    assert_eq!(ran, vec![ids[1], ids[0], ids[2]]);
}

#[tokio::test]
async fn the_active_model_runs_without_an_activate_job() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    eventually_for(Duration::from_secs(10), "run for the active model", || {
        last_run(&runner) == ids[1]
    })
    .await;
    let jobs = s.pc.job_bodies.lock().unwrap().clone();
    assert!(jobs.is_empty(), "the active model got a job: {jobs:?}");
    drive_end(&s, &runner, ids[1], run(ids[1], "done")).await;
    assert!(
        has_result(&s.state.code_bench, ids[1]),
        "no result for the active model"
    );
    // The model that needs a load gets its Activate.
    drive(&s, &runner, ids[0]).await;
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
}

#[tokio::test]
async fn a_skipped_activate_writes_no_event() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    eventually_for(Duration::from_secs(10), "run for the active model", || {
        last_run(&runner) == ids[1]
    })
    .await;
    let started: Vec<String> = s
        .state
        .events
        .recent()
        .into_iter()
        .filter(|e| e.kind == EventKind::StrataJobStarted)
        .filter_map(|e| e.detail)
        .collect();
    assert!(
        !started.iter().any(|d| d.contains(ids[1])),
        "a skipped Activate is an event: {started:?}"
    );
    drive_end(&s, &runner, ids[1], run(ids[1], "done")).await;
    drive(&s, &runner, ids[0]).await;
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
}

#[tokio::test]
async fn a_cancel_during_the_first_model_brings_back_nothing() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    eventually_for(Duration::from_secs(10), "run for the active model", || {
        last_run(&runner) == ids[1]
    })
    .await;
    assert_eq!(b.call("code-bench-cancel", &SUITE_CODE).await.status(), 200);
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let jobs = s.pc.job_bodies.lock().unwrap().clone();
    assert!(jobs.is_empty(), "a job reached the PC: {jobs:?}");
}

#[tokio::test]
async fn bringing_back_a_model_that_is_active_already_starts_no_job() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    // The active model runs first; the other one does not load, so the active
    // model stays the active one until the end.
    drive(&s, &runner, ids[1]).await;
    drive_load_fail(&s, ids[0]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let jobs: Vec<String> =
        s.pc.job_bodies
            .lock()
            .unwrap()
            .iter()
            .map(|b| b["model"].as_str().unwrap().to_string())
            .collect();
    assert_eq!(jobs, vec![ids[0]]);
    let failed: Vec<String> = s
        .state
        .events
        .recent()
        .into_iter()
        .filter(|e| e.kind == EventKind::StrataJobFailed)
        .filter_map(|e| e.detail)
        .collect();
    assert!(
        !failed.iter().any(|d| d.contains(ids[1])),
        "bringing back an active model failed: {failed:?}"
    );
}

#[tokio::test]
async fn without_a_strata_report_the_run_activates_as_before() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    drive(&s, &runner, ids[1]).await;
    // The PC service answers its status, its Strata report not.
    *s.pc.strata_info.lock().unwrap() = None;
    wait_for_activate(&s, ids[0]).await;
    s.pc.update_job(|j| j.state = StrataJobState::Done);
    eventually_for(Duration::from_secs(10), "run for the next model", || {
        last_run(&runner) == ids[0]
    })
    .await;
    drive_end(&s, &runner, ids[0], run(ids[0], "done")).await;
    // The model active before the run comes back as a job too.
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let jobs: Vec<String> =
        s.pc.job_bodies
            .lock()
            .unwrap()
            .iter()
            .map(|b| b["model"].as_str().unwrap().to_string())
            .collect();
    assert_eq!(jobs, vec![ids[0], ids[1]]);
}

#[tokio::test]
async fn a_model_that_does_not_load_gets_a_failed_run_and_the_run_goes_on() {
    let ids = ["IQ3_XXS", "coder-IQ1_M", "swift-IQ2_XS"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    // The model active at the start runs without a load; the next one does not
    // load.
    drive(&s, &runner, ids[1]).await;
    drive_load_fail(&s, ids[0]).await;
    // The failed run for the model that did not load.
    eventually_for(Duration::from_secs(10), "failed run", || {
        only_failed(&s.state.code_bench, ids[0])
    })
    .await;
    drive(&s, &runner, ids[2]).await;
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let v = page(&mut b).await;
    let model = v["history"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["model"] == ids[0])
        .expect("no runs for the model that failed");
    let row = &model["runs"][0];
    assert_eq!(row["state"], "failed", "{row}");
    assert!(
        row["error"].as_str().unwrap().contains("did not load"),
        "{row}"
    );
    // The model without a result comes after the results with tests.
    assert_eq!(
        v["history"].as_array().unwrap().last().unwrap()["model"],
        ids[0]
    );
    let html = b.page("/admin/benchmarks").await;
    assert!(html.contains("No result: "), "{html}");
}

#[tokio::test]
async fn a_model_that_does_not_load_keeps_its_earlier_result_next_to_the_failed_run() {
    let ids = ["IQ3_XXS", "coder-IQ1_M", "swift-IQ2_XS"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    // An earlier run of the first model, which then fails to load in the run
    // over all models. The second model is the active one when that run starts.
    s.pc.set_active_model(ids[0]);
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    drive_end(&s, &runner, ids[0], run(ids[0], "done")).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    s.pc.set_active_model(ids[1]);

    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    drive(&s, &runner, ids[1]).await;
    drive_load_fail(&s, ids[0]).await;
    eventually_for(Duration::from_secs(10), "failure noted", || {
        s.state
            .code_bench
            .runs_of(Suite::Code, ids[0])
            .first()
            .is_some_and(|r| r.state == CodeBenchState::Failed)
    })
    .await;
    drive(&s, &runner, ids[2]).await;
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;

    // The failure is a run of its own; the model's row keeps its result.
    let v = page(&mut b).await;
    let model = v["history"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["model"] == ids[0])
        .unwrap();
    let runs = model["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2, "{v}");
    assert_eq!(runs[0]["state"], "failed", "{v}");
    assert!(
        runs[0]["error"].as_str().unwrap().contains("did not load"),
        "{v}"
    );
    assert_eq!(runs[1]["state"], "done", "{v}");
    assert_eq!(runs[1]["tasks"][0]["passed"], 8, "{v}");
    let html = b.page("/admin/benchmarks").await;
    assert!(html.contains("Last run failed"), "{html}");
}

#[tokio::test]
async fn cancelling_a_run_over_all_models_keeps_finished_results_and_stops_the_rest() {
    let ids = ["IQ3_XXS", "coder-IQ1_M", "swift-IQ2_XS"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    // The model active at the start runs first, without a load.
    drive(&s, &runner, ids[1]).await;
    // The second model is running when it is cancelled.
    end_activate(&s, ids[0]).await;
    eventually_for(Duration::from_secs(10), "run for the next model", || {
        last_run(&runner) == ids[0]
    })
    .await;
    assert_eq!(b.call("code-bench-cancel", &SUITE_CODE).await.status(), 200);
    // The active model is brought back after the cancelled run ends: the run is
    // cancelled, so the model that ran now keeps no result, and the third model
    // never runs. The active model comes back as a new Activate job.
    eventually_for(
        Duration::from_secs(10),
        "the active model asked for again",
        || s.pc.job_bodies.lock().unwrap().len() == 2 && last_activate(&s) == ids[1],
    )
    .await;
    s.pc.update_job(|j| j.state = StrataJobState::Done);
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    // Only the finished model keeps a result; the third model never runs.
    assert!(
        has_result(&s.state.code_bench, ids[1]),
        "the finished result is gone"
    );
    assert!(
        !has_result(&s.state.code_bench, ids[2]),
        "a stopped model has a result"
    );
    assert!(
        !only_failed(&s.state.code_bench, ids[2]),
        "a stopped model got a failed run"
    );
    let order: Vec<String> =
        s.pc.job_bodies
            .lock()
            .unwrap()
            .iter()
            .map(|b| b["model"].as_str().unwrap().to_string())
            .collect();
    assert_eq!(order, vec![ids[0], ids[1]]);

    // The next run over all models starts with the model active now, which
    // needs no load.
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    eventually_for(
        Duration::from_secs(10),
        "the next run's first model",
        || last_run(&runner) == ids[1],
    )
    .await;
}

#[tokio::test]
async fn a_run_over_all_models_is_refused_with_the_reason() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, _runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    // Gaming mode.
    s.pc.gaming.store(true, Ordering::SeqCst);
    let resp = b.call("code-bench-start-all", &SUITE_CODE).await;
    assert_eq!(resp.status(), 400);
    assert!(
        resp.text().await.unwrap().contains("Gaming mode is on."),
        "gaming"
    );
    s.pc.gaming.store(false, Ordering::SeqCst);
    // A Strata job is running.
    *s.pc.strata_job.lock().unwrap() = Some(job(StrataJobKind::Benchmark, StrataJobState::Running));
    let resp = b.call("code-bench-start-all", &SUITE_CODE).await;
    assert_eq!(resp.status(), 400);
    assert!(
        resp.text()
            .await
            .unwrap()
            .contains("A Strata job is running. Start the code benchmark once it ends."),
        "a running job"
    );
    *s.pc.strata_job.lock().unwrap() = None;
    // Fewer than two installed models.
    let only = with_models(&["IQ3_XXS"]).await;
    let mut b = logged_in(&only.0.url).await;
    let resp = b.call("code-bench-start-all", &SUITE_CODE).await;
    assert_eq!(resp.status(), 400);
    assert!(
        resp.text()
            .await
            .unwrap()
            .contains("needs at least two models"),
        "fewer than two"
    );
}

#[tokio::test]
async fn results_are_sorted_by_tests_passed_then_the_time() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    // The model active at the start runs first; the other one passes fewer
    // tests, so it comes last.
    drive_model(
        &s,
        &runner,
        ids[1],
        done_run(ids[1], [6, 6, 0], [40.0, 30.0, 30.0]),
    )
    .await;
    drive_model(
        &s,
        &runner,
        ids[0],
        done_run(ids[0], [4, 5, 0], [100.0, 100.0, 100.0]),
    )
    .await;
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let v = page(&mut b).await;
    let models: Vec<&str> = v["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["model"].as_str().unwrap())
        .collect();
    // More tests passed first.
    assert_eq!(models, vec![ids[1], ids[0]]);
    // Same tests passed: the shorter run first.
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    drive_model(
        &s,
        &runner,
        ids[1],
        done_run(ids[1], [3, 3, 0], [60.0, 60.0, 60.0]),
    )
    .await;
    drive_model(
        &s,
        &runner,
        ids[0],
        done_run(ids[0], [3, 3, 0], [300.0, 100.0, 100.0]),
    )
    .await;
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let v = page(&mut b).await;
    let models: Vec<&str> = v["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["model"].as_str().unwrap())
        .collect();
    assert_eq!(models, vec![ids[1], ids[0]]);
}

#[tokio::test]
async fn broken_earlier_tests_lower_a_models_place() {
    // Each broken earlier test takes one off: 12 - 5 is less than 8.
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    let broken = ["a", "b", "c", "d", "e"];
    drive_model(
        &s,
        &runner,
        ids[1],
        done_run(ids[1], [4, 4, 0], [100.0, 100.0, 100.0]),
    )
    .await;
    drive_model(
        &s,
        &runner,
        ids[0],
        with_broken(done_run(ids[0], [6, 6, 0], [30.0, 30.0, 30.0]), 0, &broken),
    )
    .await;
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let v = page(&mut b).await;
    let models: Vec<&str> = v["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["model"].as_str().unwrap())
        .collect();
    assert_eq!(models, vec![ids[1], ids[0]]);
}

#[tokio::test]
async fn a_run_over_all_models_refuses_a_strata_job_started_by_hand() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    // The model active at the start runs first; the next one is being
    // activated when a job started by hand is refused.
    drive(&s, &runner, ids[1]).await;
    wait_for_activate(&s, ids[0]).await;
    let resp = b.call("strata-job", &[("kind", "benchmark")]).await;
    assert_eq!(resp.status(), 400);
    assert!(
        resp.text()
            .await
            .unwrap()
            .contains("A code benchmark is running. Strata jobs wait until it ends.")
    );
    // Ending the run's job keeps the run going.
    s.pc.update_job(|j| j.state = StrataJobState::Done);
    eventually_for(Duration::from_secs(10), "run for the next model", || {
        last_run(&runner) == ids[0]
    })
    .await;
    b.call("code-bench-cancel", &SUITE_CODE).await;
}

/// A proxy with a runner and `ids` installed (the second active) that keeps
/// its state in a DATA_DIR of its own, for restarts.
async fn with_models_kept(ids: &[&str], name: &str) -> (Setup, Runner, std::path::PathBuf) {
    with_models_kept_from(ids, name, None).await
}

/// `with_models_kept`, with `results` as the kept code-bench.json.
async fn with_models_kept_from(
    ids: &[&str],
    name: &str,
    results: Option<&Value>,
) -> (Setup, Runner, std::path::PathBuf) {
    let dir = data_dir(name);
    if let Some(results) = results {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("code-bench.json"), results.to_string()).unwrap();
    }
    let runner = Runner::default();
    let addr = runner_server(&runner).await;
    let s = setup(true, |c| {
        c.code_bench_url = Some(addr);
        c.data_dir = Some(dir.clone());
    })
    .await;
    let mut info = strata_info(true);
    info.info.models = ids
        .iter()
        .enumerate()
        .map(|(i, id)| model(id, Some("qwen"), 81_000_000_000, i == 1))
        .collect();
    *s.pc.strata_info.lock().unwrap() = Some(info);
    s.state.code_bench.set_poll(Duration::from_millis(20));
    (s, runner, dir)
}

#[tokio::test]
async fn after_a_restart_mid_run_the_current_run_is_followed_and_the_model_brought_back() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner, dir) = with_models_kept(&ids, "code-bench-restart").await;

    // The proxy is mid-run for the first model when it restarts: its key and the
    // model active before the run are in DATA_DIR, and the runner is working on
    // the first model's run.
    let (_, info) = s
        .state
        .api_keys
        .create(KEY_NAME, Default::default())
        .unwrap();
    std::fs::write(dir.join("code-bench-key"), info.prefix).unwrap();
    std::fs::write(dir.join("code-bench-restore"), ids[1]).unwrap();
    *runner.current.lock().unwrap() = Some(run(ids[0], "running"));
    // The run had loaded the first model before the restart.
    s.pc.set_active_model(ids[0]);

    // The proxy starts again with the same DATA_DIR: it follows the run that is
    // still going, keeps its result, brings the model active before the run
    // back and revokes the key. It does not resume the remaining models.
    let restarted = restarted(&s);
    assert!(
        has_key_state(&restarted),
        "the run's key is not kept over the restart"
    );
    code_bench::resume(&restarted);
    // Let the first poll see the run still going, so the proxy follows it; then
    // end that run.
    tokio::time::sleep(Duration::from_millis(100)).await;
    *runner.current.lock().unwrap() = Some(run(ids[0], "done"));
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || {
        !has_key_state(&restarted)
    })
    .await;
    assert!(
        has_result(&restarted.code_bench, ids[0]),
        "the followed run's result is gone"
    );
    assert!(
        !has_result(&restarted.code_bench, ids[1]),
        "a remaining model was resumed"
    );
    let order: Vec<String> =
        s.pc.job_bodies
            .lock()
            .unwrap()
            .iter()
            .map(|b| b["model"].as_str().unwrap().to_string())
            .collect();
    // Only the model active before the run is activated again.
    assert_eq!(order, vec![ids[1]]);
    assert!(
        !dir.join("code-bench-restore").exists(),
        "the model to bring back is kept after the run"
    );
}

#[tokio::test]
async fn a_runner_that_stops_answering_gives_the_model_a_failed_run_and_the_run_goes_on() {
    let ids = ["IQ3_XXS", "coder-IQ1_M", "swift-IQ2_XS"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    // The model active at the start runs first, without a load.
    drive(&s, &runner, ids[1]).await;
    end_activate(&s, ids[0]).await;
    eventually_for(Duration::from_secs(10), "run for the next model", || {
        last_run(&runner) == ids[0]
    })
    .await;
    // The runner forgets the run: the proxy stops asking after a few misses.
    *runner.current.lock().unwrap() = None;
    eventually_for(
        Duration::from_secs(10),
        "failed run for the next model",
        || only_failed(&s.state.code_bench, ids[0]),
    )
    .await;
    drive(&s, &runner, ids[2]).await;
}

// --- Other clients wait during a run over all models ---

/// A chat request with `key`, as any client sends one.
async fn chat_with(url: &str, key: &str) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("{url}/v1/chat/completions"))
        .bearer_auth(key)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
}

/// Starts a run over all models and drives it until the first model's run
/// started; the run's key.
async fn all_models_run_started(runner: &Runner, b: &mut Browser) -> String {
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    // The model active at the start runs first, without an Activate job.
    eventually_for(Duration::from_secs(10), "first run", || {
        !runner.started.lock().unwrap().is_empty()
    })
    .await;
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    body["api_key"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn other_keys_wait_for_a_run_over_all_models_and_its_own_key_passes() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let (other, _) = s
        .state
        .api_keys
        .create("laptop", Default::default())
        .unwrap();
    let mut b = logged_in(&s.url).await;
    let run_key = all_models_run_started(&runner, &mut b).await;

    // The run's own key passes at once.
    assert_eq!(chat_with(&s.url, &run_key).await.status(), 200);
    // Another key's request waits.
    let url = s.url.clone();
    let waiting = tokio::spawn(async move { chat_with(&url, &other).await.status() });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!waiting.is_finished(), "another key's request went through");

    drive_end(&s, &runner, ids[1], run(ids[1], "done")).await;
    drive(&s, &runner, ids[0]).await;
    // Still held while the active model is brought back.
    wait_for_activate(&s, ids[1]).await;
    assert!(!waiting.is_finished(), "released before the run ended");
    s.pc.update_job(|j| j.state = StrataJobState::Done);
    let status = tokio::time::timeout(Duration::from_secs(10), waiting)
        .await
        .expect("still held after the run ended")
        .unwrap();
    assert_eq!(status, 200);
}

#[tokio::test]
async fn a_held_key_gets_the_saved_list_of_models_at_once() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let (other, _) = s
        .state
        .api_keys
        .create("laptop", Default::default())
        .unwrap();
    let list = |key: String| {
        let url = s.url.clone();
        async move {
            reqwest::Client::new()
                .get(format!("{url}/v1/models"))
                .bearer_auth(key)
                .send()
                .await
                .unwrap()
        }
    };
    // Saved while nothing holds the key.
    assert_eq!(list(other.clone()).await.status(), 200);
    let mut b = logged_in(&s.url).await;
    all_models_run_started(&runner, &mut b).await;

    let resp = tokio::time::timeout(Duration::from_secs(1), list(other))
        .await
        .expect("the list waited for the run");
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["x-strata-proxy-status"], "models_saved");
}

#[tokio::test]
async fn a_held_request_answers_as_a_wake_timeout_when_its_time_runs_out() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let (other, _) = s
        .state
        .api_keys
        .create("laptop", Default::default())
        .unwrap();
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        save_settings(&mut b, &[("WAKE_TIMEOUT_SECS", "1")])
            .await
            .status(),
        200
    );
    all_models_run_started(&runner, &mut b).await;
    let started = std::time::Instant::now();
    let resp = chat_with(&s.url, &other).await;
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(resp.status(), 504);
    assert_eq!(resp.headers()["x-strata-proxy-status"], "wake_timeout");
    let body: Value = resp.json().await.unwrap();
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("did not wake in time"),
        "{body}"
    );
}

#[tokio::test]
async fn a_single_run_holds_no_one() {
    let (s, runner) = with_runner().await;
    let (other, _) = s
        .state
        .api_keys
        .create("laptop", Default::default())
        .unwrap();
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let resp = tokio::time::timeout(Duration::from_secs(5), chat_with(&s.url, &other))
        .await
        .expect("held by a single run");
    assert_eq!(resp.status(), 200);
    drive_end(&s, &runner, "IQ3_XXS", run("IQ3_XXS", "done")).await;
}

#[tokio::test]
async fn a_proxy_restarted_during_a_run_over_all_models_holds_no_one() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    all_models_run_started(&runner, &mut b).await;
    let fresh = restarted(&s);
    let (phone, _) = fresh.api_keys.create("phone", Default::default()).unwrap();
    let url = serve_proxy(fresh).await;
    let resp = tokio::time::timeout(Duration::from_secs(5), chat_with(&url, &phone))
        .await
        .expect("held after a restart");
    assert_eq!(resp.status(), 200);
}

#[tokio::test]
async fn the_pc_counts_as_busy_for_a_whole_run_over_all_models() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    // Also while a model loads and no request goes through.
    eventually_for(Duration::from_secs(10), "busy while loading", || {
        s.state.in_flight() > 0
    })
    .await;
    drive(&s, &runner, ids[1]).await;
    drive(&s, &runner, ids[0]).await;
    assert!(s.state.in_flight() > 0, "not busy before the model is back");
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "idle after the run", || {
        s.state.in_flight() == 0
    })
    .await;
}

#[tokio::test]
async fn the_pc_counts_as_busy_for_a_whole_single_run() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    // The tests of the repo task run without a request going through.
    eventually_for(Duration::from_secs(10), "busy during the run", || {
        s.state.in_flight() > 0
    })
    .await;
    drive_end(&s, &runner, "IQ3_XXS", run("IQ3_XXS", "done")).await;
    eventually_for(Duration::from_secs(10), "idle after the run", || {
        s.state.in_flight() == 0
    })
    .await;
}

#[tokio::test]
async fn after_a_restart_during_an_activate_the_model_is_brought_back_once_it_ends() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, _runner, dir) = with_models_kept(&ids, "code-bench-restart-activate").await;
    // The proxy restarts while the first model loads: no run at the runner,
    // and the PC service takes no second job before this one ends.
    let (_, info) = s
        .state
        .api_keys
        .create(KEY_NAME, Default::default())
        .unwrap();
    std::fs::write(dir.join("code-bench-key"), info.prefix).unwrap();
    std::fs::write(dir.join("code-bench-restore"), ids[1]).unwrap();
    // The job that runs is the first model's load; the second one was active
    // before the run.
    let mut running = job(StrataJobKind::Activate, StrataJobState::Running);
    running.model = Some(ids[0].into());
    *s.pc.strata_job.lock().unwrap() = Some(running);
    let restarted = restarted(&s);
    code_bench::resume(&restarted);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        s.pc.job_bodies.lock().unwrap().is_empty(),
        "a second job while the first runs"
    );
    s.pc.update_job(|j| j.state = StrataJobState::Done);
    eventually_for(Duration::from_secs(10), "the model brought back", || {
        last_activate(&s) == ids[1]
    })
    .await;
}

#[tokio::test]
async fn the_runs_key_sees_the_real_model_names_under_the_switch() {
    let (s, runner) = with_runner().await;
    s.state.settings.set("HIDE_MODEL", "true").unwrap();
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    let key = body["api_key"].as_str().unwrap();
    let checked = s.state.api_keys.check(key).unwrap();
    assert_eq!(
        checked.model_name,
        strata_nas_proxy::api_keys::ModelName::Show
    );
}

// --- #367 the code benchmark's history ---

/// How many runs `model` keeps.
fn runs_of(bench: &code_bench::CodeBench, model: &str) -> usize {
    bench
        .history(Suite::Code, None)
        .iter()
        .find(|m| m.model == model)
        .map_or(0, |m| m.runs.len())
}

#[tokio::test]
async fn each_run_is_kept_with_the_settings_it_ran_with() {
    let (s, runner) = with_runner().await;
    let with_env = |value: &str| {
        let mut report = strata_info(true);
        report.info.models[0].env = Some(std::collections::BTreeMap::from([(
            "GGML_X".into(),
            value.into(),
        )]));
        report
    };
    *s.pc.strata_info.lock().unwrap() = Some(with_env("1"));
    let mut b = logged_in(&s.url).await;
    for (n, value) in ["1", "2"].into_iter().enumerate() {
        *s.pc.strata_info.lock().unwrap() = Some(with_env(value));
        assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
        let mut end = run("IQ3_XXS", "done");
        end["ended"] = json!(1_760_000_100u64 + n as u64);
        *runner.current.lock().unwrap() = Some(end);
        eventually_for(Duration::from_secs(10), "run kept", || {
            runs_of(&s.state.code_bench, "IQ3_XXS") == n + 1
        })
        .await;
        eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    }
    let v = page(&mut b).await;
    let runs = v["history"][0]["runs"].as_array().unwrap();
    assert_eq!(runs[0]["settings"]["env"]["GGML_X"], "2", "{v}");
    assert_eq!(runs[1]["settings"]["env"]["GGML_X"], "1", "{v}");
    // The runner calls both runs 1; each kept run has an id of its own.
    assert_ne!(runs[0]["id"], runs[1]["id"], "{v}");
    // The model's row shows the newest; the older one waits under it.
    let html = b.page("/admin/benchmarks").await;
    assert!(html.contains("▸ "), "{html}");
}

/// `n` finished runs of `model`, as an older proxy kept them, the oldest
/// first.
fn older_runs(model: &str, n: u64) -> Vec<Value> {
    (0..n)
        .map(|i| {
            let mut r = run(model, "done");
            r.as_object_mut().unwrap().remove("id");
            r["ended"] = json!(1_750_000_000u64 + i);
            r
        })
        .collect()
}

#[tokio::test]
async fn a_model_keeps_its_last_twenty_runs() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let kept = json!(older_runs(ids[1], 20));
    let (s, runner, dir) = with_models_kept_from(&ids, "code-bench-twenty", Some(&kept)).await;
    let mut b = logged_in(&s.url).await;
    let v = page(&mut b).await;
    assert_eq!(v["history"][0]["runs"].as_array().unwrap().len(), 20, "{v}");
    let oldest = v["history"][0]["runs"][19]["id"].clone();
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let mut end = run(ids[1], "done");
    end["ended"] = json!(1_760_000_100u64);
    *runner.current.lock().unwrap() = Some(end);
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let v = page(&mut b).await;
    let runs = v["history"][0]["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 20, "{v}");
    assert_eq!(runs[0]["ended"], 1_760_000_100u64, "{v}");
    assert!(runs.iter().all(|r| r["id"] != oldest), "{v}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn results_of_an_older_proxy_become_the_first_history() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let mut result = older_runs(ids[0], 1).remove(0);
    result["failed_later"] = json!("the model did not load");
    result["failed_at"] = json!(1_755_000_000u64);
    let error_row = json!({"model": ids[1], "state": "failed", "error": "out of memory",
        "started": 1_754_000_000u64, "ended": 1_754_000_000u64, "tasks": [], "at_text": "",
        "failed_later": null, "failed_at": null, "failed_at_text": ""});
    let kept = json!([result, error_row]);
    let (s, _runner, dir) = with_models_kept_from(&ids, "code-bench-older", Some(&kept)).await;
    let mut b = logged_in(&s.url).await;
    let v = page(&mut b).await;
    let first = v["history"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["model"] == ids[0])
        .unwrap();
    let runs = first["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2, "{v}");
    assert_eq!(runs[0]["state"], "failed", "{v}");
    assert_eq!(runs[0]["error"], "the model did not load", "{v}");
    assert_eq!(runs[0]["ended"], 1_755_000_000u64, "{v}");
    assert_eq!(runs[1]["state"], "done", "{v}");
    assert!(runs[1].get("failed_later").is_none(), "{v}");
    for run in runs {
        assert_eq!(run["settings"], Value::Null, "{v}");
    }
    // The file is written anew, without the notes of the older proxy.
    let file = std::fs::read_to_string(dir.join("code-bench.json")).unwrap();
    assert!(!file.contains("failed_later"), "{file}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_single_run_that_fails_is_kept_with_its_settings() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let mut end = run("IQ3_XXS", "failed");
    end["error"] = json!("opencode crashed");
    end["tasks"] = json!([]);
    *runner.current.lock().unwrap() = Some(end);
    eventually_for(Duration::from_secs(10), "failed run kept", || {
        runs_of(&s.state.code_bench, "IQ3_XXS") == 1
    })
    .await;
    let v = page(&mut b).await;
    let run = &v["history"][0]["runs"][0];
    assert_eq!(run["state"], "failed", "{v}");
    assert_eq!(run["error"], "opencode crashed", "{v}");
    assert!(run["settings"].is_object(), "{v}");
    let html = b.page("/admin/benchmarks").await;
    assert!(html.contains("No result: opencode crashed"), "{html}");
}

#[tokio::test]
async fn runs_of_a_model_no_longer_installed_stay() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let mut kept = older_runs(ids[0], 1);
    kept.extend(older_runs("gone-IQ2_XS", 1));
    let (s, _runner, dir) =
        with_models_kept_from(&ids, "code-bench-uninstalled", Some(&json!(kept))).await;
    let mut b = logged_in(&s.url).await;
    // The benchmarks page reads which models are installed.
    b.page("/admin/benchmarks").await;
    let v = page(&mut b).await;
    let installed = |model: &str| {
        v["history"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["model"] == model)
            .map(|m| m["installed"].clone())
    };
    assert_eq!(installed(ids[0]), Some(json!(true)), "{v}");
    assert_eq!(installed("gone-IQ2_XS"), Some(json!(false)), "{v}");
    let html = b.page("/admin/benchmarks").await;
    assert!(html.contains("Not installed"), "{html}");
    std::fs::remove_dir_all(&dir).unwrap();
}

// --- #368 deleting runs ---

#[tokio::test]
async fn deleting_a_code_run_shows_the_one_before_and_the_last_removes_the_row() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let kept = json!(older_runs(ids[0], 2));
    let (s, _runner, dir) = with_models_kept_from(&ids, "code-bench-delete", Some(&kept)).await;
    let mut b = logged_in(&s.url).await;
    let v = page(&mut b).await;
    let runs = v["history"][0]["runs"].as_array().unwrap().clone();
    assert_eq!(runs.len(), 2, "{v}");
    for (i, run) in runs.iter().enumerate() {
        let id = run["id"].to_string();
        let resp = b
            .call(
                "benchmark-delete-run",
                &[("benchmark", "code"), ("id", &id)],
            )
            .await;
        assert_eq!(resp.status(), 200);
        let v = page(&mut b).await;
        if i == 0 {
            // The run before is the model's latest now.
            assert_eq!(v["history"][0]["runs"][0]["id"], runs[1]["id"], "{v}");
        } else {
            assert_eq!(v["history"], json!([]), "{v}");
        }
    }
    // Gone from the file too.
    let file = std::fs::read_to_string(dir.join("code-bench.json")).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&file).unwrap(), json!([]));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn all_code_runs_of_a_model_no_longer_installed_can_be_deleted_while_the_pc_sleeps() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let mut kept = older_runs(ids[0], 1);
    kept.extend(older_runs("gone-IQ2_XS", 2));
    let (s, _runner, dir) =
        with_models_kept_from(&ids, "code-bench-delete-all", Some(&json!(kept))).await;
    let mut b = logged_in(&s.url).await;
    // The benchmarks page reads which models are installed; the code card of
    // that page may come before it.
    b.page("/admin/benchmarks").await;
    let html = b.page("/admin/benchmarks").await;
    assert_eq!(html.matches("Delete all runs").count(), 1, "{html}");
    s.pc.awake.store(false, Ordering::SeqCst);
    let events_before = own_kinds(&s.state).len();

    let resp = b
        .call(
            "benchmark-delete-model",
            &[("benchmark", "code"), ("model", "gone-IQ2_XS")],
        )
        .await;
    assert_eq!(resp.status(), 200);
    let v = page(&mut b).await;
    let models: Vec<&str> = v["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["model"].as_str().unwrap())
        .collect();
    assert_eq!(models, [ids[0]], "{v}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.pc.wol_packets.load(Ordering::SeqCst), 0);
    assert_eq!(own_kinds(&s.state).len(), events_before);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Deletes all code benchmark runs of `model`: the answer's status and text.
async fn delete_all_code_runs(b: &mut Browser, model: &str) -> (u16, String) {
    let resp = b
        .call(
            "benchmark-delete-model",
            &[("benchmark", "code"), ("model", model)],
        )
        .await;
    (resp.status().as_u16(), resp.text().await.unwrap())
}

#[tokio::test]
async fn deleting_all_code_runs_of_an_installed_model_is_refused() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let kept = json!(older_runs(ids[0], 1));
    let (s, _runner, dir) =
        with_models_kept_from(&ids, "code-bench-delete-installed", Some(&kept)).await;
    let mut b = logged_in(&s.url).await;
    // Before any report the proxy does not know what is installed.
    let (status, text) = delete_all_code_runs(&mut b, ids[0]).await;
    assert_eq!(status, 400);
    assert!(text.contains("not known"), "{text}");
    b.page("/admin/benchmarks").await;
    let (status, text) = delete_all_code_runs(&mut b, ids[0]).await;
    assert_eq!(status, 400);
    assert!(text.contains("is installed"), "{text}");
    let v = page(&mut b).await;
    assert_eq!(v["history"][0]["runs"].as_array().unwrap().len(), 1, "{v}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn code_benchmark_requests_count_toward_the_average() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let key = runner.started.lock().unwrap().first().cloned().unwrap()["api_key"]
        .as_str()
        .unwrap()
        .to_string();
    *s.pc.plug_watts.lock().unwrap() = 300.0;
    s.state.settings.set("SHELLY_URL", &s.plug).unwrap();
    let chunk = |extra: &str| {
        format!(
            r#"data: {{"model": "IQ3_XXS", "choices": [{{"delta": {{"content": "Hi"}}}}]{extra}}}"#
        ) + "\n\n"
    };
    s.pc.set_strata_stream(
        "/v1/chat/completions",
        vec![
            chunk(""),
            chunk(r#", "usage": {"prompt_tokens": 5, "completion_tokens": 40}"#),
            "data: [DONE]\n\n".into(),
        ],
        Duration::from_millis(300),
    );
    // As opencode asks, with the run's own key.
    let body = json!({"stream": true, "messages": []});
    let resp = post_json_to(&s.url, &key, "/v1/chat/completions", body).await;
    assert_eq!(resp.status(), 200);
    resp.text().await.unwrap();
    // The row appears once the request is logged and the plug-sampling
    // loop has taken its two readings. The harness samples every 20 ms, so
    // this takes milliseconds; on a loaded CI runner the whole chain can be
    // starved for seconds (see #226), so the window is wide — the request
    // phase takes about a second, and nextest calls a test slow at 30 s and
    // kills it at 60 s.
    let mut averages = Vec::new();
    for _ in 0..400 {
        averages = s.state.request_energy.averages(30.0, None).await;
        if !averages.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(averages.len(), 1, "{averages:?}");
    assert_eq!(averages[0].model, "IQ3_XXS");
    assert_eq!(averages[0].all_time.unwrap().requests, 1);
}

// --- learned expert profiles ---

fn hold_jobs(s: &Setup) -> Vec<Value> {
    s.pc.job_bodies
        .lock()
        .unwrap()
        .iter()
        .filter(|b| b["kind"] == "hold_learning")
        .cloned()
        .collect()
}

/// Starts a run while a profile learns; the hold job ends as the PC
/// service's would, so the run goes on.
async fn start_while_learning(s: &Setup) -> Browser {
    s.pc.set_expert_learning("IQ3_XXS", "coding", false, 0);
    let b = logged_in(&s.url).await;
    let mut started = Browser {
        base: b.base.clone(),
        cookie: b.cookie.clone(),
    };
    let start =
        tokio::spawn(async move { started.call("code-bench-start", &SUITE_CODE).await.status() });
    eventually("the hold job", || !hold_jobs(s).is_empty()).await;
    s.pc.update_job(|j| j.state = StrataJobState::Done);
    assert_eq!(start.await.unwrap(), 200);
    b
}

#[tokio::test]
async fn code_bench_holds_learning_while_a_profile_learns() {
    let (s, runner) = with_runner().await;
    start_while_learning(&s).await;
    assert_eq!(
        hold_jobs(&s),
        [json!({"kind": "hold_learning", "on": true})]
    );
    // Held before the run's first request.
    assert_eq!(runner.started.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn code_bench_without_learning_sends_no_hold() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    assert_eq!(runner.started.lock().unwrap().len(), 1);
    assert!(hold_jobs(&s).is_empty());
}

#[tokio::test]
async fn code_bench_lifts_the_hold_after_a_cancelled_run() {
    let (s, _runner) = with_runner().await;
    let mut b = start_while_learning(&s).await;
    assert_eq!(b.call("code-bench-cancel", &SUITE_CODE).await.status(), 200);
    eventually("the hold lifted", || hold_jobs(&s).len() == 2).await;
    assert_eq!(
        hold_jobs(&s)[1],
        json!({"kind": "hold_learning", "on": false})
    );
    s.pc.update_job(|j| j.state = StrataJobState::Done);
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
}

// --- #458 the extended code benchmark ---

/// The bookmarks task as the runner reports it after a run.
fn extended_task(passed: u32) -> Value {
    json!({"name": "bookmarks", "title": "Bookmarks HTTP service (Python, new repo)",
           "state": "done", "total_secs": 210.0, "steps": 12,
           "input_tokens": 30_000, "output_tokens": 2_400, "output_tps": 41.0,
           "passed": passed, "total": 8, "timed_out": false,
           "files": {"server.py": "def main():\n    ...\n"},
           "test_output": "8 passed", "error": null, "kind": "new-repo"})
}

/// A finished extended run of `model`.
fn extended_done_run(model: &str, passed: u32) -> Value {
    json!({"id": 1, "model": model, "state": "done", "error": null,
           "started": 1_760_000_000u64, "ended": 1_760_000_100u64,
           "tasks": [extended_task(passed)]})
}

#[tokio::test]
async fn the_extended_benchmark_sends_its_tasks_with_their_limit() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    // Every extended task gets the same limit: 45 min by default.
    assert_eq!(body["timeout_secs"], 2700, "{body}");
    let tasks = body["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 8, "{body}");
    // Four new-repo tasks, each built from its TASK.md.
    for (task, name) in tasks[..4]
        .iter()
        .zip(["bookmarks", "access-log", "cache-proxy", "cron"])
    {
        assert_eq!(task["name"], name, "{task}");
        assert_eq!(task["kind"], "new-repo", "{task}");
        assert_eq!(task["repo"], name, "{task}");
        assert_eq!(task["timeout_secs"], 2700, "{task}");
        // The hidden tests stay in the image.
        assert_eq!(task["files"].as_object().unwrap().len(), 1, "{task}");
        assert!(task.get("hidden_test").is_none(), "{task}");
        assert!(
            task["files"]["TASK.md"].as_str().unwrap().len() > 100,
            "{task}"
        );
    }
    let bookmarks = &tasks[0];
    let brief = bookmarks["files"]["TASK.md"].as_str().unwrap();
    // The brief names the start command the hidden tests use.
    assert!(brief.contains("python3 server.py"), "{brief}");
    // Four repo tasks in existing repositories, each with its checkout in the
    // image and the same limit: two Rust bug fixes, a Python bug fix and a
    // TypeScript feature.
    for (task, (repo, language)) in tasks[4..].iter().zip([
        ("strata-tool-call-counters", "rust"),
        ("toml-recursion-limit", "rust"),
        ("filelock", "python"),
        ("ky", "typescript"),
    ]) {
        assert_eq!(task["name"], repo, "{task}");
        assert_eq!(task["kind"], "repo", "{task}");
        assert_eq!(task["repo"], repo, "{task}");
        assert_eq!(task["language"], language, "{task}");
        assert_eq!(task["timeout_secs"], 2700, "{task}");
        assert_eq!(task["files"].as_object().unwrap().len(), 1, "{task}");
        assert!(
            task["files"]["TASK.md"].as_str().unwrap().len() > 100,
            "{task}"
        );
    }
    // The card knows the tasks and their limit for the table and the dialogs.
    let v = page_of(&mut b, "extended").await;
    assert_eq!(v["tasks"].as_array().unwrap().len(), 8, "{v}");
    assert_eq!(v["tasks"][0]["name"], "bookmarks", "{v}");
    assert_eq!(v["tasks"][0]["limit_secs"], 2700, "{v}");
    // The code benchmark still sends its own four tasks.
    let code = page(&mut b).await;
    assert_eq!(code["tasks"].as_array().unwrap().len(), 4, "{code}");
}

#[tokio::test]
async fn a_new_repo_task_sends_its_language() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    let tasks = body["tasks"].as_array().unwrap();
    for (task, language) in tasks[..4]
        .iter()
        .zip(["python", "python", "typescript", "rust"])
    {
        assert_eq!(task["language"], language, "{task}");
    }
}

#[tokio::test]
async fn a_new_repo_task_sends_its_reference_solution() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    let bookmarks = &body["tasks"][0];
    // The reference travels with the run, for the size and the judge; the
    // image holds only the hidden tests.
    assert!(
        bookmarks["reference"]["server.py"]
            .as_str()
            .unwrap()
            .contains("def "),
        "{bookmarks}"
    );
}

#[tokio::test]
async fn a_new_repo_task_sends_every_file_of_its_reference() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    let tasks_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/code-bench/tasks");
    // A project of several folders and files travels whole, not just its
    // entry point: the size and the judge see all of it.
    for name in ["bookmarks", "access-log", "cache-proxy", "cron"] {
        let task = body["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["name"] == name)
            .unwrap_or_else(|| panic!("no {name} task: {body}"));
        let mut sent: Vec<String> = task["reference"]
            .as_object()
            .unwrap_or_else(|| panic!("{name} has no reference: {task}"))
            .keys()
            .cloned()
            .collect();
        sent.sort();
        assert_eq!(
            sent,
            files_under(&tasks_dir.join(name).join("reference")),
            "{name}"
        );
    }
}

/// Every file under `folder`, as sorted paths relative to it.
fn files_under(folder: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(current) = pending.pop() {
        let entries =
            std::fs::read_dir(&current).unwrap_or_else(|error| panic!("{current:?}: {error}"));
        for entry in entries {
            let path = entry.unwrap().path();
            // prepare_new_repo_task.py leaves Python's caches out of the
            // reference it sends.
            if path.is_dir() {
                if path.file_name() != Some(std::ffi::OsStr::new("__pycache__")) {
                    pending.push(path);
                }
            } else if path.extension() != Some(std::ffi::OsStr::new("pyc")) {
                found.push(
                    path.strip_prefix(folder)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    found.sort();
    found
}

/// The TASK.md an extended run sends for the task `name`.
async fn extended_brief(name: &str) -> String {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    brief_of(&body, name).to_string()
}

#[tokio::test]
async fn the_access_log_brief_names_the_commands_the_checks_run() {
    let brief = extended_brief("access-log").await;
    assert!(brief.contains("python3 -m accesslog"), "{brief}");
    assert!(brief.contains("python3 -m compileall"), "{brief}");
}

#[tokio::test]
async fn the_cache_proxy_brief_names_the_commands_the_checks_run() {
    let brief = extended_brief("cache-proxy").await;
    assert!(brief.contains("tsc -p ."), "{brief}");
    assert!(brief.contains("node dist/server.js"), "{brief}");
}

#[tokio::test]
async fn the_cron_brief_names_the_commands_the_checks_run() {
    let brief = extended_brief("cron").await;
    assert!(brief.contains("cargo build --release"), "{brief}");
    assert!(brief.contains("target/release/cronnext"), "{brief}");
}

/// The TASK.md the run body carries for the task `name`.
fn brief_of<'a>(body: &'a Value, name: &str) -> &'a str {
    body["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["name"] == name)
        .unwrap_or_else(|| panic!("no {name} task: {body}"))["files"]["TASK.md"]
        .as_str()
        .unwrap()
}

#[tokio::test]
async fn the_extended_benchmark_marks_its_tasks_for_the_registry_relay() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    let extended = runner.started.lock().unwrap().last().cloned().unwrap();
    let tasks = extended["tasks"].as_array().unwrap();
    assert!(!tasks.is_empty(), "{extended}");
    for task in tasks {
        assert_eq!(task["registry"], true, "{task}");
        assert!(task["refused_packages"].is_array(), "{task}");
    }
    assert_eq!(
        b.call("code-bench-cancel", &SUITE_EXTENDED).await.status(),
        200
    );
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    // The code benchmark's tasks stay offline: no marker, no refused list.
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let code = runner.started.lock().unwrap().last().cloned().unwrap();
    let tasks = code["tasks"].as_array().unwrap();
    assert!(!tasks.is_empty(), "{code}");
    for task in tasks {
        assert!(task.get("registry").is_none(), "{task}");
        assert!(task.get("refused_packages").is_none(), "{task}");
    }
}

#[tokio::test]
async fn a_tasks_refused_packages_reach_the_run_body_unchanged() {
    let (s, runner) = with_runner().await;
    // The bookmarks task ships none, so the test sets them for it.
    s.state.code_bench.set_refused_packages(
        "bookmarks",
        vec!["requests".to_string(), "toml_parser".to_string()],
    );
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    let extended = runner.started.lock().unwrap().last().cloned().unwrap();
    let tasks = extended["tasks"].as_array().unwrap();
    let bookmarks = tasks
        .iter()
        .find(|task| task["name"] == "bookmarks")
        .unwrap_or_else(|| panic!("no bookmarks task: {extended}"));
    assert_eq!(
        bookmarks["refused_packages"],
        json!(["requests", "toml_parser"]),
        "{extended}"
    );
    assert_eq!(
        b.call("code-bench-cancel", &SUITE_EXTENDED).await.status(),
        200
    );
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
}

#[tokio::test]
async fn the_extended_repo_tasks_refuse_the_packages_their_repo_json_names() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    let body = runner.started.lock().unwrap().last().cloned().unwrap();
    let mut checked = 0;
    for task in body["tasks"].as_array().unwrap() {
        if task["kind"] != "repo" {
            continue;
        }
        let name = task["name"].as_str().unwrap();
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tools/code-bench/tasks")
            .join(name);
        let text = std::fs::read_to_string(folder.join("repo.json"))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let spec: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
        // The list the runner is given is the one the image builds the task
        // from, not a copy that can drift.
        assert_eq!(
            task["refused_packages"], spec["refused_packages"],
            "{name}: {task}"
        );
        checked += 1;
    }
    assert_eq!(checked, 4, "the extended suite's four repo tasks");
    assert_eq!(
        b.call("code-bench-cancel", &SUITE_EXTENDED).await.status(),
        200
    );
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
}

#[tokio::test]
async fn the_extended_prompt_asks_for_code_that_fits_the_codebase() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    let body = runner.started.lock().unwrap().first().cloned().unwrap();
    let prompt = body["prompt"].as_str().unwrap_or_default();
    assert!(
        prompt.contains("fits the conventions of the codebase"),
        "{body}"
    );
    assert!(prompt.contains("clean, readable code"), "{body}");
    assert_eq!(
        b.call("code-bench-cancel", &SUITE_EXTENDED).await.status(),
        200
    );
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;

    // A code benchmark run keeps the prompt it has.
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let body = runner.started.lock().unwrap().last().cloned().unwrap();
    assert!(body.get("prompt").is_none(), "{body}");
}

#[tokio::test]
async fn a_start_is_refused_while_the_other_suite_runs() {
    let (s, runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    let resp = b.call("code-bench-start", &SUITE_CODE).await;
    assert_eq!(resp.status(), 400);
    let text = resp.text().await.unwrap();
    assert!(text.contains("extended code benchmark"), "{text}");
    assert!(text.contains("running already"), "{text}");
    assert_eq!(*runner.starts.lock().unwrap(), 1);

    // The other way round, a run over all models of the other suite included.
    let (s, _runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    let resp = b.call("code-bench-start-all", &SUITE_EXTENDED).await;
    assert_eq!(resp.status(), 400);
    let text = resp.text().await.unwrap();
    assert!(text.contains("The code benchmark is running"), "{text}");
}

#[tokio::test]
async fn a_strata_job_is_refused_with_the_extended_suites_name() {
    let (s, _runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    let resp = b.call("strata-job", &[("kind", "benchmark")]).await;
    assert_eq!(resp.status(), 400);
    let text = resp.text().await.unwrap();
    assert!(
        text.contains("An extended code benchmark is running. Strata jobs wait until it ends."),
        "{text}"
    );
}

#[tokio::test]
async fn an_extended_run_is_named_in_the_update_summarys_wait() {
    let (s, _runner) = with_runner().await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    let resp = b.call("strata-update-summary", &[]).await;
    assert_eq!(resp.status(), 400);
    let text = resp.text().await.unwrap();
    assert!(
        text.contains("An extended code benchmark is running. The summary waits until it ends."),
        "{text}"
    );
    assert!(s.pc.chat_bodies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn cancelling_an_extended_run_that_is_not_running_names_that_suite() {
    let (s, runner) = with_runner().await;
    *runner.cancel_refused.lock().unwrap() = true;
    let mut b = logged_in(&s.url).await;
    let resp = b.call("code-bench-cancel", &SUITE_EXTENDED).await;
    assert_eq!(resp.status(), 400);
    let text = resp.text().await.unwrap();
    assert!(
        text.contains("No extended code benchmark is running."),
        "{text}"
    );
}

#[tokio::test]
async fn extended_runs_are_kept_apart_from_code_benchmark_runs() {
    let (s, runner, dir) = with_runner_kept("code-bench-extended-apart").await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start", &SUITE_EXTENDED).await.status(),
        200
    );
    drive_end_in(
        &s,
        &runner,
        Suite::Extended,
        "IQ3_XXS",
        extended_done_run("IQ3_XXS", 6),
    )
    .await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;

    let code = page(&mut b).await;
    assert_eq!(code["history"], json!([]), "{code}");
    let extended = page_of(&mut b, "extended").await;
    assert_eq!(extended["history"][0]["model"], "IQ3_XXS", "{extended}");
    assert_eq!(
        extended["history"][0]["runs"][0]["tasks"][0]["name"], "bookmarks",
        "{extended}"
    );
    let file = std::fs::read_to_string(dir.join("code-bench-extended.json")).unwrap();
    assert!(file.contains("IQ3_XXS"), "{file}");
    let code_file = std::fs::read_to_string(dir.join("code-bench.json")).unwrap_or_default();
    assert!(!code_file.contains("IQ3_XXS"), "{code_file}");

    // Both cards are on the benchmarks page, each with its task's column.
    let html = b.page("/admin/benchmarks").await;
    assert!(html.contains("Extended code benchmark"), "{html}");
    assert!(html.contains("Run extended benchmark"), "{html}");
    assert!(
        html.contains("Bookmarks HTTP service (Python, new repo)</th>"),
        "{html}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn deleting_an_extended_run_leaves_the_code_runs() {
    let code = json!(older_runs("IQ3_XXS", 1));
    let extended = json!([{
        "model": "IQ3_XXS", "state": "done", "started": 1_760_000_000u64,
        "ended": 1_760_000_100u64, "tasks": [extended_task(5)]
    }]);
    let (s, _runner, dir) = with_runner_seeded(
        "code-bench-extended-delete",
        &[
            ("code-bench.json", &code),
            ("code-bench-extended.json", &extended),
        ],
    )
    .await;
    let mut b = logged_in(&s.url).await;
    let v = page_of(&mut b, "extended").await;
    let id = v["history"][0]["runs"][0]["id"].to_string();
    let resp = b
        .call(
            "benchmark-delete-run",
            &[("benchmark", "extended"), ("id", &id)],
        )
        .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        page_of(&mut b, "extended").await["history"],
        json!([]),
        "the extended run is still there"
    );
    let code = page(&mut b).await;
    assert_eq!(
        code["history"][0]["runs"].as_array().unwrap().len(),
        1,
        "{code}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn an_extended_run_over_all_models_brings_the_previous_model_back() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner) = with_models(&ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_EXTENDED)
            .await
            .status(),
        200
    );
    // The progress names the suite's tasks: eight, with the first running.
    let v = page_of(&mut b, "extended").await;
    assert_eq!(v["all"]["tasks"], 8, "{v}");
    assert!(
        page(&mut b).await["all"].is_null(),
        "the code card shows it too"
    );
    for id in [ids[1], ids[0]] {
        drive_model_in(&s, &runner, Suite::Extended, id, extended_done_run(id, 5)).await;
    }
    // The model active before the run comes back at the end.
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let order: Vec<String> =
        s.pc.job_bodies
            .lock()
            .unwrap()
            .iter()
            .map(|b| b["model"].as_str().unwrap().to_string())
            .collect();
    // The active model runs without a load; the other one loads; the active
    // one comes back.
    assert_eq!(order, vec![ids[0], ids[1]]);
    for id in ids {
        assert!(
            has_result_in(&s.state.code_bench, Suite::Extended, id),
            "no extended result for {id}"
        );
        assert!(
            !has_result_in(&s.state.code_bench, Suite::Code, id),
            "a code result for {id}"
        );
    }
    assert!(page_of(&mut b, "extended").await["all"].is_null());
}

#[tokio::test]
async fn gaming_mode_blocks_an_extended_run() {
    let (s, runner) = with_runner().await;
    s.pc.gaming.store(true, Ordering::SeqCst);
    let mut b = logged_in(&s.url).await;
    let resp = b.call("code-bench-start", &SUITE_EXTENDED).await;
    assert_eq!(resp.status(), 400);
    let text = resp.text().await.unwrap();
    assert!(text.contains("Gaming mode is on."), "{text}");
    assert!(runner.started.lock().unwrap().is_empty());
}

/// An extended run the runner is working on, with its first task running.
fn extended_running_run(model: &str) -> Value {
    let mut task = extended_task(0);
    task["state"] = json!("running");
    json!({"id": 1, "model": model, "state": "running", "error": null,
           "started": 1_760_000_000u64, "ended": null, "tasks": [task]})
}

#[tokio::test]
async fn after_a_restart_an_extended_run_is_kept_in_its_own_suite() {
    let (s, runner, dir) = with_runner_kept("code-bench-extended-restart").await;
    let (_, info) = s
        .state
        .api_keys
        .create(KEY_NAME, Default::default())
        .unwrap();
    std::fs::write(dir.join("code-bench-key"), info.prefix).unwrap();
    // The suite of the run the proxy was following before it restarted.
    std::fs::write(dir.join("code-bench-suite"), "extended").unwrap();
    *runner.current.lock().unwrap() = Some(extended_running_run("IQ3_XXS"));

    let restarted = restarted(&s);
    code_bench::resume(&restarted);
    tokio::time::sleep(Duration::from_millis(100)).await;
    *runner.current.lock().unwrap() = Some(extended_done_run("IQ3_XXS", 8));
    eventually_for(Duration::from_secs(10), "extended result kept", || {
        has_result_in(&restarted.code_bench, Suite::Extended, "IQ3_XXS")
    })
    .await;
    eventually_for(Duration::from_secs(10), "key revoked", || {
        !has_key_state(&restarted)
    })
    .await;
    assert!(
        !has_result_in(&restarted.code_bench, Suite::Code, "IQ3_XXS"),
        "the followed extended run landed in the code benchmark"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

// --- #460 the judge and the quality score ---

/// Whether `suite` keeps a finished run of `model` with every task graded or
/// its reason.
fn all_graded(bench: &code_bench::CodeBench, suite: Suite, model: &str) -> bool {
    bench.runs_of(suite, model).iter().any(|run| {
        run.state == CodeBenchState::Done
            && !run.tasks.is_empty()
            && run
                .tasks
                .iter()
                .all(|t| t.quality.is_some() || t.quality_error.is_some())
    })
}

/// Starts a code benchmark run with the active model, ends it with `end` and
/// waits until the proxy kept it, revoked the run's key and noted each task's
/// grade or why it has none.
async fn run_to_end(s: &Setup, runner: &Runner, b: &mut Browser, end: Value) {
    run_to_end_in(s, runner, b, Suite::Code, end).await;
}

/// [`run_to_end`] for `suite`.
async fn run_to_end_in(s: &Setup, runner: &Runner, b: &mut Browser, suite: Suite, end: Value) {
    let query = match suite {
        Suite::Code => &SUITE_CODE[..],
        Suite::Extended => &SUITE_EXTENDED[..],
    };
    assert_eq!(b.call("code-bench-start", query).await.status(), 200);
    drive_end_in(s, runner, suite, "IQ3_XXS", end).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(s)).await;
    eventually_for(Duration::from_secs(10), "grades noted", || {
        all_graded(&s.state.code_bench, suite, "IQ3_XXS")
    })
    .await;
}

/// A finished run of the active model, graded with `grades`, with `change`
/// applied to its first task; that task as the card shows it.
async fn graded_first_task(name: &str, grades: [f64; 5], change: impl FnOnce(&mut Value)) -> Value {
    let (s, runner, judge, dir) = with_judge(name).await;
    *judge.grades.lock().unwrap() = grades;
    let mut b = logged_in(&s.url).await;
    let mut end = run("IQ3_XXS", "done");
    change(&mut end["tasks"][0]);
    run_to_end(&s, &runner, &mut b, end).await;
    let v = page(&mut b).await;
    std::fs::remove_dir_all(&dir).unwrap();
    v["history"][0]["runs"][0]["tasks"][0].clone()
}

#[tokio::test]
async fn the_judge_grades_each_task_after_it_ends() {
    let (s, runner, judge, dir) = with_judge("judge-each-task").await;
    let mut b = logged_in(&s.url).await;
    // The run starts with one task finished, one running and one waiting:
    // only the finished one is graded while the run still goes.
    let mut running = run("IQ3_XXS", "running");
    running["tasks"][0]["state"] = json!("done");
    running["tasks"][1]["state"] = json!("running");
    running["tasks"][2]["state"] = json!("pending");
    *runner.first.lock().unwrap() = Some(running);
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    eventually_for(Duration::from_secs(10), "the finished task graded", || {
        judge.requests.lock().unwrap().len() == 1
    })
    .await;
    let v = page_with_running_quality(&mut b, 0).await;
    assert_eq!(v["run"]["state"], "running", "{v}");
    assert_eq!(v["run"]["tasks"][0]["quality"]["grade"], 8.0, "{v}");
    assert!(v["run"]["tasks"][1]["quality"].is_null(), "{v}");
    assert!(v["run"]["tasks"][2]["quality"].is_null(), "{v}");

    // The rest end, one of them at the time limit; each is graded once.
    let mut end = run("IQ3_XXS", "done");
    end["tasks"][2]["timed_out"] = json!(true);
    drive_end(&s, &runner, "IQ3_XXS", end).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    eventually_for(Duration::from_secs(10), "the other grades", || {
        judge.requests.lock().unwrap().len() == 3
    })
    .await;
    eventually_for(Duration::from_secs(10), "all tasks graded", || {
        all_graded(&s.state.code_bench, Suite::Code, "IQ3_XXS")
    })
    .await;
    let v = page(&mut b).await;
    let tasks = &v["history"][0]["runs"][0]["tasks"];
    for task in tasks.as_array().unwrap() {
        assert_eq!(task["quality"]["grade"], 8.0, "{v}");
        assert_eq!(task["quality"]["score"], 8.0, "{v}");
        assert!(task["quality_error"].is_null(), "{v}");
    }
    assert_eq!(tasks[2]["timed_out"], true, "{v}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn the_grade_is_the_mean_of_the_five_criteria() {
    let task = graded_first_task("judge-grade-mean", [8.0, 9.0, 7.0, 8.0, 9.0], |_| {}).await;
    // 41 / 5 = 8.2, one decimal.
    assert_eq!(task["quality"]["grade"], 8.2, "{task}");
    assert_eq!(
        task["quality"]["reasons"].as_array().unwrap().len(),
        5,
        "{task}"
    );
}

#[tokio::test]
async fn the_judge_gets_the_brief_the_change_and_the_reference() {
    let (s, runner, judge, dir) = with_judge("judge-sees-everything").await;
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let requests = judge.requests.lock().unwrap().clone();
    assert!(!requests.is_empty());
    let content = requests[0].body["messages"][0]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(content.contains("subtractive form"), "{content}");
    assert!(content.contains("one possible solution"), "{content}");
    assert!(
        content.contains("_T={to_roman(i):i for i in range(1,4000)}"),
        "{content}"
    );
    assert!(
        content.contains("diff --git a/roman.py b/roman.py"),
        "{content}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn the_judge_is_asked_at_temperature_zero() {
    let (s, runner, judge, dir) = with_judge("judge-temperature").await;
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let requests = judge.requests.lock().unwrap().clone();
    let body = &requests[0].body;
    assert_eq!(body["temperature"], 0, "{body}");
    assert_eq!(body["model"], JUDGE_MODEL, "{body}");
    assert_eq!(body["messages"][0]["role"], "system", "{body}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn the_judge_key_is_not_sent_to_the_runner() {
    let (s, runner, judge, dir) = with_judge("judge-key-stays").await;
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let sent = serde_json::to_string(&*runner.started.lock().unwrap()).unwrap();
    assert!(!sent.contains(JUDGE_KEY), "{sent}");
    let requests = judge.requests.lock().unwrap().clone();
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some("Bearer judge-secret")
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn each_added_warning_takes_half_a_point_off() {
    let task = graded_first_task("judge-two-warnings", [8.0; 5], |task| {
        task["warnings_added"] = json!(["a.py: F401 unused", "a.py: F841 unused"]);
        task["lines_changed"] = json!(9);
        task["reference_lines_changed"] = json!(5);
    })
    .await;
    assert_eq!(task["quality"]["score"], 7.0, "{task}");
}

#[tokio::test]
async fn added_warnings_take_at_most_three_points_off() {
    let warnings: Vec<String> = (0..8).map(|i| format!("a.py: E{i:03} warning")).collect();
    let task = graded_first_task("judge-many-warnings", [8.0; 5], |task| {
        task["warnings_added"] = json!(warnings);
        task["lines_changed"] = json!(9);
        task["reference_lines_changed"] = json!(5);
    })
    .await;
    assert_eq!(task["quality"]["score"], 5.0, "{task}");
}

#[tokio::test]
async fn a_change_over_twice_the_reference_takes_one_point_off() {
    let task = graded_first_task("judge-size-two", [8.0; 5], |task| {
        task["lines_changed"] = json!(21);
        task["reference_lines_changed"] = json!(10);
    })
    .await;
    assert_eq!(task["quality"]["size_ratio"], 2.1, "{task}");
    assert_eq!(task["quality"]["score"], 7.0, "{task}");
}

#[tokio::test]
async fn a_change_over_three_times_the_reference_takes_two_points_off() {
    let task = graded_first_task("judge-size-three", [8.0; 5], |task| {
        task["lines_changed"] = json!(31);
        task["reference_lines_changed"] = json!(10);
    })
    .await;
    assert_eq!(task["quality"]["size_ratio"], 3.1, "{task}");
    assert_eq!(task["quality"]["score"], 6.0, "{task}");
}

#[tokio::test]
async fn a_change_smaller_than_the_reference_costs_nothing() {
    let task = graded_first_task("judge-size-small", [8.0; 5], |task| {
        task["lines_changed"] = json!(5);
        task["reference_lines_changed"] = json!(10);
    })
    .await;
    assert_eq!(task["quality"]["size_ratio"], 0.5, "{task}");
    assert_eq!(task["quality"]["score"], 8.0, "{task}");
}

#[tokio::test]
async fn the_quality_score_never_goes_below_zero() {
    let warnings: Vec<String> = (0..10).map(|i| format!("a.py: E{i:03} warning")).collect();
    let task = graded_first_task("judge-floor", [1.0; 5], |task| {
        task["warnings_added"] = json!(warnings);
        task["lines_changed"] = json!(31);
        task["reference_lines_changed"] = json!(10);
    })
    .await;
    assert_eq!(task["quality"]["score"], 0.0, "{task}");
}

#[tokio::test]
async fn a_run_ends_and_its_key_is_revoked_before_its_grades_arrive() {
    let (s, runner, judge, dir) = with_judge("judge-run-before-grades").await;
    *judge.hang.lock().unwrap() = true;
    s.state.code_bench.set_judge_timeouts(
        Duration::from_secs(30),
        Duration::from_secs(30),
        Duration::from_secs(30),
    );
    let mut b = logged_in(&s.url).await;
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    drive_end(&s, &runner, "IQ3_XXS", run("IQ3_XXS", "done")).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    let v = page(&mut b).await;
    let run = &v["history"][0]["runs"][0];
    assert_eq!(run["state"], "done", "{v}");
    for task in run["tasks"].as_array().unwrap() {
        assert!(task["quality"].is_null(), "{v}");
        assert!(task["quality_error"].is_null(), "{v}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_judge_that_never_answers_leaves_an_error_and_the_run_still_ends() {
    let (s, runner, judge, dir) = with_judge("judge-never-answers").await;
    *judge.hang.lock().unwrap() = true;
    s.state.code_bench.set_judge_timeouts(
        Duration::from_millis(100),
        Duration::from_millis(100),
        Duration::from_millis(100),
    );
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let v = page(&mut b).await;
    let run = &v["history"][0]["runs"][0];
    assert_eq!(run["state"], "done", "{v}");
    for task in run["tasks"].as_array().unwrap() {
        assert!(task["quality"].is_null(), "{v}");
        let error = task["quality_error"].as_str().unwrap();
        assert!(error.contains("does not answer"), "{v}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The judge's error on the first task of a run that ends while the judge URL
/// is what `url_from_addr` makes of the fake judge's address.
async fn judge_error_at(name: &str, url_from_addr: impl FnOnce(&str) -> String) -> String {
    let (s, runner, judge, dir) = with_judge(name).await;
    let addr = judge.addr.lock().unwrap().clone();
    s.state
        .settings
        .set("CODE_BENCH_JUDGE_URL", &url_from_addr(&addr))
        .unwrap();
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let v = page(&mut b).await;
    let error = v["history"][0]["runs"][0]["tasks"][0]["quality_error"]
        .as_str()
        .unwrap_or_else(|| panic!("no judge error: {v}"))
        .to_string();
    std::fs::remove_dir_all(&dir).unwrap();
    error
}

#[tokio::test]
async fn a_judge_error_names_why_the_request_failed() {
    // A port nothing listens on: the connection is refused.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let error = judge_error_at("judge-error-cause", |_| format!("http://127.0.0.1:{port}")).await;
    assert!(error.contains("does not answer"), "{error}");
    assert!(error.to_lowercase().contains("refused"), "{error}");
}

#[tokio::test]
async fn an_https_judge_is_reached_over_tls() {
    // The fake judge speaks plain HTTP: a TLS handshake with it fails, where
    // a client without TLS would refuse the https URL before connecting.
    let error = judge_error_at("judge-over-tls", |addr| {
        addr.replacen("http://", "https://", 1)
    })
    .await;
    assert!(!error.contains("scheme is not http"), "{error}");
    assert!(error.contains("corrupt message"), "{error}");
}

#[tokio::test]
async fn the_grade_mean_is_rounded_to_one_decimal() {
    let task = graded_first_task("judge-mean-rounding", [8.0, 8.0, 8.0, 8.0, 8.1], |_| {}).await;
    assert_eq!(task["quality"]["grade"], 8.0, "{task}");
    assert_eq!(task["quality"]["score"], 8.0, "{task}");
}

#[tokio::test]
async fn a_ratio_of_eleven_eighths_shows_one_point_four() {
    let task = graded_first_task("judge-ratio-eleven-eighths", [8.0; 5], |task| {
        task["lines_changed"] = json!(11);
        task["reference_lines_changed"] = json!(8);
    })
    .await;
    assert_eq!(task["quality"]["size_ratio"], 1.4, "{task}");
    assert_eq!(task["quality"]["score"], 8.0, "{task}");
}

#[tokio::test]
async fn a_ratio_of_two_point_zero_four_shows_two_and_costs_nothing() {
    let task = graded_first_task("judge-ratio-two-point-zero-four", [8.0; 5], |task| {
        task["lines_changed"] = json!(102);
        task["reference_lines_changed"] = json!(50);
    })
    .await;
    assert_eq!(task["quality"]["size_ratio"], 2.0, "{task}");
    assert_eq!(task["quality"]["score"], 8.0, "{task}");
}

#[tokio::test]
async fn a_change_exactly_three_times_the_reference_costs_one_point() {
    let task = graded_first_task("judge-exactly-three", [8.0; 5], |task| {
        task["lines_changed"] = json!(30);
        task["reference_lines_changed"] = json!(10);
    })
    .await;
    assert_eq!(task["quality"]["size_ratio"], 3.0, "{task}");
    assert_eq!(task["quality"]["score"], 7.0, "{task}");
}

#[tokio::test]
async fn a_change_exactly_twice_the_reference_costs_nothing() {
    let task = graded_first_task("judge-exactly-two", [8.0; 5], |task| {
        task["lines_changed"] = json!(20);
        task["reference_lines_changed"] = json!(10);
    })
    .await;
    assert_eq!(task["quality"]["size_ratio"], 2.0, "{task}");
    assert_eq!(task["quality"]["score"], 8.0, "{task}");
}

#[tokio::test]
async fn a_new_repo_task_judge_prompt_holds_its_source_files() {
    let (s, runner, judge, dir) = with_judge("judge-new-repo-prompt").await;
    let mut b = logged_in(&s.url).await;
    let mut end = extended_done_run("IQ3_XXS", 7);
    end["tasks"][0]["files"] = json!({
        "server.py": "def main():\n    return 'SERVER_SOURCE'\n",
        "storage.py": "class Store:\n    NAME = 'STORAGE_SOURCE'\n",
    });
    end["tasks"][0]["diff"] = json!("diff --git a/server.py b/server.py\n+DIFF_SOURCE\n");
    run_to_end_in(&s, &runner, &mut b, Suite::Extended, end).await;
    let requests = judge.requests.lock().unwrap().clone();
    assert!(!requests.is_empty());
    let content = requests[0].body["messages"][0]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(content.contains("## server.py"), "{content}");
    assert!(content.contains("SERVER_SOURCE"), "{content}");
    assert!(content.contains("## storage.py"), "{content}");
    assert!(content.contains("STORAGE_SOURCE"), "{content}");
    assert!(!content.contains("DIFF_SOURCE"), "{content}");
    assert!(!content.contains("# The change"), "{content}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_second_judge_model_marks_the_run_not_comparable() {
    let (s, runner, judge, dir) = with_judge("judge-mixed").await;
    let mut b = logged_in(&s.url).await;
    let mut running = run("IQ3_XXS", "running");
    running["tasks"][0]["state"] = json!("done");
    running["tasks"][1]["state"] = json!("running");
    running["tasks"][2]["state"] = json!("pending");
    *runner.first.lock().unwrap() = Some(running);
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    eventually_for(Duration::from_secs(10), "the first grade", || {
        let request = judge.requests.lock().unwrap().first().cloned();
        request.is_some_and(|r| r.body["model"] == JUDGE_MODEL)
    })
    .await;
    eventually_for(Duration::from_secs(10), "the first grade noted", || {
        std::fs::read_to_string(dir.join("code-bench-grades.json"))
            .is_ok_and(|text| text.contains("\"task\": \"roman\"") && text.contains("\"quality\""))
    })
    .await;
    let first = page_with_running_quality(&mut b, 0).await;
    assert_eq!(first["run"]["judge_model"], JUDGE_MODEL, "{first}");

    s.state
        .settings
        .set("CODE_BENCH_JUDGE_MODEL", "judge-b")
        .unwrap();
    drive_end(&s, &runner, "IQ3_XXS", run("IQ3_XXS", "done")).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    eventually_for(Duration::from_secs(10), "all grades", || {
        all_graded(&s.state.code_bench, Suite::Code, "IQ3_XXS")
    })
    .await;
    let v = page(&mut b).await;
    let run = &v["history"][0]["runs"][0];
    assert_eq!(run["judge_model"], JUDGE_MODEL, "{v}");
    assert_eq!(run["judge_mixed"], true, "{v}");
    let requests = judge.requests.lock().unwrap().clone();
    assert!(
        requests.iter().any(|r| r.body["model"] == "judge-b"),
        "{requests:?}"
    );
    let html = b.page("/admin/benchmarks").await;
    assert!(html.contains("other judge, not comparable"), "{html}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn an_opencode_go_judge_uses_the_openai_chat_path() {
    let (s, runner, judge, dir) = with_judge("judge-go-path").await;
    let base = judge.addr.lock().unwrap().clone();
    s.state
        .settings
        .set("CODE_BENCH_JUDGE_URL", &format!("{base}/inference/go"))
        .unwrap();
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let requests = judge.requests.lock().unwrap().clone();
    assert!(!requests.is_empty());
    for request in &requests {
        assert_eq!(
            request.path, "/inference/go/openai/v1/chat/completions",
            "{request:?}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_plain_judge_uses_the_v1_chat_path() {
    let (s, runner, judge, dir) = with_judge("judge-plain-path").await;
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let requests = judge.requests.lock().unwrap().clone();
    assert!(!requests.is_empty());
    for request in &requests {
        assert_eq!(request.path, "/v1/chat/completions", "{request:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn every_judge_request_carries_the_proxy_user_agent() {
    let (s, runner, judge, dir) = with_judge("judge-user-agent").await;
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let expected = format!("strata-home-proxy/{}", env!("CARGO_PKG_VERSION"));
    let requests = judge.requests.lock().unwrap().clone();
    assert!(!requests.is_empty());
    for request in &requests {
        assert_eq!(request.user_agent.as_deref(), Some(expected.as_str()));
    }
    assert_eq!(b.call("judge-models", &[]).await.status(), 200);
    assert_eq!(
        judge.model_agent.lock().unwrap().last().cloned().flatten(),
        Some(expected),
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_chat_call_carries_a_stable_session_per_run_and_task() {
    let (s, runner, judge, dir) = with_judge("judge-session").await;
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let requests = judge.requests.lock().unwrap().clone();
    for task in ["roman", "csv-summary", "lru-cache"] {
        let expected = format!("strata-code-bench-code-1760000000-{task}");
        let found = requests
            .iter()
            .filter(|r| r.session.as_deref() == Some(expected.as_str()))
            .count();
        assert_eq!(found, 1, "{task}: {requests:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_restart_does_not_ask_the_judge_again_for_a_graded_task() {
    let (s, runner, judge, dir) = with_judge("judge-restart").await;
    let mut b = logged_in(&s.url).await;
    let mut running = run("IQ3_XXS", "running");
    running["tasks"][0]["state"] = json!("done");
    running["tasks"][1]["state"] = json!("running");
    running["tasks"][2]["state"] = json!("pending");
    *runner.first.lock().unwrap() = Some(running);
    assert_eq!(b.call("code-bench-start", &SUITE_CODE).await.status(), 200);
    eventually_for(Duration::from_secs(10), "roman graded", || {
        std::fs::read_to_string(dir.join("code-bench-grades.json"))
            .is_ok_and(|text| text.contains("\"task\": \"roman\"") && text.contains("\"quality\""))
    })
    .await;

    let restarted = restarted(&s);
    code_bench::resume(&restarted);
    tokio::time::sleep(Duration::from_millis(100)).await;
    *runner.current.lock().unwrap() = Some(run("IQ3_XXS", "done"));
    eventually_for(Duration::from_secs(10), "key revoked", || {
        !has_key_state(&s.state) && !has_key_state(&restarted)
    })
    .await;
    eventually_for(Duration::from_secs(10), "the other tasks graded", || {
        judge.requests.lock().unwrap().len() >= 3
    })
    .await;
    let roman = judge
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|r| {
            r.body["messages"][0]["content"]
                .as_str()
                .is_some_and(|text| text.contains("subtractive form"))
        })
        .count();
    assert_eq!(roman, 1, "the judge was asked about roman again");
    eventually_for(Duration::from_secs(10), "the restarted run graded", || {
        all_graded(&restarted.code_bench, Suite::Code, "IQ3_XXS")
    })
    .await;
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn without_a_judge_quality_shows_no_score_and_the_run_goes_on() {
    let (s, runner, dir) = with_runner_kept("judge-not-set").await;
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let v = page(&mut b).await;
    let task = &v["history"][0]["runs"][0]["tasks"][0];
    assert!(task["quality"].is_null(), "{v}");
    assert!(
        task["quality_error"]
            .as_str()
            .unwrap()
            .contains("No judge is set"),
        "{v}"
    );
    assert!(v["history"][0]["runs"][0]["judge_model"].is_null(), "{v}");
    let html = b.page("/admin/benchmarks").await;
    assert!(html.contains("<th scope=\"col\">Quality</th>"), "{html}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_failing_judge_leaves_its_error_on_the_task() {
    let (s, runner, judge, dir) = with_judge("judge-fails").await;
    *judge.failure.lock().unwrap() = Some(StatusCode::INTERNAL_SERVER_ERROR);
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let v = page(&mut b).await;
    let run = &v["history"][0]["runs"][0];
    assert_eq!(run["state"], "done", "{v}");
    let error = run["tasks"][0]["quality_error"].as_str().unwrap();
    assert!(error.contains("500"), "{v}");
    assert!(run["tasks"][0]["quality"].is_null(), "{v}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn an_unreadable_judge_answer_leaves_an_error_on_the_task() {
    let (s, runner, judge, dir) = with_judge("judge-unreadable").await;
    *judge.answer.lock().unwrap() = Some("It looks good to me.".into());
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let v = page(&mut b).await;
    let error = v["history"][0]["runs"][0]["tasks"][0]["quality_error"]
        .as_str()
        .unwrap();
    assert!(error.contains("could not be read"), "{v}");
    assert_eq!(v["history"][0]["runs"][0]["state"], "done", "{v}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_run_keeps_its_judge_model() {
    let (s, runner, _judge, dir) = with_judge("judge-model-kept").await;
    let mut b = logged_in(&s.url).await;
    run_to_end(&s, &runner, &mut b, run("IQ3_XXS", "done")).await;
    let v = page(&mut b).await;
    assert_eq!(
        v["history"][0]["runs"][0]["judge_model"], JUDGE_MODEL,
        "{v}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn equal_tests_rank_by_quality_before_time() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let (s, runner, judge, dir) = with_judge_models("judge-rank-quality", &ids).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(
        b.call("code-bench-start-all", &SUITE_CODE).await.status(),
        200
    );
    // The model active at the start runs first: fewer quality points but much
    // faster.
    *judge.grades.lock().unwrap() = [6.0; 5];
    drive_model(
        &s,
        &runner,
        ids[1],
        done_run(ids[1], [3, 3, 0], [30.0, 30.0, 30.0]),
    )
    .await;
    // The run's next model does not wait for its grades; this test changes
    // the judge's grades, so it waits for them itself.
    eventually_for(Duration::from_secs(10), "the first model graded", || {
        all_graded(&s.state.code_bench, Suite::Code, ids[1])
    })
    .await;
    *judge.grades.lock().unwrap() = [8.0; 5];
    drive_model(
        &s,
        &runner,
        ids[0],
        done_run(ids[0], [3, 3, 0], [100.0, 100.0, 100.0]),
    )
    .await;
    end_activate(&s, ids[1]).await;
    eventually_for(Duration::from_secs(10), "key revoked", || !has_key(&s)).await;
    eventually_for(Duration::from_secs(10), "both models graded", || {
        ids.iter()
            .all(|id| all_graded(&s.state.code_bench, Suite::Code, id))
    })
    .await;
    let v = page(&mut b).await;
    let models: Vec<&str> = v["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["model"].as_str().unwrap())
        .collect();
    // Same tests passed: the better quality comes first, though it was slower.
    assert_eq!(models, vec![ids[0], ids[1]], "{v}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn a_run_without_quality_ranks_below_a_graded_one_with_equal_tests() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let mut graded = done_run(ids[0], [3, 3, 0], [300.0, 300.0, 300.0]);
    for task in graded["tasks"].as_array_mut().unwrap() {
        task["quality"] = json!({
            "grade": 7.0,
            "reasons": [],
            "warnings_added": [],
            "size_ratio": 1.0,
            "score": 7.0,
        });
    }
    graded["judge_model"] = json!(JUDGE_MODEL);
    let ungraded = done_run(ids[1], [3, 3, 0], [30.0, 30.0, 30.0]);
    let kept = json!([graded, ungraded]);
    let (s, _runner, dir) = with_models_kept_from(&ids, "judge-rank-missing", Some(&kept)).await;
    let mut b = logged_in(&s.url).await;
    let v = page(&mut b).await;
    let models: Vec<&str> = v["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["model"].as_str().unwrap())
        .collect();
    // The graded run comes first, though it was slower.
    assert_eq!(models, vec![ids[0], ids[1]], "{v}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn older_runs_read_without_quality() {
    let ids = ["IQ3_XXS", "coder-IQ1_M"];
    let kept = json!(older_runs(ids[0], 1));
    let (s, _runner, dir) = with_models_kept_from(&ids, "judge-older-runs", Some(&kept)).await;
    let mut b = logged_in(&s.url).await;
    let v = page(&mut b).await;
    let run = &v["history"][0]["runs"][0];
    assert!(run["quality"].is_null(), "{v}");
    assert!(run["judge_model"].is_null(), "{v}");
    let html = b.page("/admin/benchmarks").await;
    assert!(html.contains("quality-cell"), "{html}");
    assert!(!html.contains("other judge, not comparable"), "{html}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn the_settings_page_offers_the_judges_models() {
    let (s, _runner, judge, dir) = with_judge("judge-models-offered").await;
    let mut b = logged_in(&s.url).await;
    let resp = b.call("judge-models", &[]).await;
    assert_eq!(resp.status(), 200);
    let models: Vec<String> = resp.json().await.unwrap();
    assert_eq!(models, [JUDGE_MODEL, "judge-b"]);
    // The list was asked for with the judge's key.
    assert_eq!(
        judge.model_auth.lock().unwrap().last().unwrap().as_deref(),
        Some("Bearer judge-secret")
    );
    let html = b.page("/admin/strata/connection").await;
    assert!(html.contains("id=\"judge-models\""), "{html}");
    assert!(html.contains("value=\"judge-a\""), "{html}");
    std::fs::remove_dir_all(&dir).unwrap();
}
