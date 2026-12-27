//! Saved conversations: Strata's conversation cache on the SSD, kept across
//! restarts while *Keep conversations across restarts* is on.
//!
//! The engine keeps the cache's SSD part with `--conversation-spill-persist`
//! in `<folder>\fp-<model fingerprint>\` and adopts it at its next start;
//! `--conversation-spill-dir <folder>` names the folder, so this service
//! knows where it is. Both go into the `args` (and `args_written`) of every
//! model whose engine names the option in its `--help`, read once per
//! Terminal build and engine program. Each saved conversation is a
//! `conv-N.session` with a `conv-N.meta` the engine touches on every write
//! and read; the hourly cleanup deletes both files once the `.meta` is older
//! than the chosen hours. Switching off takes the options out and deletes
//! the `fp-` folders, those an engine still holds at a later run.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use serde::{Deserialize, Serialize};
use strata_pc_protocol::ConversationCache;

use crate::{
    Agent,
    install::{Installation, Kind},
    terminal::Terminal,
};

/// The engine option that keeps the conversation cache's SSD part.
pub const PERSIST_FLAG: &str = "--conversation-spill-persist";
/// The engine option that names its folder.
pub const DIR_FLAG: &str = "--conversation-spill-dir";
/// Below the Strata data folder, where the engine puts it by itself too.
const FOLDER: &str = "conversation-spill";
/// A model's folder of saved conversations: `fp-<model fingerprint>`.
const KEPT_PREFIX: &str = "fp-";
/// In the service's state folder: which engines take the option.
const ENGINES_FILE: &str = "conversation-engines.json";

/// The folder of saved conversations.
pub fn folder(cfg: &crate::Config) -> PathBuf {
    cfg.strata_data_dir.join(FOLDER)
}

/// Which engine programs (a run config's `exe`) of one Terminal build take
/// [`PERSIST_FLAG`], as their `--help` says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Read {
    build: String,
    takes: BTreeMap<String, bool>,
}

/// What the service knows of the engines; the agent keeps one.
pub struct Engines {
    path: PathBuf,
    read: Mutex<Read>,
}

impl Engines {
    pub fn load(state_dir: &Path) -> Self {
        let path = state_dir.join(ENGINES_FILE);
        let read = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        Self {
            path,
            read: Mutex::new(read),
        }
    }

    /// Whether engine `exe` of Terminal build `build` takes the option;
    /// `None` before its help was read.
    fn takes(&self, build: &str, exe: &str) -> Option<bool> {
        let read = self.read.lock().unwrap();
        (read.build == build)
            .then(|| read.takes.get(exe).copied())
            .flatten()
    }

    fn note(&self, build: &str, exe: &str, takes: bool) {
        let mut read = self.read.lock().unwrap();
        if read.build != build {
            *read = Read {
                build: build.to_string(),
                takes: BTreeMap::new(),
            };
        }
        read.takes.insert(exe.to_string(), takes);
        let text = serde_json::to_string_pretty(&*read).expect("engines serialize");
        if let Err(e) = crate::write_replacing(&self.path, &text) {
            tracing::warn!("{} not written: {e}", self.path.display());
        }
    }
}

/// Reads the `--help` of every engine of the installed models whose help
/// is not known yet for this Terminal build; only while the switch is on.
pub async fn read_engines(agent: &Agent) {
    if !agent.managed().conversations().keep {
        return;
    }
    let install = Installation::of(&agent.cfg);
    if install.kind() != Kind::Terminal {
        return;
    }
    let terminal = Terminal::of(&agent.cfg);
    let Some(build) = terminal.build() else {
        return;
    };
    let mut unknown: BTreeMap<String, PathBuf> = BTreeMap::new();
    for id in install.models() {
        let Some(exe) = install.read_model(&id).exe() else {
            continue;
        };
        if agent.conversations.takes(&build, &exe).is_none() {
            unknown
                .entry(exe)
                .or_insert_with(|| install.config_path(&id));
        }
    }
    for (exe, config) in unknown {
        let lines =
            crate::strata::output_within(agent, &terminal.engine_help(&config), HELP_TIMEOUT)
                .await
                .unwrap_or_default();
        match crate::terminal::read_engine_help(&lines) {
            Some(help) => {
                let takes = help.contains(PERSIST_FLAG);
                tracing::info!(
                    "Engine {exe} {} saved conversations",
                    if takes { "keeps" } else { "does not keep" }
                );
                agent.conversations.note(&build, &exe, takes);
            }
            None => tracing::warn!("The help of engine {exe} could not be read"),
        }
    }
}

/// How long an engine's `--help` may take, Python's start included.
const HELP_TIMEOUT: Duration = Duration::from_secs(60);

/// Brings every model's run config to the switch: the options for each
/// model whose engine takes them while it is on, none while it is off. A
/// model whose engine's help is not known yet stays as it is. Gives the ids
/// whose run config changed.
pub fn manage(agent: &Agent, install: &Installation) -> Vec<String> {
    if install.kind() != Kind::Terminal {
        return Vec::new();
    }
    let keep = agent.managed().conversations().keep;
    let build = Terminal::of(&agent.cfg).build().unwrap_or_default();
    let dir = folder(&agent.cfg).display().to_string();
    install
        .models()
        .into_iter()
        .filter_map(|id| {
            let id = crate::strata::model_id(agent, install, &id);
            let mut model = install.model(&id).ok()?;
            let wanted = if keep {
                match agent.conversations.takes(&build, &model.exe()?) {
                    Some(true) => Some(dir.clone()),
                    Some(false) => None,
                    None => return None,
                }
            } else {
                None
            };
            if model.conversation_options() == wanted.clone().map(Some) {
                return None;
            }
            model.set_conversation_options(wanted.as_deref());
            match install.save(&model) {
                Ok(()) => Some(id),
                Err(e) => {
                    tracing::warn!("Saved conversation options not written: {e}");
                    None
                }
            }
        })
        .collect()
}

/// Saved conversations as `GET /strata` reports them; `None` without the
/// Strata Terminal.
pub fn report(agent: &Agent, install: &Installation) -> Option<ConversationCache> {
    if install.kind() != Kind::Terminal {
        return None;
    }
    let settings = agent.managed().conversations();
    let mut models: Vec<String> = install
        .models()
        .into_iter()
        .map(|id| crate::strata::model_id(agent, install, &id))
        .filter(|id| install.read_model(id).keeps_conversations())
        .collect();
    models.sort();
    Some(ConversationCache {
        keep: settings.keep,
        delete_after_hours: settings.delete_after_hours,
        bytes: kept_folders(&agent.cfg)
            .iter()
            .map(|dir| bytes_in(dir))
            .sum(),
        models,
    })
}

/// The `fp-` folders of saved conversations.
fn kept_folders(cfg: &crate::Config) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder(cfg)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| e.file_name().to_string_lossy().starts_with(KEPT_PREFIX))
        .map(|e| e.path())
        .collect()
}

fn bytes_in(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => bytes_in(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

/// One cleanup run: while the switch is on, the saved conversations not
/// used for the chosen hours go; while it is off with a deletion pending,
/// every `fp-` folder goes, and the deletion ends once none is left.
pub fn clean(agent: &Agent) {
    let settings = agent.managed().conversations();
    if settings.keep {
        if settings.delete_after_hours > 0 {
            let age = Duration::from_secs(u64::from(settings.delete_after_hours) * 3600);
            delete_older(&agent.cfg, age);
        }
        return;
    }
    if !settings.delete_pending {
        return;
    }
    let left = delete_all(&agent.cfg);
    if left == 0 {
        let mut managed = agent.managed();
        if let Some(conversations) = &mut managed.conversations {
            conversations.delete_pending = false;
        }
        if let Err(e) = agent.set_managed(managed) {
            tracing::warn!("Saved conversations deleted, but not noted: {e}");
        }
    }
}

/// Deletes the saved conversations whose `.meta` is older than `age`.
fn delete_older(cfg: &crate::Config, age: Duration) {
    let now = SystemTime::now();
    for dir in kept_folders(cfg) {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let meta = entry.path();
            if meta.extension().is_none_or(|e| e != "meta") {
                continue;
            }
            let used = entry.metadata().and_then(|m| m.modified());
            let old = used.is_ok_and(|t| now.duration_since(t).is_ok_and(|d| d > age));
            if !old {
                continue;
            }
            let session = meta.with_extension("session");
            for file in [&session, &meta] {
                match std::fs::remove_file(file) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    // The engine has it open: the next run tries again.
                    Err(e) => tracing::info!("{} not deleted yet: {e}", file.display()),
                }
            }
        }
    }
}

/// Deletes every `fp-` folder; gives how many are left, those an engine
/// still holds.
fn delete_all(cfg: &crate::Config) -> usize {
    kept_folders(cfg)
        .into_iter()
        .filter(|dir| match std::fs::remove_dir_all(dir) {
            Ok(()) => false,
            Err(e) => {
                tracing::info!("{} not deleted yet: {e}", dir.display());
                true
            }
        })
        .count()
}

/// Marks the saved conversations for deletion after the switch went off
/// and deletes what it can now.
pub fn delete_after_off(agent: &Agent) {
    let mut managed = agent.managed();
    let mut settings = managed.conversations();
    settings.delete_pending = true;
    managed.conversations = Some(settings);
    if let Err(e) = agent.set_managed(managed) {
        tracing::warn!("Deletion of saved conversations not noted: {e}");
    }
    clean(agent);
}

/// Runs [`clean`] right away and then every `conversation_cleanup_secs`,
/// whether Strata runs or not.
pub fn spawn_cleanup(agent: &Arc<Agent>) {
    let agent = Arc::clone(agent);
    tokio::spawn(async move {
        loop {
            let run = Arc::clone(&agent);
            let _ = tokio::task::spawn_blocking(move || clean(&run)).await;
            tokio::time::sleep(agent.cfg.conversation_cleanup()).await;
        }
    });
}
