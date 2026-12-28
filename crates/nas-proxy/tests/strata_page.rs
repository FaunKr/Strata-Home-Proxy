//! The Strata page: what the PC service reports about Strata, and jobs
//! started from the page, against the simulated PC and its service.

use crate::common;

use std::{sync::atomic::Ordering, time::Duration};

use common::*;
use serde_json::{Value, json};
use strata_admin_ui::labels::{STRATA_CONNECTION, STRATA_DOWNLOADS, STRATA_JUDGE, STRATA_TIMEOUTS};
use strata_nas_proxy::events::EventKind;

async fn page(b: &mut Browser) -> Value {
    let resp = b.call("strata", &[]).await;
    assert_eq!(resp.status(), 200);
    resp.json().await.unwrap()
}

async fn install(b: &mut Browser) -> reqwest::Response {
    b.call(
        "strata-job",
        &[
            ("kind", "install"),
            ("family", "qwen"),
            ("size", "IQ3_XXS"),
            ("context", "65536"),
        ],
    )
    .await
}

fn last_body(s: &Setup) -> Value {
    s.pc.job_bodies.lock().unwrap().last().cloned().unwrap()
}

#[tokio::test]
async fn needs_a_login() {
    let s = setup(false, |_| {}).await;
    let mut b = Browser::new(&s.url);
    for (name, fields) in [
        ("strata", vec![]),
        ("strata-job", vec![("kind", "update")]),
        ("strata-cancel", vec![]),
    ] {
        assert_eq!(b.call(name, &fields).await.status(), 401, "{name}");
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.pc.wol_packets.load(Ordering::SeqCst), 0);
    assert!(s.pc.job_bodies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn shows_what_the_pc_service_reports() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    let mut b = logged_in(&s.url).await;
    let v = page(&mut b).await;
    assert_eq!(v["problem"], Value::Null);
    assert_eq!(v["stale"], false);
    assert_eq!(v["info"]["installed"], true);
    assert_eq!(v["info"]["models"][0]["id"], "IQ3_XXS");
    assert_eq!(v["info"]["recommended"], "IQ3_XXS");
}

#[tokio::test]
async fn a_sleeping_pc_shows_the_last_answer_and_stays_asleep() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    s.pc.awake.store(false, Ordering::SeqCst);
    let v = page(&mut b).await;
    assert!(v["problem"].as_str().unwrap().contains("asleep"), "{v}");
    assert_eq!(v["stale"], true);
    assert_eq!(v["info"]["installed"], true);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.pc.wol_packets.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn an_older_pc_service_asks_for_an_update() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let v = page(&mut b).await;
    assert!(
        v["problem"]
            .as_str()
            .unwrap()
            .contains("update the PC service"),
        "{v}"
    );
}

#[tokio::test]
async fn install_wakes_the_pc_and_sends_no_strata_key() {
    let s = setup(false, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(false));
    let mut b = logged_in(&s.url).await;
    let resp = install(&mut b).await;
    let text = resp.text().await.unwrap();
    assert!(s.pc.up(), "{text}");

    let body = last_body(&s);
    assert_eq!(body["kind"], "install");
    assert_eq!(body["family"], "qwen");
    assert_eq!(body["size"], "IQ3_XXS");
    assert_eq!(body["context"], 65536);
    // The PC service makes the key; an older one wants a valid one here.
    assert_eq!(body["api_key"].as_str().unwrap().len(), 64);
    let kinds = own_kinds(&s.state);
    assert_eq!(
        kinds.last(),
        Some(&EventKind::StrataJobStarted),
        "{kinds:?}"
    );
    assert!(kinds.contains(&EventKind::WakeRequested), "{kinds:?}");
}

#[tokio::test]
async fn a_status_from_before_the_start_does_not_end_the_job() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    b.call("strata-job", &[("kind", "benchmark")]).await;
    // Like a status answered just before the job began.
    let stale = PcStatus::default();
    strata_nas_proxy::strata::note_status(&s.state, &s.state.agent(), &stale).await;
    assert!(!kinds(&s.state).contains(&EventKind::StrataJobDone));
    s.pc.update_job(|j| j.state = StrataJobState::Done);
    eventually("job done", || {
        kinds(&s.state).contains(&EventKind::StrataJobDone)
    })
    .await;
}

#[tokio::test]
async fn the_page_offers_no_new_strata_key() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let resp = b.call("strata-job", &[("kind", "set_key")]).await;
    assert_eq!(resp.status(), 400);
    assert!(s.pc.job_bodies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_refusal_comes_with_its_reason() {
    let s = setup(true, |_| {}).await;
    *s.pc.refuse_job.lock().unwrap() = Some("Not enough space on C:".into());
    let mut b = logged_in(&s.url).await;
    let resp = install(&mut b).await;
    assert_eq!(resp.status(), 400);
    assert!(
        resp.text()
            .await
            .unwrap()
            .contains("Not enough space on C:")
    );
    assert!(!kinds(&s.state).contains(&EventKind::StrataJobStarted));
}

#[tokio::test]
async fn only_fields_of_the_job_reach_the_pc_service() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let resp = b
        .call(
            "strata-job",
            &[
                ("kind", "activate"),
                ("model", "coder-IQ1_M"),
                ("size", "x"),
                ("speed_projection", "true"),
            ],
        )
        .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        last_body(&s),
        json!({"kind": "activate", "model": "coder-IQ1_M"})
    );
}

#[tokio::test]
async fn progress_comes_through_the_live_stream() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(install(&mut b).await.status(), 200);
    let mut live = Live::open(&b).await;
    live.until("job", |v| v["strata_job"]["kind"] == "install")
        .await;
    s.pc.update_job(|j| {
        j.step = Some("4/7: loading model".into());
        j.percent = Some(40);
    });
    live.until("40 %", |v| v["strata_job"]["percent"] == 40)
        .await;
    s.pc.update_job(|j| j.state = StrataJobState::Done);
    live.until("end", |v| v["strata_job"].is_null()).await;
    let kinds = own_kinds(&s.state);
    assert!(kinds.contains(&EventKind::StrataJobDone), "{kinds:?}");
}

#[tokio::test]
async fn without_a_page_nobody_asks_for_progress() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(install(&mut b).await.status(), 200);
    tokio::time::sleep(Duration::from_millis(500)).await;
    // At most one look at the job: a status asked for just before the job
    // started says "no job", and the job itself tells whether it ended.
    let polls = s.pc.job_polls.load(Ordering::SeqCst);
    assert!(polls <= 1, "{polls}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(s.pc.job_polls.load(Ordering::SeqCst), polls);
}

#[tokio::test]
async fn a_failed_job_is_recorded_with_why() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(install(&mut b).await.status(), 200);
    s.pc.update_job(|j| {
        j.state = StrataJobState::Failed;
        j.error = Some("[X] Download aborted".into());
    });
    eventually("failure recorded", || {
        kinds(&s.state).contains(&EventKind::StrataJobFailed)
    })
    .await;
    let event = s.state.events.recent().pop().unwrap();
    assert!(
        event.detail.unwrap().contains("[X] Download aborted"),
        "reason missing"
    );
}

#[tokio::test]
async fn cancel_ends_the_job() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(install(&mut b).await.status(), 200);
    assert_eq!(b.call("strata-cancel", &[]).await.status(), 200);
    assert_eq!(s.pc.job_cancels.load(Ordering::SeqCst), 1);
    eventually("cancellation recorded", || {
        kinds(&s.state).contains(&EventKind::StrataJobCancelled)
    })
    .await;
    let resp = b.call("strata-cancel", &[]).await;
    assert_eq!(resp.status(), 400);
    assert!(resp.text().await.unwrap().contains("No job is running"));
}

/// A PC without Strata as the PC service reports it: Strata's catalog
/// comes with Strata.
fn without_strata() -> StrataReport {
    let mut report = strata_info(false);
    report.info.catalog = vec![];
    report.info.contexts = vec![];
    report.info.recommended = None;
    report
}

#[tokio::test]
async fn the_setup_asks_for_no_model() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(without_strata());
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("Set up Strata"), "{html}");
    assert!(html.contains("Then you choose the first model"), "{html}");
    assert!(!html.contains("Install-size"), "{html}");
    assert!(!html.contains("comes with Strata"), "{html}");
}

#[tokio::test]
async fn the_setup_sends_strata_alone() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(without_strata());
    let mut b = logged_in(&s.url).await;
    let resp = b.call("strata-job", &[("kind", "install")]).await;
    assert_eq!(resp.status(), 200);
    let body = last_body(&s);
    let mut fields: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort();
    assert_eq!(fields, ["api_key", "kind"], "{body}");
    assert_eq!(body["kind"], "install");
    assert_eq!(body["api_key"].as_str().unwrap().len(), 64);
}

#[tokio::test]
async fn after_the_setup_the_page_offers_the_first_model() {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(true);
    report.info.models = vec![];
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("Choose the first model"), "{html}");
    assert!(html.contains("AddModel-size"), "{html}");
    assert!(html.contains("(recommended)"), "{html}");
    assert!(!html.contains("Installed models"), "{html}");
    assert!(!html.contains("Set up Strata"), "{html}");
}

#[tokio::test]
async fn an_older_pc_service_sets_up_strata_with_a_model() {
    // It offers its own model list before Strata is there.
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(false));
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("Set up Strata"), "{html}");
    assert!(html.contains("Install-size"), "{html}");
    assert!(html.contains("(recommended)"), "{html}");
}

#[tokio::test]
async fn an_unreadable_catalog_asks_for_a_strata_update_instead_of_a_list() {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(true);
    report.info.catalog = vec![];
    report.info.contexts = vec![];
    report.info.catalog_unreadable = Some("Strata gave no catalog".into());
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("Update Strata to choose a model"), "{html}");
    assert!(html.contains("Strata gave no catalog"), "{html}");
    assert!(!html.contains("Load model"), "{html}");
    // The installed model stays, without a context to switch to.
    assert!(html.contains("IQ3_XXS"), "{html}");
    assert!(!html.contains("Change context"), "{html}");
}

#[tokio::test]
async fn while_the_catalog_is_read_the_page_says_so() {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(true);
    report.info.catalog = vec![];
    report.info.catalog_reading = true;
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("Reading Strata"), "{html}");
}

#[tokio::test]
async fn the_page_lists_installed_models_without_waking() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    s.pc.awake.store(false, Ordering::SeqCst);
    let html = b.page("/admin/strata").await;
    assert!(html.contains("Installed models"), "{html}");
    assert!(html.contains("IQ3_XXS"), "{html}");
    assert!(html.contains("81.0 GB"), "{html}");
    assert!(html.contains("asleep"), "{html}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.pc.wol_packets.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn shows_the_last_benchmark_with_its_local_time() {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(true);
    report.info.update_available = Some(true);
    report.info.benchmark = Some(benchmark("IQ3_XXS", "38.5 Token/s"));
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let mut b = logged_in(&s.url).await;
    let v = page(&mut b).await;
    assert_eq!(v["info"]["update_available"], true);
    assert_eq!(v["info"]["benchmark"]["result"], "38.5 Token/s");
    assert!(
        !v["info"]["benchmark"]["at_text"]
            .as_str()
            .unwrap()
            .is_empty(),
        "{v}"
    );
    // The benchmark table lives on the models page now; the version page
    // keeps the update's badge.
    let models = b.page("/admin/strata").await;
    let table = &models[models.find("<h2>Benchmark</h2>").unwrap()..];
    assert!(table.contains("38.5 Token/s"), "{table}");
    let version = b.page("/admin/strata/version").await;
    assert!(version.contains("Update available"), "{version}");
}

#[tokio::test]
async fn shows_each_models_benchmark_fastest_first() {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(true);
    report.info.models = vec![
        model("IQ3_XXS", Some("qwen"), 1, true),
        model("coder-IQ1_M", Some("coder"), 1, false),
        model("swift-IQ2_XS", Some("swift"), 1, false),
    ];
    report.info.benchmarks = vec![
        StrataBenchmark {
            decode_tps: Some(38.5),
            prompt_tps: Some(612.0),
            context: Some(65536),
            speed_projection: Some(false),
            version: Some("477ac13".into()),
            ..benchmark("IQ3_XXS", "38.5 Token/s")
        },
        StrataBenchmark {
            decode_tps: Some(52.0),
            context: Some(32768),
            speed_projection: Some(true),
            ..benchmark("coder-IQ1_M", "52 Token/s")
        },
        StrataBenchmark {
            error: Some("Strata did not come up".into()),
            ..benchmark("swift-IQ2_XS", "")
        },
    ];
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    // The catalog above the table also names the models; the order asserted
    // is the benchmark table's own.
    let table = &html[html.find("<h2>Benchmark</h2>").unwrap()..];
    let coder = table.find("coder-IQ1_M").unwrap();
    let qwen = table.find("38.5 tok/s").unwrap();
    let swift = table.find("No result: Strata did not come up").unwrap();
    assert!(coder < qwen && qwen < swift, "{table}");
    // One column per figure.
    assert!(
        html.contains("<td>52 tok/s</td><td>–</td><td>32K</td><td>on</td>"),
        "{html}"
    );
    assert!(
        html.contains("<td>612 tok/s</td><td>64K</td><td>off</td><td>477ac13</td>"),
        "{html}"
    );
    assert!(html.contains("Fastest"), "{html}");
    // The fastest, inactive model can be made active; the failed one not.
    // The Installed models section above also has its own Make active
    // buttons, so the count is read within the benchmark table.
    assert_eq!(table.matches("Make active").count(), 1, "{table}");
    assert!(html.contains("Compare models"), "{html}");
}

#[tokio::test]
async fn on_the_terminal_bench_bat_results_are_marked_not_comparable() {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(true);
    report.info.install = Some(StrataInstall::Terminal);
    report.info.models = vec![
        model("IQ3_XXS", Some("qwen"), 1, true),
        model("coder-IQ1_M", Some("coder"), 1, false),
    ];
    report.info.benchmarks = vec![
        StrataBenchmark {
            decode_tps: Some(52.0),
            ..benchmark("coder-IQ1_M", "52 Token/s")
        },
        StrataBenchmark {
            decode_tps: Some(38.5),
            tool: Some(BenchTool::StrataBench),
            ..benchmark("IQ3_XXS", "38.5 Token/s")
        },
    ];
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(
        html.matches("BENCH.bat, not comparable").count(),
        1,
        "{html}"
    );
    assert!(
        html.contains("Results marked BENCH.bat came from the old Strata folder"),
        "{html}"
    );
    // The faster old result is not the fastest. The catalog above the table
    // also names the models, so the order is read within the table.
    let table = &html[html.find("<h2>Benchmark</h2>").unwrap()..];
    let fastest = table.find("Fastest").unwrap();
    assert!(
        table[..fastest].rfind("IQ3_XXS") > table[..fastest].rfind("coder-IQ1_M"),
        "{table}"
    );
}

#[tokio::test]
async fn a_strata_folder_from_source_shows_no_note() {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(true);
    report.info.install = Some(StrataInstall::Source);
    report.info.benchmarks = vec![StrataBenchmark {
        decode_tps: Some(38.5),
        ..benchmark("IQ3_XXS", "38.5 Token/s")
    }];
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(!html.contains("not comparable"), "{html}");
}

#[tokio::test]
async fn comparing_models_reaches_the_pc_service() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let resp = b.call("strata-job", &[("kind", "compare_models")]).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(last_body(&s), json!({"kind": "compare_models"}));
}

#[tokio::test]
async fn another_model_gets_no_strata_key_from_the_proxy() {
    let s = setup(true, |_| {}).await;
    s.pc.set_strata_key("strata-secret-0123456789");
    s.state.ask_pc(&s.state.agent()).await.unwrap();
    let mut b = logged_in(&s.url).await;
    let resp = b
        .call(
            "strata-job",
            &[
                ("kind", "add_model"),
                ("family", "swift"),
                ("size", "IQ2_XS"),
                ("context", "65536"),
            ],
        )
        .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(last_body(&s).get("api_key"), None);
}

#[tokio::test]
async fn each_address_serves_its_own_content() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    let b = logged_in(&s.url).await;
    for (path, content) in [
        ("/admin/strata", "Load another model"),
        ("/admin/output", "Strata output"),
        ("/admin/strata/version", "Update Strata"),
        (
            "/admin/strata/connection",
            "makes a new one at every start of Strata",
        ),
    ] {
        let html = b.page(path).await;
        assert!(html.contains(content), "{path}: {html}");
    }
}

#[tokio::test]
async fn the_speed_projection_reaches_the_pc_service_when_ticked() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(install(&mut b).await.status(), 200);
    assert_eq!(last_body(&s).get("experimental_speed_projection"), None);
    for kind in ["install", "add_model"] {
        let resp = b
            .call(
                "strata-job",
                &[
                    ("kind", kind),
                    ("family", "qwen"),
                    ("size", "IQ3_XXS"),
                    ("context", "65536"),
                    ("speed_projection", "true"),
                ],
            )
            .await;
        assert_eq!(resp.status(), 200);
        assert_eq!(
            last_body(&s)["experimental_speed_projection"],
            true,
            "{kind}"
        );
    }
}

#[tokio::test]
async fn the_picture_tick_reaches_the_pc_service_when_ticked() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    assert_eq!(install(&mut b).await.status(), 200);
    assert_eq!(last_body(&s).get("pictures"), None);
    for kind in ["install", "add_model"] {
        let resp = b
            .call(
                "strata-job",
                &[
                    ("kind", kind),
                    ("family", "qwen"),
                    ("size", "IQ3_XXS"),
                    ("context", "65536"),
                    ("pictures", "true"),
                ],
            )
            .await;
        assert_eq!(resp.status(), 200);
        assert_eq!(last_body(&s)["pictures"], true, "{kind}");
    }
}

#[tokio::test]
async fn the_page_offers_picture_reading_for_families_that_have_it() {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(false);
    report.info.families = vec![
        family("qwen", "Qwen3.8-Flash-Next", true, true),
        family("swift", "Swift 1.5", false, false),
    ];
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("Pictures"), "{html}");
    assert!(html.contains("0.9 GB extra download"), "{html}");
    assert_eq!(html.matches("id=\"Install-pictures\"").count(), 1, "{html}");
}

#[tokio::test]
async fn a_family_without_picture_reading_offers_no_tick() {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(false);
    report.info.families = vec![family("swift", "Swift 1.5", false, false)];
    report.info.catalog = vec![StrataSize {
        id: "swift-IQ2_XS".into(),
        family: "swift".into(),
        size: "IQ2_XS".into(),
        download_gb: 68.0,
        ram_gb: 48,
        memory_with_vram: false,
        fits: true,
        partly_downloaded: false,
        about: String::new(),
        verdict: None,
        experimental: false,
        pictures: None,
    }];
    report.info.recommended = None;
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("swift-IQ2_XS"), "{html}");
    assert!(!html.contains("id=\"Install-pictures\""), "{html}");
    assert!(!html.contains("Pictures"), "{html}");
}

/// One size as Strata's catalog describes it.
fn described(
    id: &str,
    size: &str,
    verdict: &str,
    experimental: bool,
    pictures: bool,
) -> StrataSize {
    StrataSize {
        id: id.into(),
        family: "qwen".into(),
        size: size.into(),
        download_gb: 66.4,
        ram_gb: 48,
        memory_with_vram: false,
        fits: verdict == "fits",
        partly_downloaded: false,
        about: "2-bit, the fastest".into(),
        verdict: Some(verdict.into()),
        experimental,
        pictures: Some(pictures),
    }
}

#[tokio::test]
async fn the_model_choice_shows_strata_s_words() {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(true);
    report.info.catalog = vec![
        described("Q2_0", "Q2_0", "fits", false, true),
        described(
            "IQ3_S",
            "IQ3_S",
            "tight: it needs about 90 GB of free disk space",
            true,
            true,
        ),
    ];
    report.info.recommended = Some("Q2_0".into());
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("2-bit, the fastest"), "{html}");
    assert!(html.contains("On this PC: fits."), "{html}");
    assert!(
        html.contains("IQ3_S · 66.4 GB download · needs 48 GB RAM (experimental) (tight)"),
        "{html}"
    );
    assert!(!html.contains("not enough RAM"), "{html}");
    assert!(html.contains("id=\"AddModel-pictures\""), "{html}");
}

#[tokio::test]
async fn a_size_without_picture_reading_offers_no_tick() {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(true);
    report.info.catalog = vec![described("Q2_0", "Q2_0", "fits", false, false)];
    report.info.recommended = Some("Q2_0".into());
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("Q2_0"), "{html}");
    assert!(!html.contains("id=\"AddModel-pictures\""), "{html}");
}

#[tokio::test]
async fn a_failed_job_keeps_its_card_with_the_error_and_last_lines() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    *s.pc.strata_job.lock().unwrap() = Some(StrataJob {
        model: Some("deepseek-v4.1-flash-UD-Q8_K_XL".into()),
        error: Some("not enough disk space for the download".into()),
        lines: vec![
            "=== Step 4: Downloading the model ===".into(),
            "  [X] not enough disk space".into(),
        ],
        ..job(StrataJobKind::AddModel, StrataJobState::Failed)
    });
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(
        html.contains("deepseek-v4.1-flash-UD-Q8_K_XL failed"),
        "{html}"
    );
    assert!(
        html.contains("not enough disk space for the download"),
        "{html}"
    );
    assert!(
        html.contains("=== Step 4: Downloading the model ==="),
        "{html}"
    );
    assert!(html.contains(">Close<"), "{html}");
}

#[tokio::test]
async fn a_job_that_ended_well_leaves_no_card() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    *s.pc.strata_job.lock().unwrap() = Some(job(StrataJobKind::AddModel, StrataJobState::Done));
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(!html.contains("failed-job"), "{html}");
}

#[tokio::test]
async fn connection_tab_holds_exactly_the_strata_settings() {
    let s = setup(true, |_| {}).await;
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata/connection").await;
    assert!(html.contains("id=\"setting-STRATA_URL\""), "{html}");
    assert!(!html.contains("STRATA_API_KEY"), "{html}");
    assert!(html.contains("id=\"setting-CODE_BENCH_URL\""), "{html}");
    let fields = html.matches("id=\"setting-").count();
    let keys = STRATA_CONNECTION.keys.len()
        + STRATA_JUDGE.keys.len()
        + STRATA_TIMEOUTS.keys.len()
        + STRATA_DOWNLOADS.keys.len();
    assert_eq!(fields, keys, "{html}");
    let models = b.page("/admin/strata").await;
    assert!(!models.contains("id=\"setting-"), "{models}");
}

#[tokio::test]
async fn a_running_job_shows_and_locks_the_buttons_in_every_tab() {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(true);
    report
        .info
        .models
        .push(model("IQ2_M", None, 60_000_000_000, false));
    *s.pc.strata_info.lock().unwrap() = Some(report);
    *s.pc.strata_job.lock().unwrap() = Some(StrataJob {
        percent: Some(40),
        ..job(StrataJobKind::Update, StrataJobState::Running)
    });
    let b = logged_in(&s.url).await;
    for (path, button) in [
        ("/admin/strata", "Make active"),
        ("/admin/strata/version", "Update Strata"),
    ] {
        let html = b.page(path).await;
        assert!(html.contains("40 %"), "{path}: {html}");
        let at = html
            .find(&format!(">{button}<"))
            .unwrap_or_else(|| panic!("{path}: {html}"));
        let tag = &html[html[..at].rfind("<button").unwrap()..at];
        assert!(tag.contains("disabled"), "{path}: {tag}");
    }
}

#[tokio::test]
async fn the_setup_offers_the_speed_projection_with_what_it_does() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(false));
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("Experimental speed projection"), "{html}");
    assert!(html.contains("refusal direction"), "{html}");
}

// --- #76 the speed projection of installed models ---

/// Strata with IQ3_XXS (active) and swift-IQ2_XS; `projection` is what the
/// PC service says about IQ3_XXS, `None` like an older one.
fn with_two_models(projection: Option<bool>) -> StrataReport {
    let mut report = strata_info(true);
    report.info.families = vec![
        family("qwen", "Qwen3.8-Flash-Next", true, true),
        family("swift", "Swift 1.5", false, true),
    ];
    let mut qwen = model("IQ3_XXS", Some("qwen"), 81_000_000_000, true);
    let mut swift = model("swift-IQ2_XS", Some("swift"), 40_000_000_000, false);
    if let Some(on) = projection {
        qwen.speed_projection = Some(on);
        swift.speed_projection = Some(false);
    }
    report.info.models = vec![qwen, swift];
    report
}

#[tokio::test]
async fn an_installed_model_shows_its_speed_projection() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(with_two_models(Some(true)));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(html.matches("Speed projection on").count(), 1, "{html}");
}

#[tokio::test]
async fn without_word_from_the_pc_service_no_speed_projection_shows() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(with_two_models(None));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("IQ3_XXS"), "{html}");
    assert!(!html.contains("Speed projection on"), "{html}");
}

#[tokio::test]
async fn switching_the_speed_projection_sends_only_its_fields() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let resp = b
        .call(
            "strata-job",
            &[
                ("kind", "set_speed_projection"),
                ("model", "IQ3_XXS"),
                ("speed_projection", "false"),
                ("family", "qwen"),
            ],
        )
        .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        last_body(&s),
        json!({"kind": "set_speed_projection", "model": "IQ3_XXS", "on": false})
    );
}

#[tokio::test]
async fn only_models_that_take_it_offer_to_switch_the_speed_projection() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(with_two_models(Some(true)));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(
        html.matches("Switch speed projection off").count(),
        1,
        "{html}"
    );
    assert!(!html.contains("Switch speed projection on"), "{html}");
    *s.pc.strata_info.lock().unwrap() = Some(with_two_models(Some(false)));
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(
        html.matches("Switch speed projection on").count(),
        1,
        "{html}"
    );
    *s.pc.strata_info.lock().unwrap() = Some(with_two_models(None));
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(!html.contains("Switch speed projection"), "{html}");
}

// --- #326 the picture state of installed models ---

/// The same two models, with the PC service saying `pictures` about each.
fn with_picture_state(qwen: Option<Pictures>, swift: Option<Pictures>) -> StrataReport {
    let mut report = with_two_models(None);
    report.info.models[0].pictures = qwen;
    report.info.models[1].pictures = swift;
    report
}

#[tokio::test]
async fn installed_models_show_their_picture_state() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() =
        Some(with_picture_state(Some(Pictures::Gpu), Some(Pictures::Cpu)));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(html.matches("Pictures: on (GPU)").count(), 1, "{html}");
    assert_eq!(html.matches("Pictures: on (CPU)").count(), 1, "{html}");
}

#[tokio::test]
async fn a_model_without_picture_reading_shows_it_off() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() =
        Some(with_picture_state(Some(Pictures::Off), Some(Pictures::Off)));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(html.matches("Pictures: off").count(), 2, "{html}");
    assert!(!html.contains("Pictures: on"), "{html}");
}

#[tokio::test]
async fn without_word_from_the_pc_service_no_picture_state_shows() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(with_picture_state(None, None));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("IQ3_XXS"), "{html}");
    assert!(!html.contains("Pictures:"), "{html}");
}

// --- #327 switching picture reading for an installed model ---

#[tokio::test]
async fn switching_picture_reading_sends_only_its_fields() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let resp = b
        .call(
            "strata-job",
            &[
                ("kind", "set_pictures"),
                ("model", "IQ3_XXS"),
                ("pictures", "true"),
                ("family", "qwen"),
            ],
        )
        .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        last_body(&s),
        json!({"kind": "set_pictures", "model": "IQ3_XXS", "on": true})
    );
    let resp = b
        .call(
            "strata-job",
            &[
                ("kind", "set_pictures"),
                ("model", "swift-IQ2_XS"),
                ("pictures", "false"),
            ],
        )
        .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        last_body(&s),
        json!({"kind": "set_pictures", "model": "swift-IQ2_XS", "on": false})
    );
}

#[tokio::test]
async fn only_models_with_a_known_picture_state_offer_the_switch() {
    let s = setup(true, |_| {}).await;
    // A model with a reader can switch it off, one without can switch it on.
    *s.pc.strata_info.lock().unwrap() =
        Some(with_picture_state(Some(Pictures::Gpu), Some(Pictures::Off)));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(
        html.matches("Switch picture reading off").count(),
        1,
        "{html}"
    );
    assert_eq!(
        html.matches("Switch picture reading on").count(),
        1,
        "{html}"
    );
    // An older PC service says nothing about picture reading: no switch.
    *s.pc.strata_info.lock().unwrap() = Some(with_picture_state(None, None));
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(!html.contains("Switch picture reading"), "{html}");
}

// --- #101 the context of installed models ---

#[tokio::test]
async fn an_installed_model_shows_its_context() {
    let s = setup(true, |_| {}).await;
    let mut report = with_two_models(None);
    report.info.models[0].context = Some(65536);
    report.info.models[1].context = Some(524288);
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("64K context"), "{html}");
    assert!(html.contains("512K context"), "{html}");
}

#[tokio::test]
async fn without_word_from_the_pc_service_no_context_shows() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(with_two_models(None));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("IQ3_XXS"), "{html}");
    assert!(!html.contains("K context"), "{html}");
}

// --- #102 switching the context of an installed model ---

#[tokio::test]
async fn switching_the_context_sends_only_its_fields() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let resp = b
        .call(
            "strata-job",
            &[
                ("kind", "set_context"),
                ("model", "swift-IQ2_XS"),
                ("context", "131072"),
                ("family", "swift"),
                ("speed_projection", "true"),
            ],
        )
        .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        last_body(&s),
        json!({"kind": "set_context", "model": "swift-IQ2_XS", "context": 131072})
    );
}

#[tokio::test]
async fn a_model_with_a_known_context_offers_to_change_it() {
    let s = setup(true, |_| {}).await;
    let mut report = with_two_models(None);
    report.info.contexts = vec![8192, 65536, 262144, 524288];
    report.info.models[1].context = Some(524288);
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(html.matches("Change context").count(), 1, "{html}");
    assert!(html.contains("256K tokens"), "{html}");
    assert!(
        !html.contains("512K tokens"),
        "past 256K only setup: {html}"
    );
}

#[tokio::test]
async fn without_a_known_context_there_is_nothing_to_change() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(with_two_models(None));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(!html.contains("Change context"), "{html}");
}

// --- #103 the context of the active model ---

#[tokio::test]
async fn the_active_model_offers_to_change_its_context_too() {
    let s = setup(true, |_| {}).await;
    let mut report = with_two_models(None);
    report.info.models[0].context = Some(65536);
    report.info.models[1].context = Some(65536);
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(html.matches("Change context").count(), 2, "{html}");
}

// --- #158 loop recovery of installed models ---

#[tokio::test]
async fn an_installed_model_shows_its_loop_recovery() {
    let s = setup(true, |_| {}).await;
    let mut report = with_two_models(None);
    report.info.models[0].loop_recovery = Some("recover".into());
    report.info.models[1].loop_recovery = Some("off".into());
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("loop recovery on"), "{html}");
    assert!(html.contains("loop recovery off"), "{html}");
}

#[tokio::test]
async fn without_word_from_the_pc_service_no_loop_recovery_shows() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(with_two_models(None));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("IQ3_XXS"), "{html}");
    assert!(!html.contains("loop recovery"), "{html}");
}

// --- #159 the sampling of installed models ---

fn sampling_field(name: &str, value: f64, source: SamplingSource) -> SamplingField {
    SamplingField {
        name: name.into(),
        value,
        source,
    }
}

#[tokio::test]
async fn an_installed_model_shows_its_sampling_and_its_sources() {
    let s = setup(true, |_| {}).await;
    let mut report = with_two_models(None);
    report.info.models[0].sampling = Some(StrataSampling {
        support: SamplingSupport::ModelCard,
        thinking: vec![
            sampling_field("temperature", 1.0, SamplingSource::ModelCard),
            sampling_field("top_p", 0.95, SamplingSource::ModelCard),
            sampling_field("top_k", 20.0, SamplingSource::ModelCard),
        ],
        instruct: vec![
            sampling_field("temperature", 0.6, SamplingSource::Config),
            sampling_field("presence_penalty", 1.5, SamplingSource::ModelCard),
        ],
    });
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(
        html.contains("With thinking: temperature 1 · top_p 0.95 · top_k 20"),
        "{html}"
    );
    assert!(
        html.contains("Without thinking: temperature 0.6 (config) · presence_penalty 1.5"),
        "{html}"
    );
    assert!(html.contains("from the model card"), "{html}");
    assert!(html.contains("own sampling fields still win"), "{html}");
}

#[tokio::test]
async fn a_strata_that_ignores_sampling_says_to_update_it() {
    let s = setup(true, |_| {}).await;
    let mut report = with_two_models(None);
    report.info.models[0].sampling = Some(StrataSampling {
        support: SamplingSupport::None,
        thinking: vec![],
        instruct: vec![],
    });
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(
        html.contains("This Strata version ignores sampling; update it."),
        "{html}"
    );
}

#[tokio::test]
async fn without_word_from_the_pc_service_no_sampling_shows() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(with_two_models(None));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(!html.contains("thinking:"), "{html}");
    assert!(!html.contains("still win"), "{html}");
}

// --- #160 Chat settings over the recommended sampling ---

#[tokio::test]
async fn sampling_from_chat_settings_is_marked_as_such() {
    let s = setup(true, |_| {}).await;
    let mut report = with_two_models(None);
    report.info.models[0].sampling = Some(StrataSampling {
        support: SamplingSupport::ModelCard,
        thinking: vec![
            sampling_field("temperature", 0.3, SamplingSource::ChatSettings),
            sampling_field("top_k", 20.0, SamplingSource::ModelCard),
        ],
        instruct: vec![],
    });
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(
        html.contains("With thinking: temperature 0.3 (Chat settings) · top_k 20"),
        "{html}"
    );
    assert!(html.contains("Without thinking: greedy"), "{html}");
}

// --- #208 the last answer kept over a restart ---

/// A proxy with `dir` as `DATA_DIR` whose PC service answered with `report`
/// and the running `job`.
async fn answered(dir: &std::path::Path, report: StrataReport, job: Option<StrataJob>) -> Setup {
    let data = dir.to_path_buf();
    let s = setup(true, move |c| c.data_dir = Some(data)).await;
    *s.pc.strata_info.lock().unwrap() = Some(report);
    *s.pc.strata_job.lock().unwrap() = job;
    let mut b = logged_in(&s.url).await;
    assert_eq!(page(&mut b).await["stale"], false);
    s
}

/// The proxy of `s` started again, with the PC asleep.
async fn restarted_asleep(s: &Setup) -> Browser {
    s.pc.awake.store(false, Ordering::SeqCst);
    logged_in_again(&serve_proxy(restarted(s)).await).await
}

#[tokio::test]
async fn a_restarted_proxy_shows_the_last_answer_while_the_pc_sleeps() {
    let dir = data_dir("restart");
    let mut report = strata_info(true);
    report.info.update_available = Some(true);
    report.info.benchmarks = vec![benchmark("IQ3_XXS", "ok")];
    let s = answered(&dir, report, None).await;

    let mut b = restarted_asleep(&s).await;
    let v = page(&mut b).await;
    assert!(v["problem"].as_str().unwrap().contains("asleep"), "{v}");
    assert_eq!(v["stale"], true, "{v}");
    assert_eq!(v["info"]["version"], "477ac13", "{v}");
    assert_eq!(v["info"]["update_available"], true, "{v}");
    assert_eq!(v["info"]["models"][0]["id"], "IQ3_XXS", "{v}");
    assert_eq!(v["info"]["benchmarks"][0]["model"], "IQ3_XXS", "{v}");
    let as_of = v["as_of"].as_str().unwrap_or_else(|| panic!("{v}"));
    assert!(as_of.contains(':'), "{v}");

    let html = b.page("/admin/strata/version").await;
    assert!(html.contains("477ac13"), "{html}");
    assert!(html.contains("Update available"), "{html}");
    assert!(html.contains(as_of), "{html}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.pc.wol_packets.load(Ordering::SeqCst), 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn an_answer_from_now_has_no_as_of() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    let mut b = logged_in(&s.url).await;
    assert_eq!(page(&mut b).await["as_of"], Value::Null);
}

#[tokio::test]
async fn a_job_running_at_the_last_answer_is_not_kept() {
    let dir = data_dir("job");
    let s = answered(
        &dir,
        strata_info(true),
        Some(job(StrataJobKind::Benchmark, StrataJobState::Running)),
    )
    .await;

    let mut b = restarted_asleep(&s).await;
    let v = page(&mut b).await;
    assert_eq!(v["stale"], true, "{v}");
    assert_eq!(v["info"]["job"], Value::Null, "{v}");
    let html = b.page("/admin/strata/version").await;
    let at = html
        .find(">Update Strata<")
        .unwrap_or_else(|| panic!("{html}"));
    let tag = &html[html[..at].rfind("<button").unwrap()..at];
    assert!(!tag.contains("disabled"), "{tag}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn an_unreadable_last_answer_counts_as_none() {
    let dir = data_dir("broken");
    let s = answered(&dir, strata_info(true), None).await;
    std::fs::write(dir.join("strata-last.json"), "{ kaputt").unwrap();

    let mut b = restarted_asleep(&s).await;
    let v = page(&mut b).await;
    assert!(v["problem"].as_str().unwrap().contains("asleep"), "{v}");
    assert_eq!(v["stale"], false, "{v}");
    assert_eq!(v["info"], Value::Null, "{v}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn update_from_the_kept_answer_wakes_the_pc() {
    let dir = data_dir("update");
    let s = answered(&dir, strata_info(true), None).await;

    let mut b = restarted_asleep(&s).await;
    assert_eq!(page(&mut b).await["stale"], true);
    let resp = b.call("strata-job", &[("kind", "update")]).await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    assert!(s.pc.wol_packets.load(Ordering::SeqCst) > 0);
    assert_eq!(last_body(&s)["kind"], "update");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Strata as `install` with an old Strata folder, served or not.
fn on(install: StrataInstall, old_folder: bool, served: bool) -> StrataReport {
    let mut report = strata_info(true);
    report.info.install = Some(install);
    report.info.old_strata_folder = old_folder;
    report.info.terminal_served = served;
    report
}

#[tokio::test]
async fn the_switch_and_the_removal_show_by_the_pc_s_state() {
    let s = setup(true, |_| {}).await;
    let b = logged_in(&s.url).await;
    for (report, switch, remove) in [
        (on(StrataInstall::Source, true, false), true, false),
        // An older PC service knows no switch.
        (on(StrataInstall::Source, false, false), false, false),
        (on(StrataInstall::Terminal, true, false), false, false),
        (on(StrataInstall::Terminal, true, true), false, true),
        (on(StrataInstall::Terminal, false, true), false, false),
    ] {
        let state = format!(
            "{:?}, old folder {}, served {}",
            report.info.install, report.info.old_strata_folder, report.info.terminal_served
        );
        *s.pc.strata_info.lock().unwrap() = Some(report);
        let html = b.page("/admin/strata/version").await;
        assert_eq!(
            html.contains("Switch to Strata Terminal"),
            switch,
            "{state}: {html}"
        );
        assert_eq!(
            html.contains("Remove old Strata folder"),
            remove,
            "{state}: {html}"
        );
    }
}

#[tokio::test]
async fn the_switch_wakes_the_pc_and_is_recorded() {
    let dir = data_dir("switch");
    let s = answered(&dir, on(StrataInstall::Source, true, false), None).await;
    let mut b = restarted_asleep(&s).await;
    assert_eq!(page(&mut b).await["stale"], true);
    let html = b.page("/admin/strata/version").await;
    assert!(html.contains("Switch to Strata Terminal"), "{html}");

    let resp = b
        .call("strata-job", &[("kind", "switch_to_terminal")])
        .await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    assert!(s.pc.wol_packets.load(Ordering::SeqCst) > 0);
    assert_eq!(last_body(&s), json!({"kind": "switch_to_terminal"}));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn the_switch_and_the_removal_land_in_the_history() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    b.call("strata-job", &[("kind", "switch_to_terminal")])
        .await;
    s.pc.update_job(|j| {
        j.state = StrataJobState::Failed;
        j.error = Some("The feed has no engine package for this PC.".into());
    });
    eventually("failure recorded", || {
        kinds(&s.state).contains(&EventKind::StrataJobFailed)
    })
    .await;
    b.call("strata-job", &[("kind", "remove_old_strata_folder")])
        .await;
    s.pc.update_job(|j| j.state = StrataJobState::Done);
    eventually("removal recorded", || {
        kinds(&s.state).contains(&EventKind::StrataJobDone)
    })
    .await;
    let details: Vec<_> = s
        .state
        .events
        .recent()
        .into_iter()
        .filter_map(|e| e.detail)
        .collect();
    for wanted in [
        "Switching to the Strata Terminal",
        "Switching to the Strata Terminal: The feed has no engine package for this PC.",
        "Removing the old Strata folder",
    ] {
        assert!(details.iter().any(|d| d == wanted), "{wanted}: {details:?}");
    }
}

// --- #296 the engine options of an installed model ---

/// The two models, the Qwen one with engine options set by hand.
fn with_engine_options() -> StrataReport {
    let mut report = with_two_models(None);
    report.info.models[0].user_args = Some(vec![
        "--threads".into(),
        "8".into(),
        "--control-vector".into(),
        "my vector.gguf".into(),
        "--no-mmap".into(),
    ]);
    report.info.models[0].started_args = Some(vec![
        "--native".into(),
        "a.gguf".into(),
        "--threads".into(),
        "8".into(),
    ]);
    report.info.models[1].user_args = Some(vec![]);
    report.info.models[1].started_args = Some(vec!["--native".into(), "b.gguf".into()]);
    report.info.models[0].env = Some(
        [("STRATA_PIN_BY_NEED", "1"), ("STRATA_NOTE", "a b=c")]
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .into(),
    );
    report.info.models[1].env = Some(Default::default());
    report
}

#[tokio::test]
async fn an_installed_model_shows_its_engine_options_one_per_line() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(with_engine_options());
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(html.matches(">Engine settings<").count(), 2, "{html}");
    assert_eq!(html.matches("Engine options").count(), 2, "{html}");
    assert!(
        html.contains("--threads 8\n--control-vector \"my vector.gguf\"\n--no-mmap"),
        "one option per line, a value with spaces quoted: {html}"
    );
    assert!(
        html.contains("Strata starts with: --native a.gguf --threads 8"),
        "{html}"
    );
    assert!(html.contains("none set by hand"), "{html}");
}

#[tokio::test]
async fn an_installed_model_shows_its_engine_environment_one_per_line() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(with_engine_options());
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(
        html.contains("STRATA_NOTE=a b=c\nSTRATA_PIN_BY_NEED=1"),
        "one NAME=value per line: {html}"
    );
    assert!(
        html.contains("Setup sets its own variables again"),
        "{html}"
    );
    assert!(
        html.contains("do not show here"),
        "secrets stay on the PC: {html}"
    );
}

#[tokio::test]
async fn the_active_models_engine_settings_say_strata_restarts() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(with_engine_options());
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(html.matches("Save and restart").count(), 1, "{html}");
    assert_eq!(
        html.matches("Strata restarts with them").count(),
        1,
        "{html}"
    );
}

#[tokio::test]
async fn a_strata_that_keeps_no_options_by_hand_gets_only_the_environment() {
    let s = setup(true, |_| {}).await;
    let mut report = with_engine_options();
    report.info.models[1].user_args = None;
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(
        html.matches("Engine options (user_args)").count(),
        1,
        "{html}"
    );
    assert_eq!(html.matches("Engine environment").count(), 2, "{html}");
    assert!(html.contains("need a newer Strata"), "{html}");
}

#[tokio::test]
async fn without_word_on_the_engine_environment_no_engine_settings_show() {
    let s = setup(true, |_| {}).await;
    let mut report = with_engine_options();
    // Older PC services: one from before the options, one from before the
    // job that saves both.
    report.info.models[0].user_args = None;
    report.info.models[0].started_args = None;
    report.info.models[0].env = None;
    report.info.models[1].env = None;
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert!(!html.contains("Engine options"), "{html}");
    assert!(!html.contains("Engine settings"), "{html}");
    assert!(!html.contains("Strata starts with"), "{html}");
}

#[tokio::test]
async fn an_active_preset_says_it_wins_over_the_engine_options() {
    let s = setup(true, |_| {}).await;
    let mut report = with_engine_options();
    report.info.models[0].presets = serde_json::from_value(json!({
        "latest": {"id": "p1", "name": "Full speed", "active": true, "state": "fresh",
            "settings": ["--kv-grow", "STRATA_PIN_BY_NEED=1", "per request temperature 0.6"]}
    }))
    .unwrap();
    // Saved but not applied, and set aside after a new graphics card.
    report.info.models[1].presets = serde_json::from_value(json!({
        "latest": {"id": "p2", "name": "Saved", "active": false}
    }))
    .unwrap();
    report.info.models.push(report.info.models[1].clone());
    report.info.models[2].id = "swift-IQ3_M".into();
    report.info.models[2].presets = serde_json::from_value(json!({
        "latest": {"id": "p3", "name": "Old card", "active": true, "state": "hard"}
    }))
    .unwrap();
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    assert_eq!(
        html.matches(
            "Preset Full speed is active and sets --kv-grow, STRATA_PIN_BY_NEED=1, which win over these."
        )
        .count(),
        1,
        "{html}"
    );
    assert_eq!(html.matches("win over these").count(), 1, "{html}");
}

// --- #306 turning a preset off ---

/// How often the Strata page offers *Turn off preset* when IQ3_XXS has a
/// preset (`active` or only saved) and the PC service reports its engine
/// environment or not.
async fn turn_off_buttons(active: bool, env: bool) -> usize {
    let s = setup(true, |_| {}).await;
    let mut report = with_engine_options();
    report.info.models[0].presets = serde_json::from_value(json!({
        "latest": {"id": "p1", "name": "Full speed", "active": active, "state": "fresh"}
    }))
    .unwrap();
    if !env {
        report.info.models[0].env = None;
    }
    *s.pc.strata_info.lock().unwrap() = Some(report);
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let html = b.page("/admin/strata").await;
    html.matches(">Turn off preset<").count()
}

#[tokio::test]
async fn only_the_active_preset_can_be_turned_off() {
    assert_eq!(turn_off_buttons(true, true).await, 1);
    assert_eq!(turn_off_buttons(false, true).await, 0);
}

#[tokio::test]
async fn a_pc_service_without_word_on_the_environment_gets_no_turn_off() {
    assert_eq!(turn_off_buttons(true, false).await, 0);
}

// --- #297 saving the engine options ---

async fn save_options(b: &mut Browser, text: &str) -> reqwest::Response {
    b.call(
        "strata-job",
        &[
            ("kind", "set_user_args"),
            ("model", "IQ3_XXS"),
            ("options", text),
        ],
    )
    .await
}

#[tokio::test]
async fn saved_engine_options_go_to_the_pc_service_as_a_list() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let text = "--threads 8\n\n  --control-vector \"my vector.gguf\" 1.0\r\n--say \"a \\\"b\\\"\" \"\"\n--dir \"C:\\\\My Models\\\\\" C:\\x\n";
    let resp = save_options(&mut b, text).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        last_body(&s),
        json!({"kind": "set_user_args", "model": "IQ3_XXS", "user_args": [
            "--threads", "8", "--control-vector", "my vector.gguf", "1.0",
            "--say", "a \"b\"", "", "--dir", "C:\\My Models\\", "C:\\x"
        ]})
    );
}

#[tokio::test]
async fn a_pasted_json_list_is_taken_as_it_is() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let resp = save_options(&mut b, " [\"--threads\", \"8\", \"--x\", \"a b\"]\n").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        last_body(&s)["user_args"],
        json!(["--threads", "8", "--x", "a b"])
    );
}

#[tokio::test]
async fn an_empty_field_removes_the_engine_options() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let resp = save_options(&mut b, "  \n").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(last_body(&s)["user_args"], json!([]));
}

#[tokio::test]
async fn a_line_without_an_option_is_refused_and_nothing_is_sent() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    for (text, says) in [
        ("--threads 8\nthreads 8", "Line 2"),
        ("--x \"open", "Line 1"),
        ("[\"--x\", 1]", "list"),
    ] {
        let resp = save_options(&mut b, text).await;
        assert_eq!(resp.status(), 400, "{text}");
        let body = resp.text().await.unwrap();
        assert!(body.contains(says), "{text}: {body}");
    }
    assert!(s.pc.job_bodies.lock().unwrap().is_empty());
}

// --- #305 saving engine settings ---

async fn save_settings(b: &mut Browser, options: Option<&str>, env: &str) -> reqwest::Response {
    let mut form = vec![
        ("kind", "set_engine_settings"),
        ("model", "IQ3_XXS"),
        ("env", env),
    ];
    if let Some(options) = options {
        form.push(("options", options));
    }
    b.call("strata-job", &form).await
}

#[tokio::test]
async fn saved_engine_settings_go_to_the_pc_service_together() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let env = "STRATA_PIN_BY_NEED=1\n\n  STRATA_NOTE =a b=c \r\nSTRATA_EMPTY=\n";
    let resp = save_settings(&mut b, Some("--threads 8"), env).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        last_body(&s),
        json!({"kind": "set_engine_settings", "model": "IQ3_XXS",
            "user_args": ["--threads", "8"],
            "env": {"STRATA_PIN_BY_NEED": "1", "STRATA_NOTE": "a b=c ", "STRATA_EMPTY": ""}})
    );
}

#[tokio::test]
async fn without_the_options_field_only_the_environment_is_sent() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    let resp = save_settings(&mut b, None, " {\"STRATA_X\": \"1\"}").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        last_body(&s),
        json!({"kind": "set_engine_settings", "model": "IQ3_XXS", "env": {"STRATA_X": "1"}})
    );
}

#[tokio::test]
async fn a_bad_environment_line_is_refused_and_nothing_is_sent() {
    let s = setup(true, |_| {}).await;
    let mut b = logged_in(&s.url).await;
    for (env, says) in [
        ("STRATA_X=1\nSTRATA_Y", "Line 2 is not NAME=value"),
        ("9X=1", "Line 1"),
        ("A-B=1", "not a variable name"),
        ("X=1\nX=2", "Line 2: X is given twice"),
        ("{\"X\": 1}", "object"),
        ("{\"A-B\": \"1\"}", "not a variable name"),
    ] {
        let resp = save_settings(&mut b, Some(""), env).await;
        assert_eq!(resp.status(), 400, "{env}");
        let body = resp.text().await.unwrap();
        assert!(body.contains(says), "{env}: {body}");
    }
    let resp = save_settings(&mut b, Some("threads 8"), "").await;
    assert_eq!(resp.status(), 400, "the options are checked too");
    assert!(s.pc.job_bodies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_pc_service_that_cannot_read_a_job_is_called_older_than_the_web_ui() {
    let s = setup(true, |_| {}).await;
    *s.pc.unknown_job.lock().unwrap() = Some("set_engine_settings");
    let mut b = logged_in(&s.url).await;
    let resp = save_settings(&mut b, None, "STRATA_X=1").await;
    assert_eq!(resp.status(), 400);
    let body = resp.text().await.unwrap();
    assert!(
        body.contains("The PC service is older than the web UI: update it in the PC area."),
        "{body}"
    );
}

// --- saved conversations ---

/// The PC reports Strata with IQ3_XXS and coder-IQ1_M, of which only
/// IQ3_XXS keeps conversations, and 3.2 GB of saved conversations.
async fn with_saved_conversations() -> (Setup, Browser) {
    let s = setup(true, |_| {}).await;
    let mut report = strata_info(true);
    report
        .info
        .models
        .push(model("coder-IQ1_M", Some("coder"), 30_000_000_000, false));
    *s.pc.strata_info.lock().unwrap() = Some(report);
    s.pc.set_conversation_cache(ConversationCache {
        keep: true,
        delete_after_hours: 72,
        bytes: 3_200_000_000,
        models: vec!["IQ3_XXS".into()],
    });
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    (s, b)
}

async fn keep_conversations(b: &mut Browser, keep: bool, hours: &str) -> reqwest::Response {
    b.call(
        "strata-conversations",
        &[
            ("keep", if keep { "true" } else { "false" }),
            ("delete_after_hours", hours),
        ],
    )
    .await
}

#[tokio::test]
async fn keep_conversations_sends_the_job_with_the_cleanup_choice() {
    let (s, mut b) = with_saved_conversations().await;
    let resp = keep_conversations(&mut b, true, "24").await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    assert_eq!(
        last_body(&s),
        json!({"kind": "set_conversation_cache", "keep": true, "delete_after_hours": 24})
    );
}

#[tokio::test]
async fn keep_conversations_sends_the_job_before_any_page_view() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    s.pc.set_conversation_cache(ConversationCache {
        keep: false,
        delete_after_hours: 72,
        bytes: 0,
        models: vec![],
    });
    let mut b = logged_in(&s.url).await;
    let resp = keep_conversations(&mut b, true, "72").await;
    assert_eq!(resp.status(), 200, "{}", resp.text().await.unwrap());
    assert_eq!(
        last_body(&s),
        json!({"kind": "set_conversation_cache", "keep": true, "delete_after_hours": 72})
    );
}

#[tokio::test]
async fn unknown_cleanup_choice_is_refused_before_the_pc_service() {
    let (s, mut b) = with_saved_conversations().await;
    let resp = keep_conversations(&mut b, true, "48").await;
    assert_eq!(resp.status(), 400);
    let text = resp.text().await.unwrap();
    assert!(
        text.contains("delete_after_hours"),
        "names the field: {text}"
    );
    assert!(s.pc.job_bodies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn keep_conversations_is_refused_while_the_pc_sleeps() {
    let (s, mut b) = with_saved_conversations().await;
    s.pc.awake.store(false, Ordering::SeqCst);
    let resp = keep_conversations(&mut b, true, "72").await;
    assert_eq!(resp.status(), 400);
    let text = resp.text().await.unwrap();
    assert!(text.contains("asleep"), "{text}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.pc.wol_packets.load(Ordering::SeqCst), 0);
    assert!(s.pc.job_bodies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn keep_conversations_is_refused_without_a_reported_conversation_cache() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    let mut b = logged_in(&s.url).await;
    page(&mut b).await;
    let resp = keep_conversations(&mut b, true, "72").await;
    assert_eq!(resp.status(), 400);
    let text = resp.text().await.unwrap();
    assert!(text.contains("reports no saved conversations"), "{text}");
    assert!(s.pc.job_bodies.lock().unwrap().is_empty());
}

#[tokio::test]
async fn strata_page_shows_the_disk_use_of_saved_conversations() {
    let (_s, b) = with_saved_conversations().await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("Saved conversations: 3.2 GB"), "{html}");
}

#[tokio::test]
async fn strata_page_names_models_that_do_not_keep_conversations() {
    let (_s, b) = with_saved_conversations().await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("Not for: coder-IQ1_M"), "{html}");
}

#[tokio::test]
async fn strata_page_hides_saved_conversations_for_an_older_pc_service() {
    let s = setup(true, |_| {}).await;
    *s.pc.strata_info.lock().unwrap() = Some(strata_info(true));
    let b = logged_in(&s.url).await;
    let html = b.page("/admin/strata").await;
    assert!(html.contains("IQ3_XXS"), "{html}");
    assert!(
        !html.contains("Keep conversations across restarts"),
        "{html}"
    );
}
