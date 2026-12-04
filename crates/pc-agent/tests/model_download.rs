//! The model download (#450): the PC service downloads a model's files
//! before setup runs, through Xet for Hugging Face files and over its own
//! ranged connections for any other host. Qwen4-35B-A3B's files too
//! (#454): sources in setup's order, the fallback to setup.

use crate::common;

use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use common::*;
use serde_json::{Value, json};
use strata_pc_agent::{managed::Managed, model_download::Limits};

const PIECE: u64 = 64 << 10;

/// Strata as setup leaves it with IQ3_XXS and coder-IQ1_M, and limits the
/// tests can wait out.
fn installed(s: &Setup) {
    let cfg = &s.agent.cfg;
    let config = |gguf: &str| {
        json!({"exe": "C:/Strata/engine/strata.exe", "args": ["--native", gguf], "port": 8080,
            "api_key": "old-key-0123456789", "reasoning_loop_recovery": "recover"})
    };
    let setup = SetupLeaves::new(&cfg.strata_dir, &cfg.strata_data_dir, "0123456789abcdef");
    setup
        .model("iq3_xxs", config("a.gguf"))
        .model("coder-iq1_m", config("b.gguf"))
        .download("IQ3_XXS", "a.gguf", "0123456789")
        .download("coder-IQ1_M", "b.gguf", "01234");
    s.agent
        .set_managed(Managed {
            strata_start: Some(setup.installation().run_script("iq3_xxs")),
            strata_args: vec![],
            strata_processes: Some(vec![format!("{}/", cfg.strata_dir.display())]),
            ..Default::default()
        })
        .unwrap();
    s.agent.model_download_limits.set(Limits {
        stall: Duration::from_millis(300),
        trickle_window: Duration::from_millis(300),
        trickle_bytes_per_sec: 1_000_000,
        no_progress: Duration::from_millis(1500),
        piece: PIECE,
        check: Duration::from_secs(5),
        install: Duration::from_secs(5),
        retry: Duration::from_millis(10),
        list_saved_every: Duration::from_secs(5),
    });
}

/// The folder setup downloads swift-IQ2_XS into.
fn folder(s: &Setup) -> PathBuf {
    s.agent
        .cfg
        .strata_data_dir
        .join("models")
        .join("swift-IQ2_XS")
}

/// A file of the list: its name, bytes and where it is served.
struct Listed {
    name: &'static str,
    bytes: Vec<u8>,
    url: String,
}

/// The files script answers with `files` in swift-IQ2_XS's folder.
fn files_script(s: &Setup, files: &[&Listed]) {
    let files: Vec<Value> = files
        .iter()
        .map(|f| {
            json!({"url": f.url, "name": f.name, "bytes": f.bytes.len(),
                "sha256": sha256(&f.bytes)})
        })
        .collect();
    s.fake.command(
        "python model files",
        FakeCommand {
            lines: vec![json!({"folder": folder(s), "files": files}).to_string()],
            ..FakeCommand::default()
        },
    );
}

/// A file on the host, listed.
fn hosted(host: &FakeFileHost, base: &str, name: &'static str, pieces: u64) -> Listed {
    let bytes = content((pieces * PIECE) as usize);
    host.file(name, bytes.clone(), "\"v1\"");
    Listed {
        name,
        bytes,
        url: format!("{base}/{name}"),
    }
}

async fn add_model(s: &Setup) -> Value {
    let (code, answer) = post(
        s,
        "/strata/jobs",
        json!({"kind": "add_model", "family": "swift", "size": "IQ2_XS", "context": 65536}),
    )
    .await;
    assert_eq!(code, 202, "{answer}");
    finished(s).await
}

fn on_disk(s: &Setup, name: &str) -> Option<Vec<u8>> {
    std::fs::read(folder(s).join(name)).ok()
}

/// Setup's runs (the folder's start script).
fn setups(s: &Setup) -> usize {
    s.fake.runs_of("START-HERE.bat").len()
}

fn job_lines(job: &Value) -> Vec<String> {
    job["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn add_model_downloads_the_model_files_before_setup() {
    let s = setup("dl-before-setup").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    let a = hosted(&host, &base, "a-00001-of-00002.gguf", 3);
    let b = hosted(&host, &base, "a-00002-of-00002.gguf", 2);
    files_script(&s, &[&a, &b]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
    assert_eq!(on_disk(&s, b.name), Some(b.bytes));
    assert_eq!(setups(&s), 1);
    // Setup ran after the files script and only once the files were down.
    let order: Vec<String> = s
        .fake
        .ran
        .lock()
        .unwrap()
        .iter()
        .map(|c| c.program.display().to_string())
        .collect();
    let script = order.iter().position(|p| p.contains("python")).unwrap();
    let setup = order
        .iter()
        .position(|p| p.ends_with("START-HERE.bat"))
        .unwrap();
    assert!(script < setup, "{order:?}");
    assert!(!folder(&s).join(format!("{}.download", a.name)).exists());
}

#[tokio::test]
async fn a_complete_file_is_not_downloaded_again() {
    let s = setup("dl-complete").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    let a = hosted(&host, &base, "a.gguf", 2);
    std::fs::create_dir_all(folder(&s)).unwrap();
    std::fs::write(folder(&s).join(a.name), &a.bytes).unwrap();
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert!(host.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_download_uses_the_download_connections_at_once() {
    let s = setup("dl-connections").await;
    installed(&s);
    let mut managed = s.agent.managed();
    managed.download_connections = Some(4);
    s.agent.set_managed(managed).unwrap();
    let (host, base) = FakeFileHost::start().await;
    host.pace_ms.store(20, Ordering::SeqCst);
    let a = hosted(&host, &base, "a.gguf", 8);
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(host.most_at_once.load(Ordering::SeqCst), 4);
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
}

#[tokio::test]
async fn a_stalled_connection_is_replaced() {
    let s = setup("dl-stall").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    host.stalls.store(1, Ordering::SeqCst);
    host.stall_after.store(1000, Ordering::SeqCst);
    let a = hosted(&host, &base, "a.gguf", 2);
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
    let rest = host
        .piece_requests(a.name)
        .into_iter()
        .filter(|r| r.range.is_some_and(|(from, _)| from % PIECE == 1000))
        .count();
    assert_eq!(rest, 1, "the rest of the stalled piece asked for once more");
}

#[tokio::test]
async fn a_trickling_connection_is_replaced() {
    let s = setup("dl-trickle").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    host.trickles.store(1, Ordering::SeqCst);
    host.trickle_bytes.store(10_000, Ordering::SeqCst);
    let a = hosted(&host, &base, "a.gguf", 2);
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
    let pieces = host.piece_requests(a.name);
    assert!(
        pieces.len() > 2,
        "a new request for the trickled piece: {pieces:?}"
    );
}

#[tokio::test]
async fn no_progress_fails_the_job_with_its_reason() {
    let s = setup("dl-no-progress").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    host.dead.store(true, Ordering::SeqCst);
    let a = hosted(&host, &base, "a.gguf", 2);
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "failed", "{done}");
    assert_eq!(done["error"], "a.gguf: no progress for 1 second", "{done}");
    assert_eq!(setups(&s), 0);
}

#[tokio::test]
async fn retry_continues_a_download_from_its_pieces() {
    let s = setup("dl-retry").await;
    installed(&s);
    let mut managed = s.agent.managed();
    managed.download_connections = Some(1);
    s.agent.set_managed(managed).unwrap();
    let (host, base) = FakeFileHost::start().await;
    let a = hosted(&host, &base, "a.gguf", 4);
    files_script(&s, &[&a]);
    // The first try gets two pieces, then the host stalls.
    *host.dead_after.lock().unwrap() = Some(2);
    let first = add_model(&s).await;
    assert_eq!(first["state"], "failed", "{first}");
    let before = host.piece_requests(a.name).len();
    *host.dead_after.lock().unwrap() = None;
    let again = add_model(&s).await;
    assert_eq!(again["state"], "done", "{again}");
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
    let asked: Vec<u64> = host.piece_requests(a.name)[before..]
        .iter()
        .filter_map(|r| r.range.map(|(from, _)| from / PIECE))
        .collect();
    assert_eq!(asked, vec![2, 3], "finished pieces are not asked for again");
}

#[tokio::test]
async fn a_changed_etag_starts_the_download_over() {
    let s = setup("dl-etag").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    let a = hosted(&host, &base, "a.gguf", 2);
    files_script(&s, &[&a]);
    // A piece list of an earlier try, from another version of the file.
    std::fs::create_dir_all(folder(&s)).unwrap();
    std::fs::write(folder(&s).join("a.gguf.download"), vec![0u8; a.bytes.len()]).unwrap();
    std::fs::write(
        folder(&s).join("a.gguf.download.pieces"),
        json!({"url": a.url, "etag": "\"v0\"", "total": a.bytes.len(), "piece": PIECE, "done": [0, 1]})
            .to_string(),
    )
    .unwrap();
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
    assert_eq!(host.piece_requests(a.name).len(), 2, "both pieces again");
}

#[tokio::test]
async fn a_file_changed_during_the_download_starts_over() {
    let s = setup("dl-changed").await;
    installed(&s);
    let mut managed = s.agent.managed();
    managed.download_connections = Some(1);
    s.agent.set_managed(managed).unwrap();
    let (host, base) = FakeFileHost::start().await;
    host.pace_ms.store(20, Ordering::SeqCst);
    let a = hosted(&host, &base, "a.gguf", 4);
    files_script(&s, &[&a]);
    let (code, answer) = post(
        &s,
        "/strata/jobs",
        json!({"kind": "add_model", "family": "swift", "size": "IQ2_XS", "context": 65536}),
    )
    .await;
    assert_eq!(code, 202, "{answer}");
    job_until(&s, "a started download", |j| {
        j["done_bytes"].as_u64().is_some_and(|d| d > 0)
    })
    .await;
    host.file(a.name, a.bytes.clone(), "\"v2\"");
    let done = finished(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
    let lines = job_lines(&done);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("a.gguf changed on 127.0.0.1")
                && l.ends_with("during the download, downloading it over")),
        "{lines:?}"
    );
}

#[tokio::test]
async fn a_host_without_ranges_downloads_over_one_connection() {
    let s = setup("dl-no-ranges").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    host.no_ranges.store(true, Ordering::SeqCst);
    let a = hosted(&host, &base, "a.gguf", 3);
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
    // The probe, then one request for the whole file.
    assert_eq!(host.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_damaged_file_is_downloaded_once_more() {
    let s = setup("dl-damaged-once").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    host.wrong_bytes.store(1, Ordering::SeqCst);
    let a = hosted(&host, &base, "a.gguf", 2);
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
    assert_eq!(host.piece_requests(a.name).len(), 4, "two downloads");
}

#[tokio::test]
async fn a_file_damaged_twice_fails_the_job() {
    let s = setup("dl-damaged-twice").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    host.wrong_bytes.store(2, Ordering::SeqCst);
    let a = hosted(&host, &base, "a.gguf", 2);
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "failed", "{done}");
    assert_eq!(
        done["error"],
        "a.gguf does not match the SHA-256 Strata pins for it"
    );
    assert_eq!(on_disk(&s, a.name), None);
    assert_eq!(setups(&s), 0);
}

#[tokio::test]
async fn the_job_shows_file_figures_and_speed_while_downloading() {
    let s = setup("dl-figures").await;
    installed(&s);
    let mut managed = s.agent.managed();
    managed.download_connections = Some(2);
    s.agent.set_managed(managed).unwrap();
    let (host, base) = FakeFileHost::start().await;
    // Two connections at 20 ms a chunk: the first file takes about 2.6 s,
    // over 2 s more than the speed needs to show.
    host.pace_ms.store(20, Ordering::SeqCst);
    let a = hosted(&host, &base, "a.gguf", 16);
    let b = hosted(&host, &base, "b.gguf", 1);
    files_script(&s, &[&a, &b]);
    let (code, answer) = post(
        &s,
        "/strata/jobs",
        json!({"kind": "add_model", "family": "swift", "size": "IQ2_XS", "context": 65536}),
    )
    .await;
    assert_eq!(code, 202, "{answer}");
    let job = job_until(&s, "download figures", |j| {
        j["bytes_per_sec"].as_u64().is_some_and(|b| b > 0)
            && j["done_bytes"].as_u64().is_some_and(|d| d > 0)
    })
    .await;
    assert_eq!(job["step"], "Downloading the model (file 1 of 2)", "{job}");
    assert_eq!(job["total_bytes"], 16 * PIECE, "{job}");
    assert!(job["percent"].as_u64().is_some(), "{job}");
    assert_eq!(finished(&s).await["state"], "done");
}

/// A Hugging Face file the fake Xet script downloads into its staging
/// folder.
fn xet_file(s: &Setup, name: &'static str, bytes: &[u8]) -> Listed {
    let staged = folder(s)
        .join(".model-download")
        .join("files")
        .join("IQ2_XS")
        .join(name);
    s.fake.command(
        "python hf download",
        FakeCommand {
            lines: vec![
                json!({"done": bytes.len() / 2, "total": bytes.len()}).to_string(),
                json!({"file": staged}).to_string(),
            ],
            creates: vec![(staged.clone(), String::from_utf8(bytes.to_vec()).unwrap())],
            ..FakeCommand::default()
        },
    );
    Listed {
        name,
        bytes: bytes.to_vec(),
        url: format!("https://huggingface.co/ukisai/Swift-GGUF/resolve/0123abcd/IQ2_XS/{name}"),
    }
}

#[tokio::test]
async fn huggingface_files_download_through_xet() {
    let s = setup("dl-xet").await;
    installed(&s);
    let a = xet_file(&s, "a.gguf", b"xet bytes of the model");
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
    let run = &s.fake.runs_of("python hf download")[0];
    assert_eq!(
        run.args[2..5],
        ["ukisai/Swift-GGUF", "0123abcd", "IQ2_XS/a.gguf"].map(String::from),
        "{:?}",
        run.args
    );
    assert!(
        run.env
            .contains(&("HF_XET_NUM_CONCURRENT_RANGE_GETS".into(), "16".into())),
        "{:?}",
        run.env
    );
    assert!(!folder(&s).join(".model-download").exists());
}

#[tokio::test]
async fn missing_hf_packages_are_installed_before_the_xet_download() {
    let s = setup("dl-xet-pip").await;
    installed(&s);
    s.fake.command(
        "python hf check",
        FakeCommand {
            exit: Some(1),
            ..FakeCommand::default()
        },
    );
    let a = xet_file(&s, "a.gguf", b"xet bytes");
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    let pip = s.fake.runs_of("python");
    let pip: Vec<_> = pip
        .iter()
        .filter(|c| c.args.get(1).is_some_and(|a| a == "pip"))
        .collect();
    assert_eq!(pip.len(), 1);
    assert!(
        pip[0]
            .args
            .ends_with(&["huggingface_hub>=1.0,<3".into(), "hf_xet>=1.1,<2".into()]),
        "{:?}",
        pip[0].args
    );
    assert_eq!(s.fake.runs_of("python hf download").len(), 1);
}

/// A file served as Hugging Face serves it, from a host on localhost that
/// stands for `huggingface.co`.
async fn on_the_hub(s: &Setup, name: &'static str) -> (Arc<FakeFileHost>, Listed) {
    let (host, addr) = FakeFileHost::start_at().await;
    s.agent.model_download_limits.set_xet_host(&addr);
    let bytes = content((2 * PIECE) as usize);
    host.file(name, bytes.clone(), "\"v1\"");
    let url = format!("http://{addr}/o/r/resolve/rev/IQ2_XS/{name}");
    (host, Listed { name, bytes, url })
}

#[tokio::test]
async fn a_failed_xet_download_falls_back_to_the_own_downloader() {
    let s = setup("dl-xet-fails").await;
    installed(&s);
    let (host, a) = on_the_hub(&s, "a.gguf").await;
    s.fake.command(
        "python hf download",
        FakeCommand {
            lines: vec![json!({"error": "RuntimeError: xet said no"}).to_string()],
            exit: Some(1),
            ..FakeCommand::default()
        },
    );
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
    assert!(!host.piece_requests(a.name).is_empty());
    assert!(
        job_lines(&done).contains(
            &"Model download: a.gguf through Hugging Face failed (RuntimeError: xet said no), downloading it directly"
                .to_string()
        ),
        "{done}"
    );
}

#[tokio::test]
async fn a_failed_package_install_falls_back_to_the_own_downloader() {
    let s = setup("dl-pip-fails").await;
    installed(&s);
    let (host, a) = on_the_hub(&s, "a.gguf").await;
    s.fake.command(
        "python hf check",
        FakeCommand {
            exit: Some(1),
            ..FakeCommand::default()
        },
    );
    s.fake.command(
        "python -m pip",
        FakeCommand {
            lines: lines(&["ERROR: no matching distribution"]),
            exit: Some(1),
            ..FakeCommand::default()
        },
    );
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
    assert!(!host.piece_requests(a.name).is_empty());
    assert!(
        job_lines(&done).contains(
            &"Model download: a.gguf through Hugging Face failed (pip ended with code 1: ERROR: no matching distribution), downloading it directly"
                .to_string()
        ),
        "{done}"
    );
    assert!(s.fake.runs_of("python hf download").is_empty());
}

#[tokio::test]
async fn a_family_without_a_file_list_leaves_the_download_to_setup() {
    let s = setup("dl-left-to-setup").await;
    installed(&s);
    s.fake.command(
        "python model files",
        FakeCommand {
            lines: vec![
                json!({"files": null, "reason": "setup downloads nvfp4 its own way"}).to_string(),
            ],
            ..FakeCommand::default()
        },
    );
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(setups(&s), 1);
    assert!(
        !job_lines(&done)
            .iter()
            .any(|l| l.starts_with("Model download")),
        "{done}"
    );
}

#[tokio::test]
async fn a_strata_that_cannot_name_its_files_leaves_the_download_to_setup() {
    let s = setup("dl-unnamed").await;
    installed(&s);
    s.fake.command(
        "python model files",
        FakeCommand {
            lines: vec![
                json!({"error": "AttributeError: module has no attribute 'model_hf'"}).to_string(),
            ],
            ..FakeCommand::default()
        },
    );
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(setups(&s), 1);
    assert!(
        job_lines(&done).contains(
            &"Model download: the Strata here does not name its files (AttributeError: module has no attribute 'model_hf'), so setup downloads them".to_string()
        ),
        "{done}"
    );
}

#[tokio::test]
async fn cancel_keeps_what_is_downloaded() {
    let s = setup("dl-cancel").await;
    installed(&s);
    // One connection at 30 ms a chunk: about 8 s for the file, far longer
    // than the cancel takes.
    let mut managed = s.agent.managed();
    managed.download_connections = Some(1);
    s.agent.set_managed(managed).unwrap();
    let (host, base) = FakeFileHost::start().await;
    host.pace_ms.store(30, Ordering::SeqCst);
    let a = hosted(&host, &base, "a.gguf", 16);
    files_script(&s, &[&a]);
    let (code, _) = post(
        &s,
        "/strata/jobs",
        json!({"kind": "add_model", "family": "swift", "size": "IQ2_XS", "context": 65536}),
    )
    .await;
    assert_eq!(code, 202);
    job_until(&s, "a started download", |j| {
        j["done_bytes"].as_u64().is_some_and(|d| d > 0)
    })
    .await;
    let (code, _) = post(&s, "/strata/job/cancel", json!({})).await;
    assert_eq!(code, 202);
    let done = finished(&s).await;
    assert_eq!(done["state"], "cancelled", "{done}");
    assert!(folder(&s).join("a.gguf.download").exists());
    assert!(folder(&s).join("a.gguf.download.pieces").exists());
    assert_eq!(setups(&s), 0);
}

#[tokio::test]
async fn set_pictures_downloads_missing_model_files_before_setup() {
    let s = setup("dl-pictures").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    let a = hosted(&host, &base, "b.gguf", 1);
    files_script(&s, &[&a]);
    let (code, answer) = post(
        &s,
        "/strata/jobs",
        json!({"kind": "set_pictures", "model": "coder-IQ1_M", "on": true}),
    )
    .await;
    assert_eq!(code, 202, "{answer}");
    let done = finished(&s).await;
    assert_eq!(s.fake.runs_of("python model files").len(), 1, "{done}");
    assert_eq!(on_disk(&s, a.name), Some(a.bytes));
    assert_eq!(setups(&s), 1, "{done}");
}

#[tokio::test]
async fn post_downloads_sets_the_connections_for_the_next_download() {
    let s = setup("dl-post-connections").await;
    installed(&s);
    let (code, _) = post(&s, "/downloads", json!({"connections": 2})).await;
    assert_eq!(code, 204);
    let (host, base) = FakeFileHost::start().await;
    host.pace_ms.store(20, Ordering::SeqCst);
    let a = hosted(&host, &base, "a.gguf", 6);
    files_script(&s, &[&a]);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(host.most_at_once.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn post_downloads_refuses_a_number_outside_1_to_32() {
    let s = setup("dl-post-range").await;
    for n in [0, 33] {
        let (code, answer) = post(&s, "/downloads", json!({"connections": n})).await;
        assert_eq!(code, 400, "{n}: {answer}");
        assert_eq!(answer["reason"], "Download connections must be 1 to 32");
    }
}

#[tokio::test]
async fn status_reports_the_download_connections() {
    let s = setup("dl-status").await;
    assert_eq!(get(&s, "/status").await["download_connections"], 16);
    let (code, _) = post(&s, "/downloads", json!({"connections": 8})).await;
    assert_eq!(code, 204);
    assert_eq!(get(&s, "/status").await["download_connections"], 8);
    let again = s.restarted();
    assert_eq!(again.status().await.download_connections, Some(8));
}

#[tokio::test]
async fn the_space_check_counts_a_half_finished_download() {
    let s = setup("dl-space").await;
    installed(&s);
    // 68 GB to download, 40 GB of it down already, 45 GB free: without
    // counting the half-finished file the job is refused for space. The
    // own download gives the file its whole length at its start, which is
    // what the disk has reserved for it.
    std::fs::create_dir_all(folder(&s)).unwrap();
    let part = std::fs::File::create(folder(&s).join("a.gguf.download")).unwrap();
    part.set_len(40_000_000_000).unwrap();
    *s.fake.disk_free.lock().unwrap() = Some(45_000_000_000);
    s.fake.command(
        "python model files",
        FakeCommand {
            lines: vec![json!({"files": null}).to_string()],
            ..FakeCommand::default()
        },
    );
    let (code, answer) = post(
        &s,
        "/strata/jobs",
        json!({"kind": "add_model", "family": "swift", "size": "IQ2_XS", "context": 65536}),
    )
    .await;
    assert_eq!(code, 202, "{answer}");
    finished(&s).await;
}

// ------------------------------------------------- Qwen4-35B-A3B (#454)

/// The folder setup keeps Qwen4-35B-A3B's files in.
fn qwen4_folder(s: &Setup) -> PathBuf {
    s.agent
        .cfg
        .strata_data_dir
        .join("models")
        .join("qwen4-35b-a3b")
}

/// A file of the list with its bytes and its sources in order.
struct SourcedFile {
    name: &'static str,
    bytes: Vec<u8>,
    urls: Vec<String>,
}

/// The files script answers as for a Qwen4-35B-A3B build, in its folder:
/// `files` with their sources, `left`, and the fallback to setup unless
/// `fallback` is off (as for a shard family).
fn script_with_sources(s: &Setup, files: &[&SourcedFile], left: &[(&str, &str)], fallback: bool) {
    let files: Vec<Value> = files
        .iter()
        .map(|f| {
            json!({"urls": f.urls, "name": f.name, "bytes": f.bytes.len(),
                "sha256": sha256(&f.bytes)})
        })
        .collect();
    let left: Vec<Value> = left
        .iter()
        .map(|(name, why)| json!({"name": name, "why": why}))
        .collect();
    let mut answer = json!({"folder": qwen4_folder(s), "files": files, "left": left});
    if fallback {
        answer["fallback"] = json!("setup");
    }
    s.fake.command(
        "python model files",
        FakeCommand {
            lines: vec![answer.to_string()],
            ..FakeCommand::default()
        },
    );
}

/// A file on `host`, with that one source.
fn sourced(host: &FakeFileHost, base: &str, name: &'static str, pieces: u64) -> SourcedFile {
    let listed = hosted(host, base, name, pieces);
    SourcedFile {
        name,
        bytes: listed.bytes,
        urls: vec![listed.url],
    }
}

fn on_qwen4_disk(s: &Setup, name: &str) -> Option<Vec<u8>> {
    std::fs::read(qwen4_folder(s).join(name)).ok()
}

#[tokio::test]
async fn a_qwen4_build_downloads_its_files_before_setup() {
    let s = setup("dl-qwen4").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    let model = sourced(&host, &base, "Qwen4-35B-A3B-Balanced.strata", 3);
    let ple = sourced(&host, &base, "Qwen4-35B-A3B-PLE-Q4.gguf", 2);
    script_with_sources(&s, &[&model, &ple], &[], true);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_qwen4_disk(&s, model.name), Some(model.bytes));
    assert_eq!(on_qwen4_disk(&s, ple.name), Some(ple.bytes));
    assert_eq!(setups(&s), 1, "{done}");
}

#[tokio::test]
async fn setups_leftover_part_is_deleted_when_the_service_downloads_the_file() {
    let s = setup("dl-qwen4-part").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    let model = sourced(&host, &base, "Qwen4-35B-A3B-Balanced.strata", 2);
    script_with_sources(&s, &[&model], &[], true);
    std::fs::create_dir_all(qwen4_folder(&s)).unwrap();
    let part = qwen4_folder(&s).join(format!("{}.part", model.name));
    let chunks = qwen4_folder(&s).join(format!("{}.part.chunks", model.name));
    std::fs::write(&part, b"setup's slow bytes").unwrap();
    std::fs::write(&chunks, b"[]").unwrap();
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert!(!part.exists(), "{} is still there: {done}", part.display());
    assert!(
        !chunks.exists(),
        "{} is still there: {done}",
        chunks.display()
    );
    assert_eq!(on_qwen4_disk(&s, model.name), Some(model.bytes));
}

#[tokio::test]
async fn a_whole_file_with_setups_part_beside_it_is_downloaded_again() {
    let s = setup("dl-qwen4-whole-part").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    let model = sourced(&host, &base, "Qwen4-35B-A3B-Balanced.strata", 2);
    script_with_sources(&s, &[&model], &[], true);
    std::fs::create_dir_all(qwen4_folder(&s)).unwrap();
    // The right size, but setup would not take it with its .part beside it.
    std::fs::write(
        qwen4_folder(&s).join(model.name),
        vec![0u8; model.bytes.len()],
    )
    .unwrap();
    std::fs::write(
        qwen4_folder(&s).join(format!("{}.part", model.name)),
        b"setup's slow bytes",
    )
    .unwrap();
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_qwen4_disk(&s, model.name), Some(model.bytes));
    assert_eq!(host.piece_requests(model.name).len(), 2, "{done}");
}

#[tokio::test]
async fn the_next_source_is_tried_when_one_fails() {
    let s = setup("dl-qwen4-next").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    let mut model = sourced(&host, &base, "Qwen4-35B-A3B-Balanced.strata", 2);
    // The first source has no such file.
    model.urls.insert(0, format!("{base}/missing.strata"));
    script_with_sources(&s, &[&model], &[], true);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    assert_eq!(on_qwen4_disk(&s, model.name), Some(model.bytes));
    let lines = job_lines(&done);
    assert!(
        lines.iter().any(|l| l
            .starts_with(&format!("Model download: {} from 127.0.0.1", model.name))
            && l.ends_with("trying the next source")),
        "{lines:?}"
    );
}

#[tokio::test]
async fn a_qwen4_file_no_source_delivers_is_left_to_setup() {
    let s = setup("dl-qwen4-setup").await;
    installed(&s);
    let (_host, base) = FakeFileHost::start().await;
    let model = SourcedFile {
        name: "Qwen4-35B-A3B-Balanced.strata",
        bytes: content(PIECE as usize),
        urls: vec![format!("{base}/missing.strata")],
    };
    script_with_sources(&s, &[&model], &[], true);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    let lines = job_lines(&done);
    assert!(
        lines.iter().any(|l| l
            .starts_with("Model download: no source delivered Qwen4-35B-A3B-Balanced.strata (")
            && l.ends_with("), so setup downloads it")),
        "{lines:?}"
    );
    assert_eq!(setups(&s), 1, "{done}");
}

#[tokio::test]
async fn a_shard_file_no_source_delivers_still_fails_the_job() {
    let s = setup("dl-shard-fails").await;
    installed(&s);
    let (_host, base) = FakeFileHost::start().await;
    let model = SourcedFile {
        name: "a.gguf",
        bytes: content(PIECE as usize),
        urls: vec![format!("{base}/missing.gguf")],
    };
    script_with_sources(&s, &[&model], &[], false);
    let done = add_model(&s).await;
    assert_eq!(done["state"], "failed", "{done}");
    assert_eq!(setups(&s), 0, "{done}");
}

#[tokio::test]
async fn a_file_the_script_cannot_work_out_is_left_to_setup_with_a_line() {
    let s = setup("dl-qwen4-left").await;
    installed(&s);
    let (host, base) = FakeFileHost::start().await;
    let model = sourced(&host, &base, "Qwen4-35B-A3B-Balanced.strata", 1);
    script_with_sources(
        &s,
        &[&model],
        &[(
            "the PLE table",
            "ValueError: the RAM of this PC is not known",
        )],
        true,
    );
    let done = add_model(&s).await;
    assert_eq!(done["state"], "done", "{done}");
    let lines = job_lines(&done);
    assert!(
        lines.contains(
            &"Model download: setup downloads the PLE table (ValueError: the RAM of this PC is not known)"
                .to_string()
        ),
        "{lines:?}"
    );
    assert_eq!(setups(&s), 1, "{done}");
}

#[tokio::test]
async fn the_script_gets_the_context_and_pictures_of_the_job() {
    let s = setup("dl-script-args").await;
    installed(&s);
    s.fake.command(
        "python model files",
        FakeCommand {
            lines: vec![json!({"files": null}).to_string()],
            ..FakeCommand::default()
        },
    );
    let (code, answer) = post(
        &s,
        "/strata/jobs",
        json!({"kind": "add_model", "family": "swift", "size": "IQ2_XS", "context": 65536,
            "pictures": true}),
    )
    .await;
    assert_eq!(code, 202, "{answer}");
    let done = finished(&s).await;
    let runs = s.fake.runs_of("python model files");
    assert_eq!(runs.len(), 1, "{done}");
    let args = &runs[0].args;
    let models = s.agent.cfg.strata_data_dir.join("models");
    let run_configs = strata_pc_agent::install::Installation::of(&s.agent.cfg)
        .dir()
        .display()
        .to_string();
    assert_eq!(
        args[args.len() - 6..],
        [
            "swift".to_string(),
            "IQ2_XS".into(),
            models.display().to_string(),
            "65536".into(),
            "yes".into(),
            run_configs,
        ],
        "{args:?}"
    );
}

#[tokio::test]
async fn the_script_gets_no_when_pictures_are_off() {
    let s = setup("dl-script-no-pictures").await;
    installed(&s);
    s.fake.command(
        "python model files",
        FakeCommand {
            lines: vec![json!({"files": null}).to_string()],
            ..FakeCommand::default()
        },
    );
    let done = add_model(&s).await;
    let runs = s.fake.runs_of("python model files");
    assert_eq!(runs.len(), 1, "{done}");
    let args = &runs[0].args;
    assert_eq!(args[args.len() - 2], "no", "{args:?}");
}
