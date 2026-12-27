//! Saved conversations through the service's HTTP interface: the switch
//! *Keep conversations across restarts*, what lands in the run configs,
//! the hourly cleanup of the `conversation-spill` folder and the clean stop
//! of Strata while conversations are kept.

use crate::common;

use std::{
    path::PathBuf,
    sync::atomic::Ordering,
    time::{Duration, SystemTime},
};

use common::*;
use serde_json::{Value, json};
use strata_pc_agent::{conversations, managed::Managed, terminal::Terminal};

const PERSIST: &str = "--conversation-spill-persist";
const DIR: &str = "--conversation-spill-dir";

/// The Strata Terminal with IQ3_XXS (served) and coder-IQ1_M, both on the
/// main engine.
fn installed(s: &Setup) -> SetupLeaves {
    let cfg = &s.agent.cfg;
    let leaves = SetupLeaves::terminal(&cfg.strata_home, &cfg.strata_data_dir, "0.2.44");
    leaves.config("iq3_xxs", config("a.gguf"));
    leaves.config("coder-iq1_m", config("b.gguf"));
    let terminal = Terminal::of(cfg);
    let served = leaves.installation().config_path("iq3_xxs");
    s.agent
        .set_managed(Managed {
            strata_start: Some(terminal.program()),
            strata_args: Terminal::serve_args(&served, "0.0.0.0", "8080"),
            strata_processes: Some(terminal.processes()),
            ..Default::default()
        })
        .unwrap();
    s.fake.command(
        "strata.cmd presets",
        FakeCommand {
            lines: lines(&[r#"{"schema_version": 1, "ok": true, "active": null}"#]),
            ..FakeCommand::default()
        },
    );
    engine_keeps(s, true);
    leaves
}

fn config(gguf: &str) -> Value {
    let args = json!(["--native", gguf]);
    json!({"exe": "component:strata-engine", "args": args, "args_written": args,
        "port": 8080, "api_key": "key-0123456789abcdef"})
}

/// Whether the engine program holds the option, as the service's script
/// prints it: an engine of before it, or an Inkling engine, does not.
fn engine_keeps(s: &Setup, takes: bool) {
    s.fake.command(
        "python engine keeps conversations",
        FakeCommand {
            lines: vec![json!({ "keeps_conversations": takes }).to_string()],
            ..FakeCommand::default()
        },
    );
}

/// A run config as the service's own module reads it.
fn run_config(s: &Setup, id: &str) -> Value {
    let model = terminal_folder(s).installation().model(id).unwrap();
    Value::Object(model.fields().clone())
}

fn folder(s: &Setup) -> PathBuf {
    conversations::folder(&s.agent.cfg)
}

fn with_options(s: &Setup, gguf: &str) -> Value {
    json!([
        "--native",
        gguf,
        PERSIST,
        DIR,
        folder(s).display().to_string()
    ])
}

async fn job(s: &Setup, body: Value) -> Value {
    let (code, answer) = post(s, "/strata/jobs", body).await;
    assert_eq!(code, 202, "{answer}");
    finished(s).await
}

fn keep(on: bool, hours: u32) -> Value {
    json!({"kind": "set_conversation_cache", "keep": on, "delete_after_hours": hours})
}

async fn keep_on(s: &Setup) {
    let done = job(s, keep(true, 72)).await;
    assert_eq!(done["state"], "done", "{done}");
}

async fn cache_view(s: &Setup) -> Value {
    get(s, "/strata").await["conversation_cache"].clone()
}

/// A saved conversation `n` of model folder `fp`, last used `ago` ago.
fn saved(s: &Setup, fp: &str, n: u32, ago: Duration) -> (PathBuf, PathBuf) {
    let dir = folder(s).join(fp);
    std::fs::create_dir_all(&dir).unwrap();
    let session = dir.join(format!("conv-{n}.session"));
    let meta = dir.join(format!("conv-{n}.meta"));
    std::fs::write(&session, vec![0u8; 1000]).unwrap();
    std::fs::write(&meta, vec![0u8; 24]).unwrap();
    let used = SystemTime::now() - ago;
    for file in [&session, &meta] {
        std::fs::File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(used)
            .unwrap();
    }
    (session, meta)
}

const HOUR: Duration = Duration::from_secs(3600);

/// Strata started by the service with a process that runs until stopped,
/// so a stop can be a clean one.
fn strata_running(s: &Setup) {
    s.fake.command(
        "strata.cmd",
        FakeCommand {
            hang: true,
            ..FakeCommand::default()
        },
    );
    s.agent.strata().start();
}

// --- run configs ---

#[tokio::test]
async fn keep_on_writes_both_options_into_args_and_args_written() {
    let s = setup("conv-keep-on").await;
    installed(&s);
    keep_on(&s).await;
    let cfg = run_config(&s, "coder-iq1_m");
    assert_eq!(cfg["args"], with_options(&s, "b.gguf"), "{cfg}");
    assert_eq!(cfg["args_written"], with_options(&s, "b.gguf"), "{cfg}");
}

#[tokio::test]
async fn keep_on_leaves_a_model_whose_engine_lacks_the_option_unchanged() {
    let s = setup("conv-old-engine").await;
    installed(&s);
    engine_keeps(&s, false);
    keep_on(&s).await;
    let cfg = run_config(&s, "coder-iq1_m");
    assert_eq!(cfg["args"], json!(["--native", "b.gguf"]), "{cfg}");
}

#[tokio::test]
async fn keep_on_gives_the_options_once_the_engine_program_is_checked() {
    let s = setup("conv-check-later").await;
    installed(&s);
    s.fake
        .command("python engine keeps conversations", FakeCommand::default());
    keep_on(&s).await;
    assert_eq!(
        run_config(&s, "coder-iq1_m")["args"],
        json!(["--native", "b.gguf"])
    );
    engine_keeps(&s, true);
    let done = job(&s, keep(true, 24)).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(
        run_config(&s, "coder-iq1_m")["args"],
        with_options(&s, "b.gguf")
    );
}

#[tokio::test]
async fn keep_off_removes_both_options_from_args_and_args_written() {
    let s = setup("conv-keep-off").await;
    installed(&s);
    keep_on(&s).await;
    let done = job(&s, keep(false, 72)).await;
    assert_eq!(done["state"], "done", "{done}");
    let cfg = run_config(&s, "coder-iq1_m");
    assert_eq!(cfg["args"], json!(["--native", "b.gguf"]), "{cfg}");
    assert_eq!(cfg["args_written"], json!(["--native", "b.gguf"]), "{cfg}");
}

#[tokio::test]
async fn option_in_user_args_stays_when_keep_goes_off() {
    let s = setup("conv-user-args-stay").await;
    let leaves = installed(&s);
    let mut cfg = config("b.gguf");
    cfg["user_args"] = json!([PERSIST]);
    leaves.config("coder-iq1_m", cfg);
    keep_on(&s).await;
    job(&s, keep(false, 72)).await;
    assert_eq!(run_config(&s, "coder-iq1_m")["user_args"], json!([PERSIST]));
}

#[tokio::test]
async fn option_in_user_args_counts_the_model_as_keeping_conversations() {
    let s = setup("conv-user-args-count").await;
    let leaves = installed(&s);
    let mut cfg = config("b.gguf");
    cfg["user_args"] = json!([PERSIST]);
    leaves.config("coder-iq1_m", cfg);
    let view = cache_view(&s).await;
    assert_eq!(view["keep"], false, "{view}");
    assert_eq!(view["models"], json!(["coder-IQ1_M"]), "{view}");
}

#[tokio::test]
async fn option_in_user_args_keeps_args_without_the_options() {
    let s = setup("conv-user-args-only").await;
    let leaves = installed(&s);
    let mut cfg = config("b.gguf");
    cfg["user_args"] = json!([PERSIST]);
    leaves.config("coder-iq1_m", cfg);
    keep_on(&s).await;
    assert_eq!(
        run_config(&s, "coder-iq1_m")["args"],
        json!(["--native", "b.gguf"])
    );
}

#[tokio::test]
async fn setup_run_while_keep_is_on_writes_the_options_again() {
    let s = setup("conv-setup-again").await;
    let leaves = installed(&s);
    keep_on(&s).await;
    // Setup writes the run config anew, without the options.
    let path = leaves.installation().config_path("coder-iq1_m");
    s.fake.command(
        "python",
        FakeCommand {
            writes: vec![(path, config("b.gguf").to_string())],
            ..FakeCommand::default()
        },
    );
    let done = job(
        &s,
        json!({"kind": "set_pictures", "model": "coder-IQ1_M", "on": false}),
    )
    .await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(
        run_config(&s, "coder-iq1_m")["args"],
        with_options(&s, "b.gguf")
    );
}

#[tokio::test]
async fn added_model_while_keep_is_on_gets_the_options() {
    let s = setup("conv-add-model").await;
    let leaves = installed(&s);
    keep_on(&s).await;
    let path = leaves.installation().config_path("swift-iq2_xs");
    s.fake.command(
        "python",
        FakeCommand {
            creates: vec![(path, config("c.gguf").to_string())],
            ..FakeCommand::default()
        },
    );
    let done = job(
        &s,
        json!({"kind": "add_model", "family": "swift", "size": "IQ2_XS", "context": 65536}),
    )
    .await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(
        run_config(&s, "swift-iq2_xs")["args"],
        with_options(&s, "c.gguf")
    );
}

#[tokio::test]
async fn service_start_while_keep_is_on_writes_missing_options() {
    let s = setup("conv-service-start").await;
    let leaves = installed(&s);
    keep_on(&s).await;
    // Written by hand while the service was down.
    leaves.config("coder-iq1_m", config("b.gguf"));
    strata_pc_agent::strata::manage_configs_at_start(&s.restarted())
        .await
        .await;
    assert_eq!(
        run_config(&s, "coder-iq1_m")["args"],
        with_options(&s, "b.gguf")
    );
}

#[tokio::test]
async fn engines_known_from_the_help_are_checked_again_in_the_program_file() {
    let s = setup("conv-help-records").await;
    installed(&s);
    engine_keeps(&s, false);
    keep_on(&s).await;
    // What PC service 1.8.0 kept: every engine "does not keep", from a help
    // that never lists the option.
    let path = s.agent.cfg.state_dir().join("conversation-engines.json");
    let build =
        serde_json::from_str::<Value>(&std::fs::read_to_string(&path).unwrap()).unwrap()["build"]
            .clone();
    let kept = json!({"build": build, "takes": {"component:strata-engine": false}});
    std::fs::write(&path, serde_json::to_string_pretty(&kept).unwrap()).unwrap();
    engine_keeps(&s, true);
    strata_pc_agent::strata::manage_configs_at_start(&s.restarted())
        .await
        .await;
    assert_eq!(
        run_config(&s, "coder-iq1_m")["args"],
        with_options(&s, "b.gguf")
    );
}

// --- restarts ---

#[tokio::test]
async fn keep_change_restarts_the_active_model_once() {
    let s = setup("conv-restart-active").await;
    installed(&s);
    keep_on(&s).await;
    eventually("Strata restarted", || {
        s.fake.starts.load(Ordering::SeqCst) == 1
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(s.fake.starts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn keep_change_for_an_inactive_model_restarts_nothing() {
    let s = setup("conv-restart-inactive").await;
    let leaves = installed(&s);
    // The active model already keeps conversations, the other one not yet.
    let mut served = config("a.gguf");
    served["args"] = with_options(&s, "a.gguf");
    served["args_written"] = with_options(&s, "a.gguf");
    leaves.config("iq3_xxs", served);
    keep_on(&s).await;
    assert_eq!(
        run_config(&s, "coder-iq1_m")["args"],
        with_options(&s, "b.gguf")
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(s.fake.starts.load(Ordering::SeqCst), 0);
    assert_eq!(s.fake.stops.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn keep_on_strata_that_does_not_come_up_restores_the_setting_from_before() {
    let s = setup("conv-rollback").await;
    installed(&s);
    s.fake.strata_stays_down.store(true, Ordering::SeqCst);
    let done = job(&s, keep(true, 72)).await;
    assert_eq!(done["state"], "failed", "{done}");
    assert_eq!(cache_view(&s).await["keep"], false);
    assert_eq!(
        run_config(&s, "iq3_xxs")["args"],
        json!(["--native", "a.gguf"])
    );
}

#[tokio::test]
async fn cleanup_choice_change_restarts_nothing() {
    let s = setup("conv-choice-no-restart").await;
    installed(&s);
    keep_on(&s).await;
    eventually("Strata restarted", || {
        s.fake.starts.load(Ordering::SeqCst) == 1
    })
    .await;
    let done = job(&s, keep(true, 6)).await;
    assert_eq!(done["state"], "done", "{done}");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(s.fake.starts.load(Ordering::SeqCst), 1);
    assert_eq!(cache_view(&s).await["delete_after_hours"], 6);
}

// --- the setting ---

#[tokio::test]
async fn unknown_cleanup_choice_is_refused() {
    let s = setup("conv-bad-choice").await;
    installed(&s);
    let (code, answer) = post(&s, "/strata/jobs", keep(true, 48)).await;
    assert_eq!(code, 400, "{answer}");
}

#[tokio::test]
async fn keep_on_without_a_choice_deletes_after_3_days() {
    let s = setup("conv-default-choice").await;
    installed(&s);
    let done = job(&s, json!({"kind": "set_conversation_cache", "keep": true})).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(cache_view(&s).await["delete_after_hours"], 72);
}

#[tokio::test]
async fn keep_survives_a_service_restart() {
    let s = setup("conv-survives").await;
    installed(&s);
    job(&s, keep(true, 24)).await;
    let restarted = s.restarted();
    let settings = restarted.managed().conversations();
    assert!(settings.keep);
    assert_eq!(settings.delete_after_hours, 24);
}

#[tokio::test]
async fn report_lists_the_models_that_keep_conversations() {
    let s = setup("conv-report-models").await;
    installed(&s);
    keep_on(&s).await;
    let view = cache_view(&s).await;
    assert_eq!(view["keep"], true, "{view}");
    assert_eq!(view["models"], json!(["IQ3_XXS", "coder-IQ1_M"]), "{view}");
}

#[tokio::test]
async fn report_counts_the_bytes_of_saved_conversations() {
    let s = setup("conv-report-bytes").await;
    installed(&s);
    saved(&s, "fp-0123456789abcdef", 1, HOUR);
    saved(&s, "fp-0123456789abcdef", 2, HOUR);
    // A running engine's folder that is not kept across restarts.
    let other = folder(&s).join("4242-0011223344556677");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("conv-1.session"), vec![0u8; 5000]).unwrap();
    assert_eq!(cache_view(&s).await["bytes"], 2 * 1024);
}

#[tokio::test]
async fn report_without_a_terminal_has_no_conversation_cache() {
    let s = setup("conv-report-source").await;
    SetupLeaves::new(
        &s.agent.cfg.strata_dir,
        &s.agent.cfg.strata_data_dir,
        "abc1234",
    )
    .model("iq3_xxs", config("a.gguf"));
    let view = get(&s, "/strata").await;
    assert!(view.get("conversation_cache").is_none(), "{view}");
}

// --- cleanup ---

#[tokio::test]
async fn hourly_cleanup_deletes_conversations_older_than_the_choice() {
    let s = setup("conv-clean-old").await;
    installed(&s);
    job(&s, keep(true, 24)).await;
    let (session, meta) = saved(&s, "fp-0123456789abcdef", 1, 25 * HOUR);
    conversations::spawn_cleanup(&s.agent);
    eventually("old conversation deleted", || {
        !session.exists() && !meta.exists()
    })
    .await;
}

#[tokio::test]
async fn hourly_cleanup_keeps_conversations_used_within_the_choice() {
    let s = setup("conv-clean-recent").await;
    installed(&s);
    job(&s, keep(true, 24)).await;
    let (old, _) = saved(&s, "fp-0123456789abcdef", 1, 25 * HOUR);
    let (recent, recent_meta) = saved(&s, "fp-0123456789abcdef", 2, 23 * HOUR);
    conversations::spawn_cleanup(&s.agent);
    eventually("old conversation deleted", || !old.exists()).await;
    assert!(recent.exists() && recent_meta.exists());
}

#[tokio::test]
async fn hourly_cleanup_deletes_nothing_with_never() {
    let s = setup("conv-clean-never").await;
    installed(&s);
    job(&s, keep(true, 0)).await;
    let (session, meta) = saved(&s, "fp-0123456789abcdef", 1, 1000 * HOUR);
    conversations::spawn_cleanup(&s.agent);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(session.exists() && meta.exists());
}

#[tokio::test]
async fn hourly_cleanup_runs_while_strata_is_stopped() {
    let s = setup_with("conv-clean-stopped", |cfg| {
        cfg.conversation_cleanup_secs = 1
    })
    .await;
    installed(&s);
    job(&s, keep(true, 6)).await;
    s.fake.strata_up.store(false, Ordering::SeqCst);
    conversations::spawn_cleanup(&s.agent);
    // Saved after the first run: the next hourly run takes it.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (session, _) = saved(&s, "fp-0123456789abcdef", 1, 7 * HOUR);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while session.exists() {
        assert!(std::time::Instant::now() < deadline, "not deleted");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn keep_off_deletes_the_saved_conversations() {
    let s = setup("conv-off-deletes").await;
    installed(&s);
    keep_on(&s).await;
    saved(&s, "fp-0123456789abcdef", 1, HOUR);
    job(&s, keep(false, 72)).await;
    assert!(!folder(&s).join("fp-0123456789abcdef").exists());
    assert_eq!(cache_view(&s).await["bytes"], 0);
}

// --- clean stop ---

#[tokio::test]
async fn stop_while_keeping_conversations_sends_ctrl_break_first() {
    let s = setup("conv-clean-stop").await;
    installed(&s);
    keep_on(&s).await;
    strata_running(&s);
    let stops = s.fake.stops.load(Ordering::SeqCst);
    assert!(s.agent.strata().stop_cleanly().await.unwrap());
    assert_eq!(s.fake.breaks.load(Ordering::SeqCst), 1);
    assert_eq!(s.fake.stops.load(Ordering::SeqCst), stops, "no hard kill");
}

#[tokio::test]
async fn stop_while_keeping_conversations_ends_hard_after_the_clean_stop_wait() {
    let s = setup("conv-clean-stop-wait").await;
    installed(&s);
    keep_on(&s).await;
    strata_running(&s);
    s.fake.strata_ignores_break.store(true, Ordering::SeqCst);
    let stops = s.fake.stops.load(Ordering::SeqCst);
    let started = std::time::Instant::now();
    s.agent.strata().stop_cleanly().await.unwrap();
    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "clean_stop_secs waited"
    );
    assert_eq!(s.fake.breaks.load(Ordering::SeqCst), 1);
    assert_eq!(
        s.fake.stops.load(Ordering::SeqCst),
        stops + 1,
        "then a hard kill"
    );
}

#[tokio::test]
async fn gaming_mode_while_keeping_conversations_stops_strata_cleanly() {
    let s = setup("conv-gaming").await;
    installed(&s);
    keep_on(&s).await;
    strata_running(&s);
    let stops = s.fake.stops.load(Ordering::SeqCst);
    s.agent.set_gaming(true).await;
    assert_eq!(s.fake.breaks.load(Ordering::SeqCst), 1);
    assert_eq!(s.fake.stops.load(Ordering::SeqCst), stops, "no hard kill");
}

#[tokio::test]
async fn forced_restart_while_keeping_conversations_ends_hard_at_once() {
    let s = setup("conv-forced").await;
    installed(&s);
    keep_on(&s).await;
    strata_running(&s);
    s.agent.force_restart().await.unwrap();
    assert_eq!(s.fake.breaks.load(Ordering::SeqCst), 0);
}
