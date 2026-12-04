//! The files a model uses, from its run config (#451): its size, what
//! Delete frees and what Delete removes, and the context of Qwen4-35B-A3B's
//! `.strata` builds, whose run configs setup writes for the
//! `strata-q4-lite` engine.

use crate::common;

use std::path::{Path, PathBuf};

use common::*;
use serde_json::{Value, json};
use strata_pc_agent::managed::Managed;

const KEY: &str = "key-0123456789abcdef";
/// Qwen4-35B-A3B's folder in the data folder (`qwen4_family.FAMILY`).
const QWEN4: &str = "models/qwen4-35b-a3b";

fn write(path: &Path, bytes: usize) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "x".repeat(bytes)).unwrap();
}

fn data(s: &Setup) -> PathBuf {
    s.agent.cfg.strata_data_dir.clone()
}

/// A GGUF model's run config as setup writes it, its file named relative
/// to the engine's folder.
fn gguf_config(args: Value) -> Value {
    json!({"exe": "C:/Strata/engine/strata.exe", "args": args, "port": 8080, "api_key": KEY})
}

/// A `.strata` build's run config as setup writes it for the
/// `strata-q4-lite` engine (`qwen4_family.engine_args`: `--model`,
/// `--ple-gguf`, `--max-ctx`, `--device`; the MTP sidecar in `qwen4_mtp`).
fn strata_build_config(s: &Setup, build: &str, context: u32) -> Value {
    let folder = data(s).join(QWEN4);
    let path = |name: &str| folder.join(name).display().to_string();
    json!({
        "exe": "component:strata-q4-lite/strata-q4-lite",
        "args": ["--model", path(&format!("Qwen4-35B-A3B-{build}.strata")),
                 "--ple-gguf", path("Qwen4-35B-A3B-PLE-Q4.gguf"),
                 "--max-ctx", context.to_string(), "--device", "0"],
        "arch": "qwen4exp_q4_lite",
        "model_name": "qwen4-35b-a3b",
        "tokenizer": data(s).join("packs").join(format!("qwen4-35b-a3b-{}", build.to_lowercase()))
            .join("tokenizer").display().to_string(),
        "qwen4_mtp": path("Qwen4-35B-A3B-MTP.strata"),
        "qwen4_mtp_mode": "auto",
        "port": 8080,
        "api_key": KEY,
    })
}

/// Strata with IQ3_XXS (active; download 10 bytes, pack 3) and
/// Qwen4-35B-A3B Compact (model 100 bytes, PLE table 40, MTP 7, its
/// tokenizer in its pack 2) at 128K context.
fn installed(s: &Setup) {
    let cfg = &s.agent.cfg;
    let leaves = strata_folder(s);
    std::fs::create_dir_all(&cfg.strata_dir).unwrap();
    std::fs::write(cfg.strata_dir.join("setup.py"), "").unwrap();
    leaves
        .model("iq3_xxs", gguf_config(json!(["--native", "a.gguf"])))
        .download("IQ3_XXS", "a.gguf", "0123456789")
        .pack("iq3_xxs", "vocab.json", "abc")
        .model(
            "qwen4-35b-a3b-compact",
            strata_build_config(s, "Compact", 131072),
        )
        .pack("qwen4-35b-a3b-compact", "tokenizer/vocab.json", "ab");
    let folder = data(s).join(QWEN4);
    write(&folder.join("Qwen4-35B-A3B-Compact.strata"), 100);
    write(&folder.join("Qwen4-35B-A3B-PLE-Q4.gguf"), 40);
    write(&folder.join("Qwen4-35B-A3B-MTP.strata"), 7);
    s.agent
        .set_managed(Managed {
            strata_start: Some(leaves.installation().run_script("iq3_xxs")),
            strata_args: vec![],
            strata_processes: Some(vec![format!("{}/", cfg.strata_dir.display())]),
            ..Default::default()
        })
        .unwrap();
}

/// Balanced beside Compact, with the same PLE table and MTP file (its own
/// model 200 bytes).
fn with_balanced(s: &Setup) {
    strata_folder(s).model(
        "qwen4-35b-a3b-balanced",
        strata_build_config(s, "Balanced", 65536),
    );
    write(
        &data(s).join(QWEN4).join("Qwen4-35B-A3B-Balanced.strata"),
        200,
    );
}

/// Strata's catalog with the Qwen4-35B-A3B family as `model_table` lists
/// it, each build with its own contexts (`qwen4_fit.contexts_for`: the
/// `.strata` builds up to 512K).
fn catalog_with_qwen4(s: &Setup) {
    let mut catalog: Value = serde_json::from_str(CATALOG).unwrap();
    let row = |build: &str, gb: f64| {
        json!({"model": build, "about": "a .strata build", "download_gb": gb, "experimental": false,
            "images": true, "ram_needed_gb": 16, "mem_total": false, "multi_file": false,
            "on_this_pc": "fits", "installed": true, "id": format!("qwen4-35b-a3b-{}", build.to_lowercase()),
            "qwen4": {"mode": "resident", "context": 65536,
                      "contexts": [8192, 32768, 65536, 131072, 262144, 524288]}})
    };
    catalog["catalog"].as_array_mut().unwrap().push(json!({
        "family": "qwen4-35b-a3b", "title": "Qwen Qwen4-35B-A3B", "about": "a mixture-of-experts model",
        "experimental": false, "images": true,
        "sizes": [row("Compact", 11.49), row("Balanced", 22.64)]}));
    s.fake.command(
        "python catalog",
        FakeCommand {
            lines: vec![catalog.to_string()],
            ..FakeCommand::default()
        },
    );
}

fn model<'a>(view: &'a Value, id: &str) -> &'a Value {
    view["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(id)))
        .unwrap_or_else(|| panic!("{id} is missing: {view}"))
}

async fn job(s: &Setup, body: Value) -> Value {
    let (code, answer) = post(s, "/strata/jobs", body).await;
    assert_eq!(code, 202, "{answer}");
    finished(s).await
}

async fn delete(s: &Setup, id: &str) {
    let done = job(s, json!({"kind": "delete", "model": id})).await;
    assert_eq!(done["state"], "done", "{done}");
}

// --- the size ---

#[tokio::test]
async fn a_strata_build_s_size_counts_the_files_its_run_config_names() {
    let s = setup("files-strata-size").await;
    installed(&s);
    let view = get(&s, "/strata").await;
    // Model, PLE table, MTP file and the tokenizer in its pack.
    assert_eq!(
        model(&view, "qwen4-35b-a3b-compact")["disk_bytes"],
        100 + 40 + 7 + 2,
        "{view}"
    );
}

#[tokio::test]
async fn a_file_two_models_use_counts_in_both_sizes() {
    let s = setup("files-shared-size").await;
    installed(&s);
    with_balanced(&s);
    let view = get(&s, "/strata").await;
    assert_eq!(
        model(&view, "qwen4-35b-a3b-compact")["disk_bytes"],
        100 + 40 + 7 + 2,
        "{view}"
    );
    assert_eq!(
        model(&view, "qwen4-35b-a3b-balanced")["disk_bytes"],
        200 + 40 + 7,
        "{view}"
    );
}

#[tokio::test]
async fn a_file_named_by_two_flags_counts_once() {
    let s = setup("files-named-twice").await;
    installed(&s);
    // Gyro's one file is --native, --ple-gguf and --native-dense-gguf at once.
    let gyro = data(&s).join("models/gyro-Gyro-S/Gyro-S.gguf");
    write(&gyro, 50);
    let path = gyro.display().to_string();
    strata_folder(&s).model(
        "gyro-gyro-s",
        gguf_config(json!([
            "--native",
            path,
            "--ple-gguf",
            path,
            "--native-dense-gguf",
            path
        ])),
    );
    let view = get(&s, "/strata").await;
    assert_eq!(model(&view, "gyro-Gyro-S")["disk_bytes"], 50, "{view}");
}

#[tokio::test]
async fn a_model_from_an_own_folder_shows_the_size_of_its_files() {
    let s = setup("files-own-size").await;
    installed(&s);
    let own = s.dir.join("My models").join("Model-IQ3_S.gguf");
    write(&own, 30);
    strata_folder(&s).model(
        "iq3_s",
        gguf_config(json!(["--native", own.display().to_string()])),
    );
    let view = get(&s, "/strata").await;
    assert_eq!(model(&view, "iq3_s")["disk_bytes"], 30, "{view}");
}

#[tokio::test]
async fn a_gguf_in_parts_counts_every_part() {
    let s = setup("files-parts").await;
    installed(&s);
    // The run config names the first part only.
    let folder = s.dir.join("My models");
    write(&folder.join("Model-IQ3_S-00001-of-00002.gguf"), 30);
    write(&folder.join("Model-IQ3_S-00002-of-00002.gguf"), 54);
    let first = folder.join("Model-IQ3_S-00001-of-00002.gguf");
    strata_folder(&s).model(
        "iq3_s",
        gguf_config(json!(["--native", first.display().to_string()])),
    );
    let view = get(&s, "/strata").await;
    assert_eq!(model(&view, "iq3_s")["disk_bytes"], 30 + 54, "{view}");
}

#[tokio::test]
async fn a_gguf_model_keeps_its_size_from_its_folders() {
    let s = setup("files-gguf-size").await;
    installed(&s);
    let view = get(&s, "/strata").await;
    assert_eq!(model(&view, "IQ3_XXS")["disk_bytes"], 10 + 3, "{view}");
}

#[tokio::test]
async fn strata_s_program_files_never_count_in_a_size() {
    let s = setup("files-program").await;
    installed(&s);
    let vector = strata_folder(&s).speed_projection_vector().vector();
    strata_folder(&s).config(
        "iq3_xxs",
        gguf_config(json!([
            "--native",
            "a.gguf",
            "--control-vector",
            vector.display().to_string()
        ])),
    );
    let view = get(&s, "/strata").await;
    assert_eq!(model(&view, "IQ3_XXS")["disk_bytes"], 10 + 3, "{view}");
}

// --- what Delete frees ---

#[tokio::test]
async fn what_delete_frees_leaves_out_files_another_model_uses() {
    let s = setup("files-frees-shared").await;
    installed(&s);
    with_balanced(&s);
    let view = get(&s, "/strata").await;
    assert_eq!(
        model(&view, "qwen4-35b-a3b-compact")["removable_bytes"],
        100 + 2,
        "{view}"
    );
    assert_eq!(
        model(&view, "qwen4-35b-a3b-balanced")["removable_bytes"],
        200,
        "{view}"
    );
}

#[tokio::test]
async fn what_delete_frees_leaves_out_files_outside_the_data_folder() {
    let s = setup("files-frees-own").await;
    installed(&s);
    let own = s.dir.join("My models").join("Model-IQ3_S.gguf");
    write(&own, 30);
    strata_folder(&s).model(
        "iq3_s",
        gguf_config(json!(["--native", own.display().to_string()])),
    );
    let view = get(&s, "/strata").await;
    assert_eq!(model(&view, "iq3_s")["removable_bytes"], 0, "{view}");
}

// --- Delete ---

#[tokio::test]
async fn deleting_a_strata_build_removes_the_files_only_it_uses() {
    let s = setup("files-delete-build").await;
    installed(&s);
    delete(&s, "qwen4-35b-a3b-Compact").await;
    let folder = data(&s).join(QWEN4);
    for gone in [
        folder.join("Qwen4-35B-A3B-Compact.strata"),
        folder.join("Qwen4-35B-A3B-PLE-Q4.gguf"),
        folder.join("Qwen4-35B-A3B-MTP.strata"),
        data(&s).join("packs/qwen4-35b-a3b-compact"),
        strata_folder(&s)
            .installation()
            .config_path("qwen4-35b-a3b-compact"),
    ] {
        assert!(!gone.exists(), "{} is still there", gone.display());
    }
    let view = get(&s, "/strata").await;
    assert_eq!(view["models"].as_array().unwrap().len(), 1, "{view}");
}

#[tokio::test]
async fn deleting_a_strata_build_keeps_the_files_another_model_uses() {
    let s = setup("files-delete-shared").await;
    installed(&s);
    with_balanced(&s);
    delete(&s, "qwen4-35b-a3b-Compact").await;
    let folder = data(&s).join(QWEN4);
    assert!(!folder.join("Qwen4-35B-A3B-Compact.strata").exists());
    for kept in [
        "Qwen4-35B-A3B-Balanced.strata",
        "Qwen4-35B-A3B-PLE-Q4.gguf",
        "Qwen4-35B-A3B-MTP.strata",
    ] {
        assert!(folder.join(kept).exists(), "{kept} is missing");
    }
}

#[tokio::test]
async fn deleting_keeps_files_outside_the_data_folder() {
    let s = setup("files-delete-own").await;
    installed(&s);
    let own = s.dir.join("My models").join("Model-IQ3_S.gguf");
    write(&own, 30);
    strata_folder(&s).model(
        "iq3_s",
        gguf_config(json!(["--native", own.display().to_string()])),
    );
    delete(&s, "iq3_s").await;
    assert!(own.exists());
    assert!(
        !strata_folder(&s)
            .installation()
            .config_path("iq3_s")
            .exists()
    );
}

// --- the context ---

#[tokio::test]
async fn a_strata_build_reports_its_context_from_max_ctx() {
    let s = setup("files-context-view").await;
    installed(&s);
    let view = get(&s, "/strata").await;
    assert_eq!(
        model(&view, "qwen4-35b-a3b-compact")["context"],
        131072,
        "{view}"
    );
}

#[tokio::test]
async fn switching_a_strata_build_s_context_rewrites_max_ctx() {
    let s = setup("files-context-set").await;
    installed(&s);
    catalog_with_qwen4(&s);
    let done = job(
        &s,
        json!({"kind": "set_context", "model": "qwen4-35b-a3b-Compact", "context": 65536}),
    )
    .await;
    assert_eq!(done["state"], "done", "{done}");
    let args = read_config(&s, "qwen4-35b-a3b-compact")["args"].clone();
    assert_eq!(args[4], "--max-ctx", "{args}");
    assert_eq!(args[5], "65536", "{args}");
    assert!(
        !args.as_array().unwrap().contains(&json!("--max-context")),
        "{args}"
    );
}

#[tokio::test]
async fn a_strata_build_reports_the_contexts_of_its_catalog_row() {
    let s = setup("files-context-list").await;
    installed(&s);
    catalog_with_qwen4(&s);
    let view = get(&s, "/strata").await;
    assert_eq!(
        model(&view, "qwen4-35b-a3b-compact")["contexts"],
        json!([8192, 32768, 65536, 131072, 262144, 524288]),
        "{view}"
    );
    assert_eq!(model(&view, "IQ3_XXS")["contexts"], Value::Null, "{view}");
}

#[tokio::test]
async fn a_strata_build_takes_a_context_of_its_own_list_above_256k() {
    let s = setup("files-context-512k").await;
    installed(&s);
    catalog_with_qwen4(&s);
    let done = job(
        &s,
        json!({"kind": "set_context", "model": "qwen4-35b-a3b-Compact", "context": 524288}),
    )
    .await;
    assert_eq!(done["state"], "done", "{done}");
    let view = get(&s, "/strata").await;
    assert_eq!(
        model(&view, "qwen4-35b-a3b-compact")["context"],
        524288,
        "{view}"
    );
}

#[tokio::test]
async fn a_strata_build_refuses_a_context_outside_its_own_list() {
    let s = setup("files-context-refused").await;
    installed(&s);
    catalog_with_qwen4(&s);
    let before = read_config(&s, "qwen4-35b-a3b-compact");
    let (code, answer) = post(
        &s,
        "/strata/jobs",
        json!({"kind": "set_context", "model": "qwen4-35b-a3b-Compact", "context": 1048576}),
    )
    .await;
    assert_eq!(code, 400, "{answer}");
    assert_eq!(read_config(&s, "qwen4-35b-a3b-compact"), before);
}
