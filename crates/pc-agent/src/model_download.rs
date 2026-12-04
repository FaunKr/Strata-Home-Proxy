//! The model download: before setup runs for a model, the PC service
//! downloads the model's files itself, so that setup finds them complete,
//! checks them against the SHA-256 it pins and does not download them
//! again.
//!
//! Which files: setup names them ([`FILES_SCRIPT`] asks the installed
//! `setup.py` for each file's address, name, size and SHA-256), so the
//! service keeps no table of its own. A file on `huggingface.co` comes
//! through `huggingface_hub` with `hf_xet` ([`HF_SCRIPT`]), which reads the
//! file's chunks from Hugging Face's Xet storage directly; any other host,
//! and a file whose Xet download fails, through [`own_download`]'s ranged
//! download over the download connections. Half-finished files keep a
//! name of their own (`<name>.download`, the staging folder), never
//! setup's `.part`: setup would take their gaps for bytes.

use std::{
    collections::VecDeque,
    io::{Read, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use crate::{
    agent::Agent,
    catalog::Size,
    command::CommandSpec,
    install::Installation,
    job::{JobContext, POLL, Step},
    jsonschema::exit_within,
    strata::script_command,
};

/// Prints the files setup downloads for a model as one JSON line:
/// `folder` and `files` (`url` or `urls` in setup's order, `name`,
/// `bytes`, `sha256`), `files: null` with a `reason` for a family setup
/// downloads its own way, or `error`. Qwen4-35B-A3B's answer also has
/// `left` (files it cannot work out, with why) and `fallback: "setup"`.
/// Arguments: family, size, the folder of the models, the context, `yes`
/// or `no` for pictures, the folder of the run configs. Runs as setup
/// runs; its first line names it for the tests' fake commands.
pub const FILES_SCRIPT: &str = r#"# model files
import importlib.util, json, sys, types
from pathlib import Path


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def qwen4(S, model, models, ctx, pictures, root):
    q4 = S.qwen4_family
    folder = S.qwen4_folder(types.SimpleNamespace(models_dir=str(models), gguf_dir=None))
    files, left = [], []

    def add(name, urls, size, sha):
        if urls:
            files.append({"urls": urls, "name": name, "bytes": size, "sha256": sha})
        else:
            left.append({"name": name, "why": "no download source lists it"})

    def why(e):
        return f"{type(e).__name__}: {e}"

    if q4.is_gguf_build(model):
        for role in ["shard1", "shard2"] + (["mmproj"] if pictures else []):
            try:
                name, size, sha = q4.gguf_files(model)[role]
                add(name.rsplit("/", 1)[-1], S.qwen4_gguf_urls(role, model), size, sha)
            except Exception as e:
                left.append({"name": f"the {role} file of {model}", "why": why(e)})
        return folder, files, left
    names = []
    try:
        names.append(q4.build_file(model))
    except Exception as e:
        left.append({"name": f"the model file of {model}", "why": why(e)})
    try:
        mcp = load("strata_mcp_files", Path.cwd() / "tools" / "strata_mcp.py")
        s = mcp.Strata(root, Path.cwd())
        hw = s.hardware()
        row = s.qwen4_fit_row(model, hw.get("ram_gb"), s.engine_gpus(hw), ctx, pictures)
        if row is None:
            raise ValueError("the RAM of this PC is not known")
    except Exception as e:
        # Which PLE table, and whether the picture reader and MTP count, depend on the PC.
        left.append({"name": "the PLE table", "why": why(e)})
        if pictures and any(q4.vision_ready(model, b) for b in ("cuda", "hip")):
            left.append({"name": q4.VISION_FILE, "why": why(e)})
        if q4.DEFAULT_MTP and any(q4.mtp_ready(model, b) for b in ("cuda", "hip")):
            left.append({"name": q4.MTP_FILE, "why": why(e)})
        row = None
    if row is not None:
        backend = row.get("backend")
        names.append(q4.ple_file(row["ple"]))
        if pictures and q4.vision_ready(model, backend):
            names.append(q4.VISION_FILE)
        auto = q4.DEFAULT_MTP_MODE == "auto"
        if q4.DEFAULT_MTP and q4.mtp_ready(model, backend) and (not auto or row.get("mtp_default")):
            names.append(q4.MTP_FILE)
        if q4.DEFAULT_LOOP and q4.loop_ready(model, backend):
            names.append(q4.LOOP_FILE)
    for name in names:
        try:
            # Setup tries the first address of each source.
            urls = [found[0] for found in (q4.urls_for(name, src) for src in q4.sources()) if found]
            size, sha = q4.FILES.get(name, (None, None))
            add(name, urls, size, sha)
        except Exception as e:
            left.append({"name": name, "why": why(e)})
    return folder, files, left


out = {}
try:
    S = load("strata_setup_files", Path.cwd() / "setup.py")
    family, model, models = sys.argv[1], sys.argv[2], Path(sys.argv[3])
    ctx, pictures, root = int(sys.argv[4]), sys.argv[5] == "yes", sys.argv[6]
    own = set()
    for group in ("OWN_PATH_FAMILIES", "HY4_FAMILIES", "INKLING_FAMILIES", "LING32_FAMILIES"):
        own |= set(getattr(S, group, ()))
    fam = S.FAMILIES.get(family)
    if family in getattr(S, "QWEN4_FAMILIES", ()):
        folder, files, left = qwen4(S, model, models, ctx, pictures, root)
        out = {"folder": str(folder), "files": files, "left": left, "fallback": "setup"}
    elif family in own or fam is None or fam.get("ready") or not fam.get("hf"):
        out = {"files": None, "reason": f"setup downloads {family} its own way"}
    else:
        folder = models / (fam["tag"] + model)
        base = S.model_hf(fam, model)
        shared = [p for p in models.glob("*/Qwen3.8-Flash-Next-GSQ-RCO-*-00002-of-00002.gguf") if S.done(p)]
        files = []
        for i in range(1, S.model_shards(fam, model) + 1):
            name = S.model_file(fam, model, i)
            dst = folder / name
            if dst.exists() and S.done(dst):
                continue
            if family in ("qwen", "coder") and name.endswith("00002-of-00002.gguf") and shared and not dst.exists():
                continue
            url = base + name
            pin = S.file_pin(url)
            if pin is None and name in fam.get("sha256", {}):
                pin = tuple(fam["sha256"][name])
            if S.model_source() == "modelscope":
                ms = S.ms_file(url)
                if ms is not None:
                    url = S.ms_url(*ms)
            files.append({"url": url, "name": name, "bytes": pin[0] if pin else None, "sha256": pin[1] if pin else None})
        out = {"folder": str(folder), "files": files}
except BaseException as e:
    out = {"error": f"{type(e).__name__}: {e}"}
print(json.dumps(out))
"#;

/// Downloads one file of a Hugging Face repository with `huggingface_hub`
/// (through `hf_xet`) into a staging folder. Prints `done` and `total`
/// bytes once a second, then `file` (where it is) or `error`. Arguments:
/// repository, revision, path in it, the staging folder, the size.
pub const HF_SCRIPT: &str = r#"# hf download
import json, os, sys, threading
repo, rev, path, dest, total = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], int(sys.argv[5] or 0)
result = {}
def run():
    try:
        from huggingface_hub import hf_hub_download
        result["file"] = hf_hub_download(repo_id=repo, filename=path, revision=rev, local_dir=dest)
    except BaseException as e:
        result["error"] = f"{type(e).__name__}: {e}"
def have():
    n = 0
    for root, _dirs, files in os.walk(dest):
        for f in files:
            try:
                n += os.path.getsize(os.path.join(root, f))
            except OSError:
                pass
    return n
t = threading.Thread(target=run, daemon=True)
t.start()
while t.is_alive():
    print(json.dumps({"done": have(), "total": total}), flush=True)
    t.join(1.0)
print(json.dumps(result or {"error": "no answer"}), flush=True)
"#;

/// Names the package check for the test fakes.
const HF_CHECK: &str = "# hf check\nimport huggingface_hub, hf_xet\n";
/// What a Xet download needs in Strata's Python (3.12 in the Terminal).
pub const HF_REQUIREMENTS: [&str; 2] = ["huggingface_hub>=1.0,<3", "hf_xet>=1.1,<2"];
/// The host whose files come through Xet.
const HF_HOST: &str = "huggingface.co";
/// Beside the model's files: the Xet download's staging folder.
const STAGING: &str = ".model-download";
/// Suffix of a file the own download writes, and of its piece list.
const PART: &str = ".download";
const PIECES: &str = ".download.pieces";
/// Setup's own half-finished download beside a file, and its chunk list.
const SETUP_PART: &str = ".part";
const SETUP_CHUNKS: &str = ".part.chunks";

/// The limits of a model download, which tests can shorten.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// A connection that gets no byte for this long is dropped.
    pub stall: Duration,
    /// A connection is measured over this window ...
    pub trickle_window: Duration,
    /// ... and dropped below this many bytes per second.
    pub trickle_bytes_per_sec: u64,
    /// A file without a new byte for this long fails the job.
    pub no_progress: Duration,
    /// Bytes per piece of a ranged download.
    pub piece: u64,
    /// How long the package check and install may take.
    pub check: Duration,
    pub install: Duration,
    /// Wait before a dropped piece is asked for again.
    pub retry: Duration,
    /// How often a ranged download saves its piece list.
    pub list_saved_every: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            stall: Duration::from_secs(20),
            trickle_window: Duration::from_secs(20),
            trickle_bytes_per_sec: 1_000_000,
            no_progress: Duration::from_secs(300),
            piece: 32 << 20,
            // Strata detects the hardware for a Qwen4 list, slow on some cards.
            check: Duration::from_secs(180),
            install: Duration::from_secs(300),
            retry: Duration::from_secs(1),
            list_saved_every: Duration::from_secs(5),
        }
    }
}

/// The [`Limits`] a service uses and the host whose files come through
/// Xet, which tests can change.
pub struct LimitsSetting {
    inner: Mutex<Limits>,
    xet_host: Mutex<String>,
}

impl Default for LimitsSetting {
    fn default() -> Self {
        Self {
            inner: Mutex::default(),
            xet_host: Mutex::new(HF_HOST.into()),
        }
    }
}

impl LimitsSetting {
    /// For tests: limits they can wait out.
    pub fn set(&self, limits: Limits) {
        *self.inner.lock().unwrap() = limits;
    }

    /// For tests: a host on localhost that stands for `huggingface.co`.
    pub fn set_xet_host(&self, host: &str) {
        *self.xet_host.lock().unwrap() = host.into();
    }

    fn get(&self) -> Limits {
        *self.inner.lock().unwrap()
    }

    fn xet_host(&self) -> String {
        self.xet_host.lock().unwrap().clone()
    }
}

/// What [`FILES_SCRIPT`] prints.
#[derive(Debug, Deserialize, PartialEq)]
pub struct FileList {
    #[serde(default)]
    pub folder: Option<PathBuf>,
    #[serde(default)]
    pub files: Option<Vec<ModelFile>>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    /// Files the script cannot work out: setup downloads them.
    #[serde(default)]
    pub left: Vec<LeftFile>,
    /// `setup`: a file no source delivers is left to setup.
    #[serde(default)]
    pub fallback: Option<String>,
}

/// A file the script leaves to setup, and why.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct LeftFile {
    pub name: String,
    pub why: String,
}

/// One file of a model, as setup names it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ModelFile {
    /// Where the file is, when it has one source.
    #[serde(default)]
    pub url: String,
    /// Its sources in setup's order; `url` when there are none.
    #[serde(default)]
    pub urls: Vec<String>,
    pub name: String,
    #[serde(default)]
    pub bytes: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
}

impl ModelFile {
    /// The file's sources, in the order they are tried.
    pub fn sources(&self) -> Vec<String> {
        if self.urls.is_empty() {
            vec![self.url.clone()]
        } else {
            self.urls.clone()
        }
    }

    /// The file with `url` as its one source.
    fn with_one_source(&self, url: &str) -> Self {
        Self {
            url: url.into(),
            urls: Vec::new(),
            ..self.clone()
        }
    }
}

/// What the files script answered.
#[derive(Debug, PartialEq)]
pub enum Files {
    /// The files to download into `folder`.
    Download {
        folder: PathBuf,
        files: Vec<ModelFile>,
        /// Files setup downloads, and why.
        left: Vec<LeftFile>,
        /// Whether a file no source delivers is left to setup.
        setup_takes_over: bool,
    },
    /// Setup downloads this family its own way.
    LeftToSetup,
    /// The Strata here does not name its files, for this reason.
    Unnamed(String),
}

/// Reads the files script's output: its last line that is a JSON object.
pub fn read_files(lines: &[String]) -> Files {
    let Some(list) = lines
        .iter()
        .rev()
        .find_map(|l| serde_json::from_str::<FileList>(l.trim()).ok())
    else {
        return Files::Unnamed(match lines.iter().rev().find(|l| !l.trim().is_empty()) {
            Some(last) => last.trim().to_string(),
            None => "no answer".into(),
        });
    };
    if let Some(error) = list.error {
        return Files::Unnamed(error);
    }
    match (list.folder, list.files) {
        (_, None) => Files::LeftToSetup,
        (Some(folder), Some(files)) => Files::Download {
            folder,
            files,
            left: list.left,
            setup_takes_over: list.fallback.as_deref() == Some("setup"),
        },
        (None, Some(_)) => Files::Unnamed("no folder".into()),
    }
}

/// Before setup runs for `size`: downloads each of its files that is not
/// complete yet, one at a time. Leaves the download to setup when Strata
/// does not name the files.
pub(crate) async fn download(
    job: &JobContext,
    install: &Installation,
    size: &Size,
    context: u32,
    pictures: bool,
) -> Result<(), Step> {
    let agent = job.agent();
    let models = agent.cfg.strata_data_dir.join("models");
    let spec = script_command(
        agent,
        install,
        FILES_SCRIPT,
        vec![
            size.family.clone(),
            size.size.clone(),
            models.display().to_string(),
            context.to_string(),
            if pictures { "yes" } else { "no" }.into(),
            install.dir().display().to_string(),
        ],
        Vec::new(),
    );
    let limits = agent.model_download_limits.get();
    let lines = match output_of(agent, &spec, limits.check, &|| job.cancelled()).await {
        Ok(lines) => lines,
        Err(why) if job.cancelled() => {
            let _ = why;
            return Err(Step::Cancelled);
        }
        Err(why) => vec![why],
    };
    if let Some(last) = lines.iter().rev().find(|l| !l.trim().is_empty()) {
        tracing::info!(
            "Model download: the file list for {} {} answered {last}",
            size.family,
            size.size
        );
    }
    let (folder, files, setup_takes_over) = match read_files(&lines) {
        Files::Download {
            folder,
            files,
            left,
            setup_takes_over,
        } => {
            for file in left {
                note(
                    job,
                    &format!(
                        "Model download: setup downloads {} ({})",
                        file.name, file.why
                    ),
                );
            }
            (folder, files, setup_takes_over)
        }
        Files::LeftToSetup => {
            tracing::info!(
                "Model download: setup downloads {} its own way",
                size.family
            );
            return Ok(());
        }
        Files::Unnamed(why) => {
            note(
                job,
                &format!(
                    "Model download: the Strata here does not name its files ({why}), so setup downloads them"
                ),
            );
            return Ok(());
        }
    };
    let wanted: Vec<ModelFile> = files
        .into_iter()
        .filter(|f| !complete(&folder.join(&f.name), f.bytes))
        .collect();
    let count = wanted.len();
    let packages = Packages::default();
    for (i, file) in wanted.iter().enumerate() {
        let step = format!("Downloading the model (file {} of {count})", i + 1);
        remove_setups_part(&folder, &file.name).await;
        let sources = file.sources();
        let mut last_failure = None;
        for (n, url) in sources.iter().enumerate() {
            match get_file(
                job,
                install,
                &packages,
                &folder,
                &file.with_one_source(url),
                &step,
            )
            .await
            {
                Ok(()) => {
                    last_failure = None;
                    break;
                }
                Err(Step::Failed(why)) => {
                    if n + 1 < sources.len() {
                        cleanup(&folder, &file.name).await;
                        note(
                            job,
                            &format!(
                                "Model download: {} from {} failed ({why}), trying the next source",
                                file.name,
                                host(url)
                            ),
                        );
                    }
                    last_failure = Some(why);
                }
                Err(other) => return Err(other),
            }
        }
        match last_failure {
            None => {}
            Some(why) if setup_takes_over => {
                cleanup(&folder, &file.name).await;
                note(
                    job,
                    &format!(
                        "Model download: no source delivered {} ({why}), so setup downloads it",
                        file.name
                    ),
                );
            }
            // The pieces stay for Retry.
            Some(why) => return Err(Step::Failed(why)),
        }
    }
    Ok(())
}

/// Setup's own half-finished download of `name`: setup takes a whole file
/// only when none lies beside it.
fn setups_part(folder: &Path, name: &str) -> [PathBuf; 2] {
    [
        folder.join(format!("{name}{SETUP_PART}")),
        folder.join(format!("{name}{SETUP_CHUNKS}")),
    ]
}

async fn remove_setups_part(folder: &Path, name: &str) {
    for path in setups_part(folder, name) {
        remove(&path).await;
    }
}

/// A line of the job that also goes to the service's log, where it stays
/// once setup's output has pushed it out of the job's last lines.
fn note(job: &JobContext, line: &str) {
    tracing::info!("{line}");
    job.line(line);
}

/// A file at its final name with its full size and no half-finished
/// download of setup beside it: setup checks it.
fn complete(path: &Path, bytes: Option<u64>) -> bool {
    if let (Some(folder), Some(name)) = (path.parent(), path.file_name())
        && setups_part(folder, &name.to_string_lossy())
            .iter()
            .any(|p| p.exists())
    {
        return false;
    }
    match (std::fs::metadata(path), bytes) {
        (Ok(m), Some(bytes)) => m.is_file() && m.len() == bytes,
        (Ok(m), None) => m.is_file(),
        _ => false,
    }
}

/// Downloads `file` into `folder`, checks it and gives it its name; a
/// mismatch is downloaded once more.
async fn get_file(
    job: &JobContext,
    install: &Installation,
    packages: &Packages,
    folder: &Path,
    file: &ModelFile,
    step: &str,
) -> Result<(), Step> {
    tokio::fs::create_dir_all(folder)
        .await
        .map_err(|e| format!("{}: {e}", folder.display()))?;
    let target = folder.join(&file.name);
    for attempt in 0..2 {
        job.step(step);
        job.line(&format!("Downloading {}", file.name));
        let got = download_once(job, install, packages, folder, file, step).await?;
        if let Some(sha) = &file.sha256 {
            job.step(&format!("Checking {}", file.name));
            if !matches(job, &got, sha).await? {
                remove(&got).await;
                if attempt == 0 {
                    note(
                        job,
                        &format!(
                            "{} does not match its SHA-256, downloading it once more",
                            file.name
                        ),
                    );
                    continue;
                }
                return Err(format!(
                    "{} does not match the SHA-256 Strata pins for it",
                    file.name
                )
                .into());
            }
        }
        tokio::fs::rename(&got, &target)
            .await
            .map_err(|e| format!("{}: {e}", target.display()))?;
        cleanup(folder, &file.name).await;
        job.line(&format!("{} downloaded", file.name));
        return Ok(());
    }
    unreachable!("the second attempt returns")
}

/// One download of `file`: through Xet for a Hugging Face file, else (or
/// when Xet fails) over the download connections. Gives where it is.
async fn download_once(
    job: &JobContext,
    install: &Installation,
    packages: &Packages,
    folder: &Path,
    file: &ModelFile,
    step: &str,
) -> Result<PathBuf, Step> {
    let xet_host = job.agent().model_download_limits.xet_host();
    if let Some(hf) = HfFile::of(&file.url, &xet_host) {
        match xet(job, install, packages, folder, file, &hf).await {
            Ok(path) => return Ok(path),
            Err(XetFailed::Step(step)) => return Err(step),
            Err(XetFailed::Why(why)) => {
                note(
                    job,
                    &format!(
                        "Model download: {} through Hugging Face failed ({why}), downloading it directly",
                        file.name
                    ),
                );
                let _ = tokio::fs::remove_dir_all(folder.join(STAGING)).await;
                job.step(step);
            }
        }
    }
    own_download(job, folder, file).await
}

async fn remove(path: &Path) {
    let _ = tokio::fs::remove_file(path).await;
}

/// Removes what the download of `name` left beside the final file.
async fn cleanup(folder: &Path, name: &str) {
    remove(&folder.join(format!("{name}{PART}"))).await;
    remove(&folder.join(format!("{name}{PIECES}"))).await;
    let _ = tokio::fs::remove_dir_all(folder.join(STAGING)).await;
}

/// Whether `path` has the SHA-256 `sha`; read on the blocking pool.
async fn matches(job: &JobContext, path: &Path, sha: &str) -> Result<bool, Step> {
    let agent = Arc::clone(job.agent());
    let path = path.to_path_buf();
    let sha = sha.to_ascii_lowercase();
    let hashed = tokio::task::spawn_blocking(move || -> Result<Option<String>, String> {
        let mut f = std::fs::File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            if agent.jobs.cancel_requested() {
                return Ok(None);
            }
            let n = f
                .read(&mut buf)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(Some(
            hasher
                .finalize()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect(),
        ))
    })
    .await
    .map_err(|e| e.to_string())??;
    match hashed {
        Some(got) => Ok(got == sha),
        None => Err(Step::Cancelled),
    }
}

/// The repository, revision and path of a file on `huggingface.co`.
#[derive(Debug, PartialEq)]
pub struct HfFile {
    pub repo: String,
    pub revision: String,
    pub path: String,
}

impl HfFile {
    /// `https://<xet_host>/<owner>/<name>/resolve/<revision>/<path>`;
    /// `xet_host` is `huggingface.co` but in tests.
    pub fn of(url: &str, xet_host: &str) -> Option<Self> {
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))?;
        let (host, rest) = rest.split_once('/')?;
        if host != xet_host {
            return None;
        }
        let mut parts = rest.splitn(5, '/');
        let (owner, name, resolve, revision, path) = (
            parts.next()?,
            parts.next()?,
            parts.next()?,
            parts.next()?,
            parts.next()?,
        );
        (resolve == "resolve" && !path.is_empty()).then(|| Self {
            repo: format!("{owner}/{name}"),
            revision: revision.into(),
            path: path.into(),
        })
    }
}

enum XetFailed {
    /// Ends the job (cancel, no progress).
    Step(Step),
    /// Falls back to the own download.
    Why(String),
}

/// Downloads `file` through `hf_xet` into the staging folder; installs the
/// packages first when Strata's Python lacks them.
async fn xet(
    job: &JobContext,
    install: &Installation,
    packages: &Packages,
    folder: &Path,
    file: &ModelFile,
    hf: &HfFile,
) -> Result<PathBuf, XetFailed> {
    let agent = job.agent();
    let limits = agent.model_download_limits.get();
    packages.ensure(job, install, &limits).await?;
    let staging = folder.join(STAGING);
    let files = staging.join("files");
    let connections = agent.managed().download_connections();
    let spec = script_command(
        agent,
        install,
        HF_SCRIPT,
        vec![
            hf.repo.clone(),
            hf.revision.clone(),
            hf.path.clone(),
            files.display().to_string(),
            file.bytes.map(|b| b.to_string()).unwrap_or_default(),
        ],
        vec![
            ("HF_HOME".into(), staging.join("home").display().to_string()),
            (
                "HF_XET_NUM_CONCURRENT_RANGE_GETS".into(),
                connections.to_string(),
            ),
            ("HF_XET_CHUNK_CACHE_SIZE_BYTES".into(), "0".into()),
            ("HF_HUB_DISABLE_PROGRESS_BARS".into(), "1".into()),
            ("HF_HUB_DISABLE_TELEMETRY".into(), "1".into()),
        ],
    );
    let mut run = agent
        .platform()
        .run(&spec)
        .map_err(|e| XetFailed::Why(format!("Python did not start: {e}")))?;
    let cancel = run.canceller();
    let mut meter = Meter::new();
    let mut answer: Option<HfAnswer> = None;
    let mut last_line = None;
    let mut tick = tokio::time::interval(POLL);
    loop {
        tokio::select! {
            line = run.next_line() => {
                let Some(line) = line else { break };
                match HfLine::read(&line) {
                    HfLine::Progress { done, total } => {
                        meter.saw(done);
                        job.download_figures(done, file.bytes.or(total), meter.speed());
                    }
                    HfLine::Answer(a) => answer = Some(a),
                    HfLine::Other(text) => last_line = Some(text),
                    HfLine::Blank => {}
                }
            }
            _ = tick.tick() => {
                if job.cancelled() {
                    cancel();
                    return Err(XetFailed::Step(Step::Cancelled));
                }
                if meter.idle() >= limits.no_progress {
                    cancel();
                    return Err(XetFailed::Step(no_progress(&file.name, limits.no_progress)));
                }
            }
        }
    }
    let code = run.wait().await;
    if job.cancelled() {
        return Err(XetFailed::Step(Step::Cancelled));
    }
    match answer {
        Some(HfAnswer {
            file: Some(path), ..
        }) if code == Some(0) && Path::new(&path).is_file() => Ok(PathBuf::from(path)),
        Some(HfAnswer {
            error: Some(error), ..
        }) => Err(XetFailed::Why(error)),
        _ => Err(XetFailed::Why(match (code, last_line) {
            (_, Some(last)) => last,
            (Some(code), None) => format!("it ended with code {code} without the file"),
            (None, None) => "it was ended".into(),
        })),
    }
}

/// A line of [`HF_SCRIPT`]'s output.
#[derive(Debug, PartialEq)]
enum HfLine {
    /// Bytes down so far, of `total` when the script knows it.
    Progress {
        done: u64,
        total: Option<u64>,
    },
    /// The end: the file or the error.
    Answer(HfAnswer),
    /// Anything else Python printed, such as a traceback's last line.
    Other(String),
    Blank,
}

impl HfLine {
    fn read(line: &str) -> Self {
        let line = line.trim();
        match serde_json::from_str::<HfAnswer>(line) {
            Ok(HfAnswer {
                done: Some(done),
                total,
                ..
            }) => HfLine::Progress {
                done,
                total: total.filter(|t| *t > 0),
            },
            Ok(a) => HfLine::Answer(a),
            Err(_) if line.is_empty() => HfLine::Blank,
            Err(_) => HfLine::Other(line.to_string()),
        }
    }
}

#[derive(Debug, Deserialize, PartialEq)]
struct HfAnswer {
    #[serde(default)]
    done: Option<u64>,
    #[serde(default)]
    total: Option<u64>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// Whether Strata's Python has the Xet packages: checked (and installed)
/// before the first Xet download of a job, then known for its other files.
#[derive(Default)]
struct Packages(Mutex<Option<Result<(), String>>>);

impl Packages {
    async fn ensure(
        &self,
        job: &JobContext,
        install: &Installation,
        limits: &Limits,
    ) -> Result<(), XetFailed> {
        if let Some(known) = self.0.lock().unwrap().clone() {
            return known.map_err(XetFailed::Why);
        }
        match ensure_packages(job, install, limits).await {
            Err(XetFailed::Why(why)) => {
                *self.0.lock().unwrap() = Some(Err(why.clone()));
                Err(XetFailed::Why(why))
            }
            Ok(()) => {
                *self.0.lock().unwrap() = Some(Ok(()));
                Ok(())
            }
            other => other,
        }
    }
}

/// Checks that Strata's Python has the Xet packages, and installs them
/// when not.
async fn ensure_packages(
    job: &JobContext,
    install: &Installation,
    limits: &Limits,
) -> Result<(), XetFailed> {
    let agent = job.agent();
    let cancelled = || job.cancelled();
    let check = script_command(agent, install, HF_CHECK, Vec::new(), Vec::new());
    match exit_within(agent, &check, limits.check, &cancelled).await {
        Ok((0, _)) => return Ok(()),
        _ if job.cancelled() => return Err(XetFailed::Step(Step::Cancelled)),
        _ => {}
    }
    // The Terminal's Python can come without pip: Python's own ensurepip
    // brings it; its answer does not count, pip's below does.
    let ensurepip = CommandSpec {
        args: ["-m", "ensurepip", "--default-pip"]
            .map(String::from)
            .to_vec(),
        ..check.clone()
    };
    let _ = exit_within(agent, &ensurepip, limits.install, &cancelled).await;
    if job.cancelled() {
        return Err(XetFailed::Step(Step::Cancelled));
    }
    let mut args = vec![
        "-m",
        "pip",
        "install",
        "--only-binary=:all:",
        "--disable-pip-version-check",
        "--no-input",
        "--no-warn-script-location",
    ];
    args.extend(HF_REQUIREMENTS);
    let pip = CommandSpec {
        args: args.iter().map(|a| a.to_string()).collect(),
        ..check
    };
    note(
        job,
        "Model download: installing huggingface_hub and hf_xet into Strata's Python",
    );
    match exit_within(agent, &pip, limits.install, &cancelled).await {
        Ok((0, _)) => Ok(()),
        _ if job.cancelled() => Err(XetFailed::Step(Step::Cancelled)),
        Ok((code, Some(last))) => Err(XetFailed::Why(format!(
            "pip ended with code {code}: {last}"
        ))),
        Ok((code, None)) => Err(XetFailed::Why(format!("pip ended with code {code}"))),
        Err(why) => Err(XetFailed::Why(format!("pip: {why}"))),
    }
}

/// The output of `spec`, ended after `limit` or on cancel.
async fn output_of(
    agent: &Agent,
    spec: &CommandSpec,
    limit: Duration,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<Vec<String>, String> {
    let mut run = agent
        .platform()
        .run(spec)
        .map_err(|e| format!("{} did not start: {e}", spec.program.display()))?;
    let cancel = run.canceller();
    let ended = tokio::time::Instant::now() + limit;
    let mut lines = Vec::new();
    let mut tick = tokio::time::interval(POLL);
    loop {
        tokio::select! {
            line = run.next_line() => match line {
                Some(line) => lines.push(line),
                None => break,
            },
            _ = tick.tick() => {
                if cancelled() {
                    cancel();
                    return Err("cancelled".into());
                }
                if tokio::time::Instant::now() >= ended {
                    cancel();
                    return Err(format!("no answer within {limit:?}"));
                }
            }
        }
    }
    run.wait().await;
    Ok(lines)
}

fn no_progress(name: &str, limit: Duration) -> Step {
    let minutes = limit.as_secs() / 60;
    let span = match (minutes, limit.as_secs().max(1)) {
        (1, _) => "1 minute".to_string(),
        (0, 1) => "1 second".to_string(),
        (0, secs) => format!("{secs} seconds"),
        (minutes, _) => format!("{minutes} minutes"),
    };
    Step::Failed(format!("{name}: no progress for {span}"))
}

/// Measures a download: its speed over the last seconds and how long it
/// has had no new byte.
struct Meter {
    samples: VecDeque<(Instant, u64)>,
    last: u64,
    moved: Instant,
}

impl Meter {
    fn new() -> Self {
        Self {
            samples: VecDeque::new(),
            last: 0,
            moved: Instant::now(),
        }
    }

    fn saw(&mut self, done: u64) {
        let now = Instant::now();
        if done > self.last {
            self.moved = now;
        }
        self.last = done;
        self.samples.push_back((now, done));
        while self
            .samples
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > Duration::from_secs(5))
        {
            self.samples.pop_front();
        }
    }

    fn speed(&self) -> Option<u64> {
        let (first, last) = (self.samples.front()?, self.samples.back()?);
        let secs = last.0.duration_since(first.0).as_secs_f64();
        (secs >= 0.25).then(|| (last.1.saturating_sub(first.1) as f64 / secs) as u64)
    }

    fn idle(&self) -> Duration {
        self.moved.elapsed()
    }
}

// ---------------------------------------------------------------- own download

/// The piece list beside a ranged download: what is down of which file.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct PieceList {
    url: String,
    etag: Option<String>,
    total: u64,
    piece: u64,
    done: Vec<u64>,
}

/// What the first ranged request told about the file.
struct Probe {
    total: u64,
    etag: Option<String>,
    ranges: bool,
}

/// Downloads `file` over the download connections into `<name>.download`,
/// continuing from its piece list; gives that file once it is complete.
/// A file that changes on its host during the download starts over once.
async fn own_download(job: &JobContext, folder: &Path, file: &ModelFile) -> Result<PathBuf, Step> {
    let limits = job.agent().model_download_limits.get();
    let http = reqwest::Client::builder()
        .connect_timeout(limits.stall)
        .read_timeout(limits.stall)
        .user_agent("strata-pc-agent")
        .build()
        .map_err(|e| e.to_string())?;
    let part = folder.join(format!("{}{PART}", file.name));
    let list_path = folder.join(format!("{}{PIECES}", file.name));
    for attempt in 0..2 {
        match ranged(job, &http, file, &part, &list_path, &limits).await? {
            Some(done) => return Ok(done),
            None if attempt == 0 => {
                remove(&part).await;
                remove(&list_path).await;
                note(
                    job,
                    &format!(
                        "{} changed on {} during the download, downloading it over",
                        file.name,
                        host(&file.url)
                    ),
                );
            }
            None => {}
        }
    }
    Err(format!(
        "{} changed on {} twice during the download",
        file.name,
        host(&file.url)
    )
    .into())
}

/// One ranged download of `file`; `None` when the file changed on its host
/// (another ETag) while it ran.
async fn ranged(
    job: &JobContext,
    http: &reqwest::Client,
    file: &ModelFile,
    part: &Path,
    list_path: &Path,
    limits: &Limits,
) -> Result<Option<PathBuf>, Step> {
    let probe = probe(http, &file.url, limits.stall)
        .await
        .map_err(|e| format!("{}: {e}", file.name))?;
    let total = match (probe.total, file.bytes) {
        (0, Some(bytes)) => bytes,
        (total, Some(bytes)) if total != bytes => {
            return Err(format!(
                "{} is {total} bytes on {}, not the {bytes} Strata pins",
                file.name,
                host(&file.url)
            )
            .into());
        }
        (total, _) => total,
    };
    if !probe.ranges || total == 0 {
        remove(list_path).await;
        return single(job, http, file, part, total, limits).await.map(Some);
    }
    let piece = limits.piece.max(1);
    let wanted = PieceList {
        url: file.url.clone(),
        etag: probe.etag.clone(),
        total,
        piece,
        done: Vec::new(),
    };
    let mut list = match read_list(list_path).await {
        Some(list)
            if list.url == wanted.url
                && list.etag == wanted.etag
                && list.total == total
                && list.piece == piece
                && part.exists() =>
        {
            list
        }
        _ => {
            remove(part).await;
            wanted
        }
    };
    {
        let f = tokio::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(part)
            .await
            .map_err(|e| format!("{}: {e}", part.display()))?;
        // Takes the file's whole room on the disk now: the space check
        // (`downloaded_bytes`) counts a half-finished download by its
        // length, which is then what the disk has given to it.
        f.set_len(total)
            .await
            .map_err(|e| format!("{}: {e}", part.display()))?;
    }
    let pieces = total.div_ceil(piece);
    let todo: VecDeque<(u64, u64)> = (0..pieces)
        .filter(|i| !list.done.contains(i))
        .map(|i| (i, i * piece))
        .collect();
    let have = list
        .done
        .iter()
        .map(|i| piece_end(*i, piece, total) - i * piece)
        .sum();
    let shared = Arc::new(Shared {
        todo: Mutex::new(todo),
        done: Mutex::new(list.done.clone()),
        bytes: AtomicU64::new(have),
        busy: AtomicU64::new(0),
        changed: AtomicBool::new(false),
        failure: Mutex::new(None),
    });
    let range = Arc::new(RangedFile {
        http: http.clone(),
        url: file.url.clone(),
        etag: probe.etag.clone(),
        part: part.to_path_buf(),
        total,
        piece,
        limits: *limits,
    });
    let connections = job.agent().managed().download_connections().max(1) as usize;
    let mut workers = tokio::task::JoinSet::new();
    for _ in 0..connections {
        workers.spawn(worker(Arc::clone(&range), Arc::clone(&shared)));
    }
    let mut meter = Meter::new();
    meter.saw(have);
    let mut saved = Instant::now();
    let mut tick = tokio::time::interval(POLL);
    let result = loop {
        tick.tick().await;
        let done_bytes = shared.bytes.load(Ordering::SeqCst);
        meter.saw(done_bytes);
        job.download_figures(done_bytes, Some(total), meter.speed());
        if job.cancelled() {
            break Err(Step::Cancelled);
        }
        if let Some(why) = shared.failure.lock().unwrap().clone() {
            break Err(Step::Failed(format!("{}: {why}", file.name)));
        }
        if shared.changed.load(Ordering::SeqCst) {
            break Ok(None);
        }
        if shared.done.lock().unwrap().len() as u64 == pieces {
            break Ok(Some(part.to_path_buf()));
        }
        if meter.idle() >= limits.no_progress {
            break Err(no_progress(&file.name, limits.no_progress));
        }
        if saved.elapsed() >= limits.list_saved_every {
            list.done = shared.done.lock().unwrap().clone();
            write_list(list_path, &list).await;
            saved = Instant::now();
        }
    };
    workers.abort_all();
    while workers.join_next().await.is_some() {}
    list.done = shared.done.lock().unwrap().clone();
    write_list(list_path, &list).await;
    result
}

fn host(url: &str) -> &str {
    url.split('/').nth(2).unwrap_or(url)
}

fn piece_end(i: u64, piece: u64, total: u64) -> u64 {
    ((i + 1) * piece).min(total)
}

async fn read_list(path: &Path) -> Option<PieceList> {
    let text = tokio::fs::read_to_string(path).await.ok()?;
    serde_json::from_str(&text).ok()
}

async fn write_list(path: &Path, list: &PieceList) {
    let text = serde_json::to_string(list).expect("piece list serializes");
    if let Err(e) = tokio::fs::write(path, text).await {
        tracing::warn!("{} not saved: {e}", path.display());
    }
}

/// Asks for the first byte: the size, the ETag and whether the server
/// answers ranges.
async fn probe(http: &reqwest::Client, url: &str, limit: Duration) -> Result<Probe, String> {
    let resp = tokio::time::timeout(limit, http.get(url).header("Range", "bytes=0-0").send())
        .await
        .map_err(|_| format!("no answer from {} within {limit:?}", host(url)))?
        .map_err(|e| format!("cannot reach {}: {e}", host(url)))?;
    let etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    if resp.status() == reqwest::StatusCode::PARTIAL_CONTENT {
        let total = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit_once('/'))
            .and_then(|(_, t)| t.trim().parse().ok())
            .unwrap_or(0);
        return Ok(Probe {
            total,
            etag,
            ranges: total > 0,
        });
    }
    if resp.status().is_success() {
        return Ok(Probe {
            total: resp.content_length().unwrap_or(0),
            etag,
            ranges: false,
        });
    }
    Err(format!("{} answered HTTP {}", host(url), resp.status()))
}

/// The file a ranged download writes and where it comes from: the same
/// for each of its connections.
struct RangedFile {
    http: reqwest::Client,
    url: String,
    /// The ETag the probe saw; another one means the file changed.
    etag: Option<String>,
    part: PathBuf,
    total: u64,
    piece: u64,
    limits: Limits,
}

/// What the connections of one ranged download share.
struct Shared {
    /// Pieces still to download, with the byte to start at.
    todo: Mutex<VecDeque<(u64, u64)>>,
    done: Mutex<Vec<u64>>,
    /// Bytes on the disk.
    bytes: AtomicU64,
    /// Connections in a request right now.
    busy: AtomicU64,
    /// The host answered with another ETag: the file changed.
    changed: AtomicBool,
    /// A failure that retrying will not fix (the disk).
    failure: Mutex<Option<String>>,
}

/// One connection: takes the next piece, downloads it, and puts the rest
/// of a piece back when its connection stalls or trickles.
async fn worker(range: Arc<RangedFile>, shared: Arc<Shared>) {
    let mut file = match tokio::fs::OpenOptions::new()
        .write(true)
        .open(&range.part)
        .await
    {
        Ok(f) => f,
        Err(e) => {
            *shared.failure.lock().unwrap() = Some(format!("{}: {e}", range.part.display()));
            return;
        }
    };
    loop {
        let Some((i, from)) = shared.todo.lock().unwrap().pop_front() else {
            return;
        };
        let end = piece_end(i, range.piece, range.total);
        shared.busy.fetch_add(1, Ordering::SeqCst);
        let got = download_range(&range, &mut file, from, end, &shared).await;
        shared.busy.fetch_sub(1, Ordering::SeqCst);
        match got {
            Ok(()) => shared.done.lock().unwrap().push(i),
            Err(Dropped::Rest(at)) => {
                shared.todo.lock().unwrap().push_back((i, at));
                tokio::time::sleep(range.limits.retry).await;
            }
            Err(Dropped::Changed) => {
                shared.changed.store(true, Ordering::SeqCst);
                return;
            }
            Err(Dropped::Disk(why)) => {
                *shared.failure.lock().unwrap() = Some(why);
                return;
            }
        }
    }
}

enum Dropped {
    /// The connection was dropped; the piece goes on from this byte.
    Rest(u64),
    /// The host answered with another ETag.
    Changed,
    Disk(String),
}

/// Downloads bytes `from..end` and writes them at their offset.
async fn download_range(
    range: &RangedFile,
    file: &mut tokio::fs::File,
    from: u64,
    end: u64,
    shared: &Shared,
) -> Result<(), Dropped> {
    let limits = &range.limits;
    let mut at = from;
    let sent = tokio::time::timeout(
        limits.stall,
        range
            .http
            .get(&range.url)
            .header("Range", format!("bytes={from}-{}", end - 1))
            .send(),
    )
    .await;
    let Ok(Ok(resp)) = sent else {
        return Err(Dropped::Rest(at));
    };
    if let (Some(want), Some(got)) = (
        range.etag.as_deref(),
        resp.headers().get("etag").and_then(|v| v.to_str().ok()),
    ) && want != got
    {
        return Err(Dropped::Changed);
    }
    let right_range = resp.status() == reqwest::StatusCode::PARTIAL_CONTENT
        && resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim().starts_with(&format!("bytes {from}-{}/", end - 1)));
    if !right_range {
        return Err(Dropped::Rest(at));
    }
    file.seek(SeekFrom::Start(from))
        .await
        .map_err(|e| Dropped::Disk(e.to_string()))?;
    let mut stream = resp.bytes_stream();
    let mut window = (Instant::now(), 0u64);
    loop {
        let next = tokio::time::timeout(limits.stall, stream.next()).await;
        let chunk = match next {
            Ok(Some(Ok(chunk))) => chunk,
            Ok(None) => break,
            Ok(Some(Err(_))) | Err(_) => {
                file.flush()
                    .await
                    .map_err(|e| Dropped::Disk(e.to_string()))?;
                return Err(Dropped::Rest(at));
            }
        };
        let take = chunk.len().min((end - at) as usize);
        file.write_all(&chunk[..take])
            .await
            .map_err(|e| Dropped::Disk(e.to_string()))?;
        at += take as u64;
        shared.bytes.fetch_add(take as u64, Ordering::SeqCst);
        window.1 += take as u64;
        if at >= end {
            break;
        }
        let spent = window.0.elapsed();
        if spent >= limits.trickle_window {
            if (window.1 as f64) < limits.trickle_bytes_per_sec as f64 * spent.as_secs_f64() {
                file.flush()
                    .await
                    .map_err(|e| Dropped::Disk(e.to_string()))?;
                return Err(Dropped::Rest(at));
            }
            window = (Instant::now(), 0);
        }
    }
    file.flush()
        .await
        .map_err(|e| Dropped::Disk(e.to_string()))?;
    if at < end {
        return Err(Dropped::Rest(at));
    }
    Ok(())
}

/// A server without ranges: one connection from the first byte, started
/// over when it stalls.
async fn single(
    job: &JobContext,
    http: &reqwest::Client,
    file: &ModelFile,
    part: &Path,
    total: u64,
    limits: &Limits,
) -> Result<PathBuf, Step> {
    let total = (total > 0).then_some(total);
    let mut meter = Meter::new();
    loop {
        if job.cancelled() {
            return Err(Step::Cancelled);
        }
        let mut out = tokio::fs::File::create(part)
            .await
            .map_err(|e| format!("{}: {e}", part.display()))?;
        let mut have = 0u64;
        let sent = tokio::time::timeout(limits.stall, http.get(&file.url).send()).await;
        if let Ok(Ok(resp)) = sent
            && resp.status().is_success()
        {
            let mut stream = resp.bytes_stream();
            let mut tick = tokio::time::interval(POLL);
            let mut last_byte = Instant::now();
            loop {
                tokio::select! {
                    next = stream.next() => match next {
                        Some(Ok(chunk)) => {
                            out.write_all(&chunk).await.map_err(|e| format!("{}: {e}", part.display()))?;
                            have += chunk.len() as u64;
                            last_byte = Instant::now();
                            meter.saw(have);
                        }
                        Some(Err(_)) => break,
                        None => {
                            out.flush().await.map_err(|e| format!("{}: {e}", part.display()))?;
                            if total.is_none_or(|t| have == t) {
                                job.download_figures(have, total, meter.speed());
                                return Ok(part.to_path_buf());
                            }
                            break;
                        }
                    },
                    _ = tick.tick() => {
                        job.download_figures(have, total, meter.speed());
                        if job.cancelled() {
                            return Err(Step::Cancelled);
                        }
                        if last_byte.elapsed() >= limits.stall {
                            break;
                        }
                    }
                }
                if meter.idle() >= limits.no_progress {
                    return Err(no_progress(&file.name, limits.no_progress));
                }
            }
        }
        if meter.idle() >= limits.no_progress {
            return Err(no_progress(&file.name, limits.no_progress));
        }
        tokio::time::sleep(limits.retry).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|l| l.to_string()).collect()
    }

    #[test]
    fn a_huggingface_url_names_repository_revision_and_path() {
        let hf = HfFile::of("https://huggingface.co/ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF/resolve/0123abcd/IQ3_XXS/a-00001-of-00002.gguf", HF_HOST).unwrap();
        assert_eq!(
            hf,
            HfFile {
                repo: "ISTA-DASLab/Qwen3.8-Flash-Next-GSQ-RCO-GGUF".into(),
                revision: "0123abcd".into(),
                path: "IQ3_XXS/a-00001-of-00002.gguf".into(),
            }
        );
    }

    #[test]
    fn an_hf_progress_line_reads_done_and_total() {
        assert_eq!(
            HfLine::read(r#"{"done": 5, "total": 10}"#),
            HfLine::Progress {
                done: 5,
                total: Some(10)
            }
        );
    }

    #[test]
    fn an_hf_progress_line_without_a_total_reads_done() {
        assert_eq!(
            HfLine::read(r#"{"done": 5, "total": 0}"#),
            HfLine::Progress {
                done: 5,
                total: None
            }
        );
    }

    #[test]
    fn the_hf_file_line_reads_the_path() {
        let HfLine::Answer(answer) = HfLine::read(r#"{"file": "C:\\m\\a.gguf"}"#) else {
            panic!("no answer");
        };
        assert_eq!(answer.file.as_deref(), Some("C:\\m\\a.gguf"));
    }

    #[test]
    fn the_hf_error_line_reads_why() {
        let HfLine::Answer(answer) = HfLine::read(r#"{"error": "404 Not Found"}"#) else {
            panic!("no answer");
        };
        assert_eq!(answer.error.as_deref(), Some("404 Not Found"));
    }

    #[test]
    fn other_hf_output_is_kept_as_text() {
        assert_eq!(
            HfLine::read("  OSError: disk full \r"),
            HfLine::Other("OSError: disk full".into())
        );
        assert_eq!(HfLine::read("  "), HfLine::Blank);
    }

    #[test]
    fn a_mirror_url_is_no_huggingface_file() {
        assert_eq!(
            HfFile::of("https://hf-mirror.com/a/b/resolve/main/x.gguf", HF_HOST),
            None
        );
        assert_eq!(
            HfFile::of(
                "https://www.modelscope.cn/models/a/b/resolve/master/x.gguf",
                HF_HOST
            ),
            None
        );
    }

    #[test]
    fn the_file_list_reads_folder_and_files() {
        let read = read_files(&lines(&[
            r#"{"folder": "D:\\Strata\\models\\IQ3_XXS", "files": [{"url": "https://huggingface.co/a/b/resolve/r/x.gguf", "name": "x.gguf", "bytes": 4, "sha256": "ab"}]}"#,
        ]));
        assert_eq!(
            read,
            Files::Download {
                folder: PathBuf::from("D:\\Strata\\models\\IQ3_XXS"),
                files: vec![ModelFile {
                    url: "https://huggingface.co/a/b/resolve/r/x.gguf".into(),
                    urls: Vec::new(),
                    name: "x.gguf".into(),
                    bytes: Some(4),
                    sha256: Some("ab".into()),
                }],
                left: Vec::new(),
                setup_takes_over: false,
            }
        );
    }

    /// Qwen4-35B-A3B's answer: a file with its sources, a file left to
    /// setup, the fallback.
    const QWEN4: &str = r#"{"folder": "D:\\Strata\\models\\qwen4-35b-a3b", "files": [{"urls": ["https://mirror.example/q4/B.strata", "https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata/resolve/main/B.strata"], "name": "B.strata", "bytes": 4, "sha256": "ab"}], "left": [{"name": "the PLE table", "why": "ValueError: the RAM of this PC is not known"}], "fallback": "setup"}"#;

    fn qwen4() -> (Vec<ModelFile>, Vec<LeftFile>, bool) {
        match read_files(&lines(&[QWEN4])) {
            Files::Download {
                files,
                left,
                setup_takes_over,
                ..
            } => (files, left, setup_takes_over),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_file_list_reads_urls_in_order() {
        let (files, _, _) = qwen4();
        assert_eq!(
            files[0].sources(),
            [
                "https://mirror.example/q4/B.strata",
                "https://huggingface.co/strata-engine/Qwen4-35B-A3B-Strata/resolve/main/B.strata"
            ]
        );
    }

    #[test]
    fn a_file_without_urls_reads_its_url() {
        let read = read_files(&lines(&[
            r#"{"folder": "D:\\m", "files": [{"url": "https://h/x.gguf", "name": "x.gguf"}]}"#,
        ]));
        let Files::Download { files, .. } = read else {
            panic!("{read:?}");
        };
        assert_eq!(files[0].sources(), ["https://h/x.gguf"]);
    }

    #[test]
    fn the_file_list_reads_files_left_to_setup() {
        let (_, left, _) = qwen4();
        assert_eq!(
            left,
            [LeftFile {
                name: "the PLE table".into(),
                why: "ValueError: the RAM of this PC is not known".into(),
            }]
        );
    }

    #[test]
    fn the_file_list_reads_the_fallback_to_setup() {
        let (_, _, setup_takes_over) = qwen4();
        assert!(setup_takes_over);
    }

    #[test]
    fn a_family_without_files_is_left_to_setup() {
        let read = read_files(&lines(&[
            r#"{"files": null, "reason": "setup downloads nvfp4 its own way"}"#,
        ]));
        assert_eq!(read, Files::LeftToSetup);
    }

    #[test]
    fn a_script_error_names_why() {
        let read = read_files(&lines(&[r#"{"error": "AttributeError: model_hf"}"#]));
        assert_eq!(read, Files::Unnamed("AttributeError: model_hf".into()));
    }

    #[test]
    fn no_json_line_names_the_last_line() {
        let read = read_files(&lines(&["Traceback (most recent call last):", "  boom"]));
        assert_eq!(read, Files::Unnamed("boom".into()));
    }
}
