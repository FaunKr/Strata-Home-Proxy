//! Values the service sets itself once it manages the Strata installation:
//! start script, Strata's programs, relay mode and the download
//! connections. They live in
//! `strata-managed.json` next to the configuration and come before the values
//! in the TOML, which stays as the owner wrote it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::Config;

const MANAGED_FILE: &str = "strata-managed.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Managed {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strata_start: Option<PathBuf>,
    /// Arguments for `strata_start`; only with it, never for the TOML's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub strata_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strata_processes: Option<Vec<String>>,
    /// Relay mode as the web UI set it; before `relay` in the TOML.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<bool>,
    /// The download connections as the web UI set them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_connections: Option<u8>,
    /// *Keep conversations across restarts* as the web UI set it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversations: Option<Conversations>,
    // An older service kept `strata_api_key` here too; the Strata key now
    // comes with every start (see `strata_key`), so it is not read.
}

/// *Keep conversations across restarts*, its cleanup choice and whether the
/// saved conversations still wait to be deleted after it went off.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversations {
    pub keep: bool,
    /// Hours without use after which a saved conversation goes; 0: never.
    pub delete_after_hours: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub delete_pending: bool,
}

impl Managed {
    /// The managed values in `dir`; none if there are none yet. A damaged
    /// file is reported and ignored, so the TOML still applies.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join(MANAGED_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                tracing::error!("{} not readable, the TOML applies: {e}", path.display());
                return Self::default();
            }
        };
        serde_json::from_str(&text).unwrap_or_else(|e| {
            tracing::error!("{} is invalid, the TOML applies: {e}", path.display());
            Self::default()
        })
    }

    /// Writes the values to `dir`.
    pub fn save(&self, dir: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self).expect("managed values serialize");
        crate::write_replacing(&dir.join(MANAGED_FILE), &text)
            .with_context(|| format!("{MANAGED_FILE} not saved"))
    }

    /// What starts Strata, and with which arguments; none until one is set.
    pub fn start<'a>(&'a self, cfg: &'a Config) -> Option<(&'a Path, &'a [String])> {
        match (&self.strata_start, &cfg.strata_start) {
            (Some(start), _) => Some((start, &self.strata_args)),
            (None, Some(start)) => Some((start, &cfg.strata_args)),
            (None, None) => None,
        }
    }

    /// Relay mode wanted: the web UI's choice, else the TOML's.
    pub fn relay(&self, cfg: &Config) -> bool {
        self.relay.unwrap_or(cfg.relay)
    }

    /// Saved conversations as the web UI set them: off until it did.
    pub fn conversations(&self) -> Conversations {
        self.conversations.clone().unwrap_or(Conversations {
            keep: false,
            delete_after_hours: strata_pc_protocol::DEFAULT_CONVERSATION_CLEANUP_HOURS,
            delete_pending: false,
        })
    }

    /// The download connections a model download uses: the web UI's, else
    /// the default.
    pub fn download_connections(&self) -> u8 {
        self.download_connections
            .unwrap_or(strata_pc_protocol::DEFAULT_DOWNLOAD_CONNECTIONS)
    }

    pub fn processes<'a>(&'a self, cfg: &'a Config) -> &'a [String] {
        self.strata_processes
            .as_deref()
            .unwrap_or(&cfg.strata_processes)
    }
}
