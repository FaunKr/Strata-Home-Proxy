//! `GET /status`, `POST /gaming`, `POST /sleep`, `POST /restart`, `POST /sleep/force`,
//! `POST /strata/kill`, `POST /update`, `POST /downloads`, `GET /strata/key`, the relay and the
//! body of every refusal.

use serde::{Deserialize, Serialize};

use crate::StrataJobKind;

/// `GET /status`, and the answer to `POST /gaming`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PcStatus {
    pub gaming_mode: bool,
    /// Strata answers `/health`, or the PC service started it within its
    /// load time and has not stopped it since: a Strata that loads its
    /// model counts as running before it answers.
    #[serde(default)]
    pub strata_running: bool,
    /// Strata answered the service's own `/health` in this check. With
    /// `strata_running` but no answer at the NAS, the network between them
    /// drops it, e.g. the PC's firewall. Missing from older services.
    #[serde(default)]
    pub strata_answers: bool,
    /// Seconds since the last keyboard or mouse input.
    #[serde(default)]
    pub user_idle_secs: u64,
    /// MAC address of the network card the caller reached, so the NAS can
    /// wake the PC without it being typed in; missing when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
    /// A Strata job (setup, download, update, benchmark) runs.
    #[serde(default)]
    pub strata_job: bool,
    /// The kind of the running job; missing without one and from older
    /// services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strata_job_kind: Option<StrataJobKind>,
    /// The PC service's version, e.g. `0.1.0+558db97`; missing from services
    /// before the update button.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The hardware readings; missing from services before them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware: Option<Hardware>,
    /// Changes with every new Strata key, never the key itself: the proxy
    /// then fetches it from `GET /strata/key`. Missing from services before
    /// the key per start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strata_key_generation: Option<u64>,
    /// Relay mode as the running Strata has it; missing from services
    /// before relay mode, which cannot relay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<Relay>,
    /// The expert profile that learns on the active model; missing without
    /// one and from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expert_learning: Option<crate::ExpertLearning>,
    /// The service takes `POST /restart` (a Planned restart); `false` from
    /// services before it.
    #[serde(default)]
    pub restart: bool,
    /// The download connections a model download uses (1 to 32); the
    /// service takes `POST /downloads`. Missing from services before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_connections: Option<u8>,
}

/// `POST /downloads`: the download connections from the next file on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloadsRequest {
    pub connections: u8,
}

/// The fewest and most download connections `POST /downloads` takes.
pub const DOWNLOAD_CONNECTIONS: std::ops::RangeInclusive<u8> = 1..=32;
/// The download connections of a service nobody set them on.
pub const DEFAULT_DOWNLOAD_CONNECTIONS: u8 = 16;

/// Relay mode: Strata listens only on the PC itself, and the PC service
/// passes the proxy's requests on to it under [`RELAY_PATH`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relay {
    /// Strata runs for relay mode: the proxy reaches it through the PC
    /// service only.
    pub on: bool,
    /// The mode the next start of Strata takes: the web UI's switch, else
    /// the TOML. Differs from `on` while a switch waits for that start.
    /// Missing from services before the switch, which cannot switch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wanted: Option<bool>,
}

/// Everything under this path goes on to Strata, with the Strata key in
/// place of the PC service's token.
pub const RELAY_PATH: &str = "/relay";

/// Header on the relay's `502` when Strata did not answer the PC service:
/// the answer is the PC service's, not Strata's.
pub const RELAY_NO_STRATA: &str = "x-relay-no-strata";

/// Request header to the relay: the SHA-256 (hex) of the body the proxy
/// sends. The relay compares it with what it got and keeps it from Strata.
pub const RELAY_BODY_SHA256: &str = "x-relay-body-sha256";

/// Header on Strata's answer through the relay (since 1.5.0): the bytes of
/// the request body the PC service got from the proxy. Present only when
/// the body had ended before Strata's answer began.
pub const RELAY_BODY_RECEIVED: &str = "x-relay-body-received";

/// Header on Strata's answer through the relay (since 1.5.0): the bytes of
/// the request body the PC service handed on to Strata.
pub const RELAY_BODY_PASSED: &str = "x-relay-body-passed";

/// Header on Strata's answer through the relay (since 1.5.0): `yes` or `no`,
/// whether the body the PC service got has the SHA-256 the proxy sent in
/// [`RELAY_BODY_SHA256`]. Missing when the proxy sent none.
pub const RELAY_BODY_SHA256_MATCH: &str = "x-relay-body-sha256-match";

impl PcStatus {
    /// Strata runs in relay mode: the proxy reaches it through the relay.
    pub fn relay_on(&self) -> bool {
        self.relay.is_some_and(|r| r.on)
    }
}

/// `GET /strata/key`: the Strata key in Strata's model configs, and the
/// generation the status reports for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrataKey {
    pub api_key: String,
    pub generation: u64,
}

/// The hardware readings. A value the PC service could not read is `None`, sent
/// as `null`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Hardware {
    /// The GPU with the most VRAM; `None` if there is none.
    pub gpu: Option<Gpu>,
    pub cpu: Cpu,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Gpu {
    pub load_pct: Option<f32>,
    pub temp_c: Option<f32>,
    pub vram_used_bytes: Option<u64>,
    pub vram_total_bytes: Option<u64>,
    /// 0 while the fan stands still.
    pub fan_rpm: Option<u32>,
    /// Power draw as a share of the card's power limit.
    pub power_pct: Option<f32>,
    /// The GPU chip's power draw in watts (AMD's ASIC power); `None` on
    /// other cards and from a PC service before 1.2.0.
    #[serde(default)]
    pub power_watts: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Cpu {
    pub load_pct: Option<f32>,
    pub ram_used_bytes: Option<u64>,
    pub ram_total_bytes: Option<u64>,
}

/// `POST /gaming`: on ends Strata and blocks sleep, off starts it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamingRequest {
    pub enabled: bool,
}

/// The answer to `POST /sleep`, `POST /restart` and an accepted `POST /update`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub accepted: bool,
    /// Why not, when refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Answer {
    pub fn accepted() -> Self {
        Self {
            accepted: true,
            reason: None,
        }
    }

    pub fn refused(reason: impl Into<String>) -> Self {
        Self {
            accepted: false,
            reason: Some(reason.into()),
        }
    }
}

/// The answer to `POST /sleep/force`: what the forced sleep overrode.
/// Standby follows as after an accepted `POST /sleep`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForcedSleep {
    /// Someone used mouse or keyboard within the PC service's limit.
    pub user_active: bool,
    /// Strata was processing a request.
    pub strata_busy: bool,
    /// Gaming mode is on; it stays on after the PC wakes.
    pub gaming_mode: bool,
    /// The kind of the Strata job it cancelled first; downloaded parts stay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancelled_job: Option<StrataJobKind>,
}

/// The answer to `POST /strata/kill`, the forced Strata restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForcedRestart {
    /// The kind of the Strata job it cancelled before the kill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancelled_job: Option<StrataJobKind>,
    /// Strata was started again since the kill. False without a start
    /// script, with `auto_start` off, after a failed start, or when a job
    /// begun meanwhile handles Strata.
    pub started: bool,
}

/// The body of a refusal (400, 409, 500); a refused [`Answer`] reads as one
/// too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Refused {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: Some(reason.into()),
        }
    }
}
