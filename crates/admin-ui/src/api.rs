//! Server functions: the HTTP interface between the pages and the proxy, all
//! under `/admin/api/`.

use leptos::prelude::*;
use serde::{Deserialize, Serialize};
// What the PC service reports, shown as it comes (docs/adr/0002).
pub use strata_pc_protocol::{
    Cpu, ForcedRestart, Gpu, Hardware, PresetState, SamplingField, SamplingSource, SamplingSupport,
    StrataBenchmark, StrataFamily, StrataInfo, StrataJob, StrataJobKind, StrataJobState,
    StrataModel, StrataPreset, StrataPresets, StrataSampling, StrataSize, StrataTune, TuneMode,
    TuneSpeed, TuneUse,
};

#[cfg(feature = "ssr")]
use crate::server::{
    backend, clear_cookie, client_ip, request_host, require_login, set_cookie, token,
};
#[cfg(feature = "ssr")]
use leptos_router::location::RequestUrl;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Session {
    Anonymous,
    /// Logged in with the default password, which must be changed first.
    MustChange,
    Ready,
}

#[server(prefix = "/admin/api", endpoint = "session")]
pub async fn get_session() -> Result<Session, ServerFnError> {
    Ok(backend()?.session(token().await.as_deref()))
}

#[server(prefix = "/admin/api", endpoint = "login")]
pub async fn login(password: String) -> Result<(), ServerFnError> {
    let token = backend()?
        .login(password, client_ip().await)
        .await
        .map_err(|e| {
            crate::server::set_status(axum::http::StatusCode::UNAUTHORIZED);
            ServerFnError::new(e)
        })?;
    set_cookie(&token);
    Ok(())
}

#[server(prefix = "/admin/api", endpoint = "logout")]
pub async fn logout() -> Result<(), ServerFnError> {
    if let Some(token) = token().await {
        backend()?.logout(&token);
    }
    clear_cookie();
    Ok(())
}

#[server(prefix = "/admin/api", endpoint = "change-password")]
pub async fn change_password(
    current: String,
    new: String,
    repeat: String,
) -> Result<(), ServerFnError> {
    let token = require_login(true).await?;
    if new != repeat {
        return Err(ServerFnError::new("The two new passwords do not match."));
    }
    let token = backend()?
        .change_password(token, current, new, client_ip().await)
        .await
        .map_err(ServerFnError::new)?;
    set_cookie(&token);
    Ok(())
}

/// Where a setting's value comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    /// Reported by the PC service (MAC only).
    Reported,
    /// Saved on this page.
    Saved,
    Env,
    Default,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingEntry {
    /// Environment variable name, e.g. `STRATA_URL`.
    pub key: String,
    /// The value in effect; for secrets only "set".
    pub value: Option<String>,
    pub source: Source,
    /// The value saved on this page, if any (never for secrets).
    pub saved: Option<String>,
    /// Takes effect only after a restart.
    pub restart: bool,
    pub secret: bool,
    pub optional: bool,
    /// On or off (`true`/`false`), shown as a switch.
    #[serde(default)]
    pub switch: bool,
    /// What an empty field uses, for limits the proxy suggests itself.
    pub suggestion: Option<SettingSuggestion>,
}

/// A value the proxy works out itself while none is set.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingSuggestion {
    pub secs: u64,
    /// What it comes from, e.g. "slowest model IQ3_XXS at 12 tok/s".
    pub from: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsView {
    /// False without `DATA_DIR`: changes are lost on restart.
    pub persistent: bool,
    /// False while no Strata URL is set.
    pub configured: bool,
    pub entries: Vec<SettingEntry>,
    /// The proxy's own version.
    pub version: String,
    /// `DATA_DIR` as the proxy uses it.
    pub data_dir: Option<String>,
}

#[server(prefix = "/admin/api", endpoint = "settings")]
pub async fn get_settings() -> Result<SettingsView, ServerFnError> {
    require_login(false).await?;
    Ok(backend()?.settings())
}

/// One value of a settings section, as the page sends it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingValue {
    pub key: String,
    pub value: String,
}

/// Saves the changed values of a section together: all or none. An empty
/// secret stays as it is. An invalid value's error reads "KEY: message".
#[server(prefix = "/admin/api", endpoint = "save-settings", input = server_fn::codec::Json)]
pub async fn save_settings(values: Vec<SettingValue>) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?
        .save_settings(&values)
        .map_err(|(key, message)| match key {
            Some(key) => bad_request(format!("{key}: {message}")),
            None => bad_request(message),
        })
}

/// Splits a save error into the key it names and its message.
pub fn setting_error(text: &str) -> (Option<&str>, &str) {
    match text.split_once(": ") {
        Some((key, message))
            if !key.is_empty() && key.bytes().all(|b| b.is_ascii_uppercase() || b == b'_') =>
        {
            (Some(key), message)
        }
        _ => (None, text),
    }
}

#[server(prefix = "/admin/api", endpoint = "reset-setting")]
pub async fn reset_setting(key: String) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.reset_setting(&key).map_err(bad_request)
}

/// Whether apps with a key see the public model name or the model Strata runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyModelName {
    /// As the switch in the *Connection* settings says.
    #[default]
    Global,
    Hide,
    Show,
}

/// A client's API key, without the secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiKeyInfo {
    pub name: String,
    /// The start of the key, to match it with a client's configuration.
    pub prefix: String,
    /// Unix time in seconds.
    pub created: u64,
    /// Unix time in seconds of the last request with this key.
    pub last_used: Option<u64>,
    /// `created` as the NAS shows times, e.g. `17.10. 14:03`.
    pub created_text: String,
    pub last_used_text: Option<String>,
    pub model_name: KeyModelName,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiKeysView {
    /// False without `DATA_DIR`: keys are lost on restart.
    pub persistent: bool,
    pub keys: Vec<ApiKeyInfo>,
}

/// A new key; the only time it is shown in full.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedKey {
    pub key: String,
    pub info: ApiKeyInfo,
}

#[server(prefix = "/admin/api", endpoint = "api-keys")]
pub async fn get_api_keys() -> Result<ApiKeysView, ServerFnError> {
    require_login(false).await?;
    Ok(backend()?.api_keys())
}

#[server(prefix = "/admin/api", endpoint = "create-api-key")]
pub async fn create_api_key(
    name: String,
    #[server(default)] model_name: KeyModelName,
) -> Result<CreatedKey, ServerFnError> {
    require_login(false).await?;
    backend()?
        .create_api_key(&name, model_name)
        .map_err(bad_request)
}

#[server(prefix = "/admin/api", endpoint = "revoke-api-key")]
pub async fn revoke_api_key(name: String, prefix: String) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?
        .revoke_api_key(&name, &prefix)
        .map_err(bad_request)
}

#[server(prefix = "/admin/api", endpoint = "set-api-key-model-name")]
pub async fn set_api_key_model_name(
    name: String,
    prefix: String,
    model_name: KeyModelName,
) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?
        .set_api_key_model_name(&name, &prefix, model_name)
        .map_err(bad_request)
}

/// The one-line command that sets up the PC service, with its one-time code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcSetupCommand {
    pub command: String,
    pub code: String,
    /// How long the code is valid.
    pub valid_minutes: u64,
    /// Removes the PC service again; needs no code.
    pub uninstall_command: String,
}

/// A new one-time code; the previous one stops working.
#[server(prefix = "/admin/api", endpoint = "pc-setup-command")]
pub async fn new_pc_setup_command() -> Result<PcSetupCommand, ServerFnError> {
    require_login(false).await?;
    let host = request_host().await;
    backend()?
        .pc_setup_command(host.as_deref().unwrap_or_default())
        .map_err(bad_request)
}

#[cfg(feature = "ssr")]
fn conflict(message: String) -> ServerFnError {
    crate::server::set_status(axum::http::StatusCode::CONFLICT);
    ServerFnError::new(message)
}

#[cfg(feature = "ssr")]
fn bad_request(message: String) -> ServerFnError {
    crate::server::set_status(axum::http::StatusCode::BAD_REQUEST);
    ServerFnError::new(message)
}

/// The message of a server function error, without the framework's prefix.
pub fn error_text(err: &ServerFnError) -> String {
    match err {
        ServerFnError::ServerError(msg) => msg.clone(),
        other => other.to_string(),
    }
}

/// How far the proxy is set up; the overview's checklist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setup {
    /// False while no Strata URL is set.
    pub configured: bool,
    /// False while no MAC address is known: the PC cannot be woken.
    pub mac_known: bool,
    /// False without a PC service: no gaming mode and no automatic sleep.
    pub agent_configured: bool,
    /// False while no API key exists: every client gets 401.
    pub api_key_exists: bool,
    /// False without `DATA_DIR`: settings and keys are lost on a restart.
    pub persistent: bool,
}

impl Setup {
    /// Every item of the checklist is done.
    pub fn complete(&self) -> bool {
        self.configured
            && self.mac_known
            && self.agent_configured
            && self.api_key_exists
            && self.persistent
    }
}

/// How far the proxy is set up, without asking the PC; the overview's
/// checklist before its live stream arrives.
#[server(prefix = "/admin/api", endpoint = "setup")]
pub async fn get_setup() -> Result<Setup, ServerFnError> {
    require_login(false).await?;
    Ok(backend()?.setup())
}

/// What the overview shows; sent as a whole on every change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Overview {
    /// The proxy's clock (Unix seconds), so the page can count down without
    /// trusting the viewer's clock.
    pub now: u64,
    #[serde(flatten)]
    pub setup: Setup,
    /// After this long without requests the PC is put to sleep.
    pub idle_timeout_secs: u64,
    pub pc: PcView,
    pub strata: StrataView,
    /// Start or end of the last API request, as local time text.
    pub last_request: Option<String>,
    pub sleep: SleepView,
    /// The Planned restart.
    pub restart: RestartView,
    /// End of "keep awake", as local time text.
    pub keep_awake_until: Option<String>,
    /// The latest PC events, newest first.
    pub events: Vec<EventView>,
    /// A Strata job running on the PC, with its progress.
    pub strata_job: Option<StrataJob>,
    /// The PC service's version and updates; `None` until it answered once
    /// since the proxy started.
    pub pc_service: Option<PcServiceView>,
    pub hardware: HardwareView,
    pub power: PowerView,
    /// The history of the last 7 days, summed at most once a minute.
    pub week: HistoryView,
}

/// A Planned restart, as the PC card shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestartView {
    /// No PC service, or the one that answered last takes no restart.
    Unavailable,
    /// None planned.
    Off,
    /// Armed for the next sleep after the idle timeout; with the reason of
    /// the last refusal.
    Planned { refused: Option<String> },
    /// The PC service took the restart and has not answered since.
    Restarting,
    /// Still no answer some minutes after the restart was taken.
    Overdue,
}

/// The power of the power plug for the overview; independent of the PC's
/// state, since the plug also answers while the PC sleeps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum PowerView {
    /// No power plug is set up (`SHELLY_URL`).
    NotConfigured,
    /// The power plug did not answer usefully.
    Unreachable,
    /// The current power in watts.
    Watts(f64),
}

/// The hardware readings for the overview.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum HardwareView {
    /// No values: the PC is not awake, or its service does not answer.
    Unavailable,
    /// The PC service answers but is too old to report them.
    Unsupported,
    Values(Hardware),
}

/// The PC service's version against the one the NAS carries.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcServiceView {
    /// The version it reported last, also while the PC sleeps; `None` for a
    /// service too old to report one.
    pub version: Option<String>,
    /// The version of the program in the image; `None` if it carries none.
    pub available: Option<String>,
    /// The image carries a higher version than the PC runs.
    pub update_available: bool,
    /// An update was accepted and the new version has not reported yet.
    pub updating: bool,
    /// Why the last update failed.
    pub update_error: Option<String>,
    /// The MAC address the service reported, e.g. `3c:7c:3f:12:a4:9e`.
    pub reported_mac: Option<String>,
    /// The changelog's versions the update brings, newest first; empty
    /// without an update.
    #[serde(default)]
    pub changes: Vec<PcServiceChange>,
    /// The Planned PC service update.
    #[serde(default)]
    pub planned: PlannedUpdateView,
}

/// A Planned PC service update, as the PC service card and the Overview's
/// PC card show it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlannedUpdateView {
    /// None planned.
    #[default]
    Off,
    /// Armed for the next sleep after the idle timeout; with the reason the
    /// PC service refused it last.
    Planned { refused: Option<String> },
    /// The planned update was sent and has not ended yet.
    Running,
}

/// One version of the PC service's changelog, as the PC service card shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcServiceChange {
    /// E.g. `0.3.0`.
    pub version: String,
    /// It needs a step on the PC (a raised minor number under 0.x, a raised
    /// major one from 1.0.0 on): the update button alone is not enough, its
    /// lines say what to do there.
    pub needs_step: bool,
    pub lines: Vec<String>,
}

/// One message of the request log stream (`/admin/api/requests-stream`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RequestLogMessage {
    /// The whole log, newest first; the page drops what it has.
    All { rows: Vec<RequestRow> },
    /// A new row, or one that takes the place of the row with its id.
    Row { row: Box<RequestRow> },
}

/// One request through the proxy that made the model work: numbers and
/// labels only, never the text of a prompt or an answer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RequestRow {
    /// Grows with every request.
    pub id: u64,
    /// Unix time in seconds when the request reached the proxy.
    pub at: u64,
    /// `at` in the NAS's time zone, filled in when the row is sent.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub time: String,
    /// The name of the API key that sent it.
    pub key: String,
    /// The model Strata ran, as Strata named it.
    pub model: Option<String>,
    pub api: RequestApi,
    /// What the request's last message was.
    pub start: Option<RequestStart>,
    /// What came back.
    pub answer: Option<RequestAnswer>,
    pub prompt_tokens: Option<u64>,
    /// The part of the prompt Strata held already.
    pub cached_tokens: Option<u64>,
    /// The part of the output that was thinking.
    pub thinking_tokens: Option<u64>,
    /// `thinking_tokens` is the proxy's estimate, not Strata's count.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub thinking_estimated: bool,
    pub output_tokens: Option<u64>,
    /// The prompt tokens Strata read, and how long it took: from Strata's
    /// `timings`, or measured by the proxy from the stream.
    pub prefill_tokens: Option<u64>,
    pub prefill_ms: Option<f64>,
    /// The tokens Strata generated, and how long it took.
    pub generation_tokens: Option<u64>,
    pub generation_ms: Option<f64>,
    /// From the request going to Strata to its first token; only for a
    /// streamed answer.
    pub first_token_ms: Option<u64>,
    /// From arrival until the request went to Strata.
    pub wait_ms: u64,
    /// From arrival to the answer's end.
    pub duration_ms: u64,
    /// The request energy in Wh: from the power plug's readings while
    /// Strata worked on it; only for a finished request that got an answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_wh: Option<f64>,
    /// `energy_wh` at today's price, filled in when the row is sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_eur: Option<f64>,
    /// Where the request is; only a finished one has an outcome.
    #[serde(default)]
    pub state: RequestState,
    pub outcome: RequestOutcome,
}

impl RequestRow {
    /// The row of a request whose answer never came to its end: Strata
    /// sends its counts at the end, so only what the proxy knew before stays.
    pub fn without_counts(self) -> Self {
        Self {
            id: self.id,
            at: self.at,
            time: self.time,
            key: self.key,
            model: self.model,
            api: self.api,
            start: self.start,
            wait_ms: self.wait_ms,
            duration_ms: self.duration_ms,
            state: self.state,
            outcome: self.outcome,
            ..Self::default()
        }
    }

    pub fn prefill_tok_s(&self) -> Option<f64> {
        tok_s(self.prefill_tokens, self.prefill_ms)
    }

    pub fn generation_tok_s(&self) -> Option<f64> {
        tok_s(self.generation_tokens, self.generation_ms)
    }
}

fn tok_s(tokens: Option<u64>, ms: Option<f64>) -> Option<f64> {
    match (tokens, ms) {
        (Some(tokens), Some(ms)) if tokens > 0 && ms > 0.0 => Some(tokens as f64 * 1000.0 / ms),
        _ => None,
    }
}

/// The client API a request came through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestApi {
    #[default]
    Chat,
    Messages,
    Responses,
    Completions,
    Embeddings,
    Images,
}

impl RequestApi {
    /// A conversation's turn: started by a message, answered by text or a
    /// tool call. Completions, embeddings and images are not.
    pub fn has_turns(self) -> bool {
        matches!(self, Self::Chat | Self::Messages | Self::Responses)
    }
}

/// What started a request: its last message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestStart {
    /// The user's message.
    Prompt,
    /// A tool's result.
    ToolResult,
    /// The assistant's own message, to go on from.
    Continue,
}

/// What came back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestAnswer {
    Text,
    /// The answer calls at least one tool.
    ToolCall,
}

/// Where a request is. Running ones live only in the proxy's memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestState {
    /// Waiting for the PC to wake, or for a run over all models to end.
    WakingPc,
    /// Sent to Strata.
    Running,
    #[default]
    Finished,
}

/// Why the proxy answered a request itself, without Strata.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RequestRefusal {
    Gaming,
    Tuning,
    /// The PC did not wake in time, or a run over all models did not end.
    WakeTimeout,
    /// The PC's MAC address is not known, so it cannot be woken.
    NoMac,
    /// No Strata address is set.
    NotSetUp,
    /// The request's body is over the limit.
    TooLarge,
    /// The request's body arrived as invalid JSON.
    BrokenBody,
}

/// How a request ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RequestOutcome {
    #[default]
    Done,
    /// Stopped at the request's limit of output tokens.
    CutOff,
    /// Strata answered with an error status.
    StrataError { status: u16 },
    /// Strata did not answer, or its answer broke off.
    NoAnswer,
    /// Given up because Strata showed nothing running for too long.
    Lost,
    /// The client went away before the answer's end.
    CancelledByClient,
    /// The proxy answered it without Strata.
    Refused { reason: RequestRefusal },
}

/// One message of the Strata output stream (`/admin/api/strata-output-stream`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutputMessage {
    /// The kept lines come again from here on; the page drops what it has.
    Reset,
    Line {
        text: String,
    },
    /// Takes the place of the last line, as a progress bar does in a console.
    Replace {
        text: String,
    },
    Notice {
        notice: OutputNotice,
    },
}

/// Why the Strata output has stopped, or `Running` when it does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputNotice {
    Running,
    Asleep,
    NoAgent,
    /// The PC service is too old for the Strata output.
    TooOld,
    /// The PC service refuses the proxy: token or allowed addresses.
    Refused,
    Gaming,
    NotRunning,
    NotStartedByAgent,
}

/// Kinds of events in the history; their snake_case names are what the
/// events database stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    WakeSent,
    Awake,
    WakeTimeout,
    SleepAccepted,
    SleepRefused,
    GamingRejected,
    // What the proxy noticed about the PC without causing it; recorded only on
    // a change, never on every check.
    PcSeenAwake,
    PcSeenAsleep,
    PcSeenGaming,
    /// The proxy started; time it could not observe counts as unknown.
    ProxyStarted,
    /// Recorded at the next start, with the time the proxy was last seen
    /// running; from then on the history is unknown.
    ProxyStopped,
    PasswordChanged,
    /// Detail: the setting's name, never its value.
    SettingSaved,
    SettingReset,
    /// The PC service reported a new MAC address (detail: the address).
    MacLearned,
    /// Detail: the key's name, never the key.
    ApiKeyCreated,
    ApiKeyRevoked,
    // Buttons on the overview. Wake and sleep are recorded when pressed, their
    // outcome as above; the others once they took effect.
    WakeRequested,
    SleepRequested,
    GamingOn,
    GamingOff,
    /// Detail: until when.
    KeepAwakeSet,
    KeepAwakeEnded,
    /// Strata jobs on the PC; detail: kind and model, and why it failed.
    StrataJobStarted,
    StrataJobDone,
    StrataJobFailed,
    StrataJobCancelled,
    /// Relay mode switched on or off from the web UI (the switch's job
    /// follows).
    RelayOn,
    RelayOff,
    /// A preset applied or undone by its job; detail: the model.
    PresetApplied,
    PresetUndone,
    /// The PC service started Strata with a new key and the proxy took it
    /// over.
    StrataKeyChanged,
    /// A PC signed up with a one-time code (detail: the PC service's address).
    PcServiceRegistered,
    /// The update button (detail: who); then the new version or why it failed.
    PcServiceUpdateRequested,
    PcServiceUpdated,
    PcServiceUpdateFailed,
    /// A forced sleep the PC service took; detail: who, what it overrode
    /// and the job it cancelled. `SleepAccepted` follows.
    ForcedSleep,
    /// A forced Strata restart; detail: who, the job it cancelled and
    /// whether Strata started again.
    ForcedStrataRestart,
    /// "Generate summary now" in the *Connection* settings (detail: who).
    UpdateSummaryRequested,
    /// A learned expert profile reached its limit and stopped learning
    /// (detail: profile, model, tokens and time).
    ExpertProfileLearned,
    /// A Planned restart armed or called off (detail: who; for a PC service
    /// too old for it, why).
    RestartPlanned,
    RestartCancelled,
    /// The PC service took the Planned restart; `SleepAccepted` follows.
    RestartAccepted,
    /// Detail: the PC service's reason.
    RestartRefused,
    /// The PC service had not answered 5 minutes after an accepted restart.
    RestartOverdue,
    /// A Planned PC service update armed or called off (detail: who; for an
    /// update by hand, "updated by hand").
    PcServiceUpdatePlanned,
    PcServiceUpdatePlanCancelled,
}

impl EventKind {
    /// About the web UI itself rather than the PC; left out of the overview.
    pub fn is_admin(self) -> bool {
        matches!(
            self,
            Self::PasswordChanged
                | Self::SettingSaved
                | Self::SettingReset
                | Self::ApiKeyCreated
                | Self::ApiKeyRevoked
        )
    }

    /// Marks the proxy sets for the history on its own; left out of the
    /// overview, where the events that caused them already show.
    pub fn is_history_mark(self) -> bool {
        matches!(
            self,
            Self::PcSeenAwake
                | Self::PcSeenAsleep
                | Self::PcSeenGaming
                | Self::ProxyStarted
                | Self::ProxyStopped
        )
    }
}

/// How long the "keep awake" buttons keep the PC awake.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeepAwakeChoice {
    #[serde(rename = "1h")]
    OneHour,
    #[serde(rename = "4h")]
    FourHours,
    #[serde(rename = "8h")]
    EightHours,
    /// Until 8 o'clock the next morning, in the NAS's time zone.
    #[serde(rename = "morning")]
    Morning,
    /// Ends keeping awake.
    #[serde(rename = "off")]
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PcView {
    Unknown,
    Asleep,
    Waking,
    Awake,
    Gaming,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum StrataView {
    Offline,
    /// The process runs but does not answer yet: starting, or restarted by
    /// the watchdog.
    Loading,
    /// Answers the PC service, but not the proxy: the network between them
    /// drops it, e.g. the PC's firewall.
    Unreachable,
    /// Answers, but the model is not in memory; loaded with the next request.
    Unloaded,
    Ready,
    Busy {
        processing: u32,
        /// Waiting requests; only known from Strata's metrics.
        deferred: Option<u32>,
        tokens_per_sec: Option<f64>,
    },
}

/// When the PC goes to sleep, or why it does not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SleepView {
    /// Asked to sleep at this time (Unix seconds) unless a request comes.
    At(u64),
    Asleep,
    Waking,
    Gaming,
    KeptAwake {
        until: String,
    },
    Busy,
    /// The PC service refused; asked again at `retry_at` (Unix seconds).
    Refused {
        reason: String,
        retry_at: u64,
    },
    /// No PC service set up, so the proxy never asks.
    NoAgent,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventView {
    /// Local time text.
    pub time: String,
    pub kind: EventKind,
    pub detail: Option<String>,
}

#[server(prefix = "/admin/api", endpoint = "wake")]
pub async fn wake() -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.wake().map_err(bad_request)
}

/// What the PC service answered to Sleep now; mirrors the proxy's
/// `agent::SleepAnswer`. A refusal is an answer, not an error, so the
/// Overview can offer Force sleep under its reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SleepAnswer {
    Accepted,
    Refused { reason: String },
}

#[server(prefix = "/admin/api", endpoint = "sleep-now")]
pub async fn sleep_now() -> Result<SleepAnswer, ServerFnError> {
    require_login(false).await?;
    backend()?.sleep_now().await.map_err(bad_request)
}

/// A forced sleep, after a refused one or in gaming mode: only an update
/// of the PC service refuses it. Never wakes the PC.
#[server(prefix = "/admin/api", endpoint = "force-sleep")]
pub async fn force_sleep() -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.force_sleep().await.map_err(bad_request)
}

/// Arms a Planned restart: the next sleep after the idle timeout becomes a
/// restart of the PC.
#[server(prefix = "/admin/api", endpoint = "plan-restart")]
pub async fn plan_restart() -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.plan_restart().map_err(bad_request)
}

#[server(prefix = "/admin/api", endpoint = "cancel-restart")]
pub async fn cancel_restart() -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.cancel_restart();
    Ok(())
}

/// Arms a Planned PC service update: the next sleep after the idle timeout
/// updates the PC service first. Never wakes the PC.
#[server(prefix = "/admin/api", endpoint = "plan-pc-service-update")]
pub async fn plan_pc_service_update() -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.plan_pc_service_update().map_err(bad_request)
}

#[server(prefix = "/admin/api", endpoint = "cancel-pc-service-update")]
pub async fn cancel_pc_service_update() -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.cancel_pc_service_update();
    Ok(())
}

#[server(prefix = "/admin/api", endpoint = "gaming")]
pub async fn set_gaming(enabled: bool) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.set_gaming(enabled).await.map_err(bad_request)
}

/// Updates the PC service to the program the NAS carries, waking a sleeping
/// PC first.
#[server(prefix = "/admin/api", endpoint = "pc-service-update")]
pub async fn update_pc_service() -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.update_pc_service().await.map_err(bad_request)
}

#[server(prefix = "/admin/api", endpoint = "keep-awake")]
pub async fn keep_awake(choice: KeepAwakeChoice) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.keep_awake(choice).map_err(bad_request)
}

// --- Strata on the PC: setup, models, update, benchmark ---

/// The Strata page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrataPage {
    /// Why the PC service does not answer now, e.g. the PC sleeps.
    pub problem: Option<String>,
    pub gaming: bool,
    /// What the PC service reported, now or the last time it answered.
    pub info: Option<StrataInfo>,
    /// `info` is from an earlier answer.
    pub stale: bool,
    /// The local time of that earlier answer, while `info` is from one.
    #[serde(default)]
    pub as_of: Option<String>,
    /// What an available update brings; `None` without one, or when the PC
    /// service does not report it.
    #[serde(default)]
    pub update: Option<StrataUpdate>,
    /// The PC service reports no Strata key: it is older than the key per
    /// start of Strata.
    #[serde(default)]
    pub key_unreported: bool,
    /// The PC service reports no download connections: it is older than
    /// the setting.
    #[serde(default)]
    pub downloads_unreported: bool,
    /// Relay mode and its switch.
    #[serde(default)]
    pub relay: RelayView,
    /// Each model's speed benchmark runs as the proxy keeps them, also
    /// while the PC sleeps.
    #[serde(default)]
    pub benchmarks: Vec<SpeedModelRuns>,
    /// Each model's energy per 1000 tokens, also while the PC sleeps.
    #[serde(default)]
    pub energy: Vec<ModelEnergy>,
    /// What each learned expert profile learned from, as the proxy counts
    /// it.
    #[serde(default)]
    pub expert_counts: Vec<ExpertCounts>,
}

/// How far a learned expert profile has learned: its current round against
/// its limits, and what it learned in all.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpertCounts {
    /// The PC service's model id.
    pub model: String,
    pub profile: String,
    /// A round of learning runs.
    pub learning: bool,
    /// This round's tokens and seconds.
    pub tokens: u64,
    pub secs: u64,
    pub token_limit: Option<u64>,
    pub minute_limit: Option<u64>,
    /// Every finished round, this one not included.
    pub total_tokens: u64,
    pub total_secs: u64,
}

/// A model's energy per 1000 tokens over two periods.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelEnergy {
    pub model: String,
    /// The PC service's last report lists the model.
    pub installed: bool,
    /// Today and the 29 days before; `None` without a request then.
    pub last_30_days: Option<EnergyAverage>,
    pub all_time: Option<EnergyAverage>,
}

/// Σ request energy ÷ Σ output tokens × 1000 over a period.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EnergyAverage {
    pub wh_per_1000: f64,
    /// At today's price.
    pub eur_per_1000: f64,
    /// The requests counted.
    pub requests: u64,
}

/// What a model ran with when a benchmark of it ran, from the PC service's
/// report.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunSettings {
    #[serde(default)]
    pub context: Option<u32>,
    #[serde(default)]
    pub speed_projection: Option<bool>,
    #[serde(default)]
    pub strata_version: Option<String>,
    /// The active preset; `None` without one.
    #[serde(default)]
    pub preset: Option<RunPreset>,
    /// The engine environment; `None` when the PC service did not say.
    #[serde(default)]
    pub env: Option<std::collections::BTreeMap<String, String>>,
    /// The engine options set by hand (`user_args`); `None` when the PC
    /// service did not say.
    #[serde(default)]
    pub engine_options: Option<Vec<String>>,
    /// The expert profile the model started with: a learned profile's name
    /// or `Standard`; `None` when the PC service did not say.
    #[serde(default)]
    pub expert_profile: Option<String>,
    #[serde(default)]
    pub sampling: Option<StrataSampling>,
}

/// The preset a run was made with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunPreset {
    pub name: String,
    /// What it sets, as Strata writes it.
    pub settings: Vec<String>,
}

/// One speed benchmark run the proxy keeps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeedRun {
    /// Given by the proxy.
    pub id: u64,
    /// When it ran, in Unix seconds; for a failed run after an earlier
    /// result, when the proxy first saw it.
    pub at: u64,
    /// Local time of `at`, filled in by the proxy.
    #[serde(default)]
    pub at_text: String,
    /// The record as the PC service reported it.
    pub record: StrataBenchmark,
    /// It gave no result; `record.error` says why.
    pub failed: bool,
    /// `None`: settings not recorded, e.g. for runs from before the proxy
    /// kept them.
    #[serde(default)]
    pub settings: Option<RunSettings>,
}

/// A model's speed benchmark runs, newest first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpeedModelRuns {
    pub model: String,
    /// The PC service's last report lists the model.
    pub installed: bool,
    pub runs: Vec<SpeedRun>,
}

/// Relay mode in the *Connection* settings: Strata listens on the PC only, and
/// the PC service passes the proxy's requests on to it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayView {
    /// The mode the switch is set to, as the PC service last reported.
    pub on: bool,
    /// Strata does not run with that mode yet: a switch waits for Strata
    /// to finish its requests and restart, or for its next start.
    pub switching: bool,
    /// Why the switch cannot be used now; `None` if it can.
    pub blocked: Option<String>,
}

/// What a Strata update brings since the installed version.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrataUpdate {
    pub summary: UpdateSummary,
    /// Newest first; empty while the PC sleeps after a restart of the proxy.
    pub commits: Vec<UpdateCommit>,
    /// Incoming commits not in `commits`.
    pub left_out: u64,
    /// GitHub's comparison of the installed and the newest version.
    pub compare_url: Option<String>,
    /// Why "Generate summary now" cannot start now; `None` if it can.
    #[serde(default)]
    pub blocked: Option<String>,
    /// The PC sleeps: "Generate summary now" wakes it.
    #[serde(default)]
    pub wakes_pc: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UpdateCommit {
    pub short: String,
    pub subject: String,
    pub date_text: String,
    pub url: Option<String>,
}

/// The summary of an update; without Strata's, one from the numbers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum UpdateSummary {
    /// Written by Strata with `model`.
    Written { lines: Vec<String>, model: String },
    /// Strata is writing it now.
    Writing { fallback: Vec<String> },
    Unavailable {
        fallback: Vec<String>,
        /// Why the last attempt for these commits failed.
        #[serde(default)]
        reason: Option<String>,
    },
}

#[server(prefix = "/admin/api", endpoint = "strata")]
pub async fn get_strata() -> Result<StrataPage, ServerFnError> {
    require_login(false).await?;
    Ok(backend()?.strata().await)
}

pub use strata_job::*;

// Each argument of the server function is a form field of its request, which
// clippy counts against it in the code the macro writes too.
#[allow(clippy::too_many_arguments)]
mod strata_job {
    use super::*;

    /// Starts a job on the PC, waking it first if it sleeps.
    #[server(prefix = "/admin/api", endpoint = "strata-job")]
    pub async fn start_strata_job(
        kind: StrataJobKind,
        family: Option<String>,
        size: Option<String>,
        context: Option<u32>,
        model: Option<String>,
        speed_projection: Option<bool>,
        pictures: Option<bool>,
        tune_mode: Option<TuneMode>,
        tune_use: Option<TuneUse>,
        preset: Option<String>,
        options: Option<String>,
        env: Option<String>,
        profile: Option<String>,
        learn: Option<bool>,
        new_profile: Option<bool>,
        tokens: Option<String>,
        minutes: Option<String>,
    ) -> Result<(), ServerFnError> {
        require_login(false).await?;
        let form = StrataJobForm {
            kind,
            family,
            size,
            context,
            model,
            speed_projection: speed_projection.unwrap_or(false),
            pictures: pictures.unwrap_or(false),
            tune_mode: tune_mode.unwrap_or_default(),
            tune_use: tune_use.unwrap_or_default(),
            preset,
            options,
            env,
            profile,
            learn: learn.unwrap_or(false),
            new_profile: new_profile.unwrap_or(false),
            tokens,
            minutes,
        };
        backend()?.start_strata_job(form).await.map_err(|e| {
            match e.ends_with(crate::labels::PROFILE_TAKEN) {
                true => conflict(e),
                false => bad_request(e),
            }
        })
    }
}

/// Turns relay mode on or off: a job on the PC that restarts Strata once
/// it is idle. Never wakes the PC.
#[server(prefix = "/admin/api", endpoint = "strata-relay")]
pub async fn set_relay(on: bool) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.set_relay(on).await.map_err(bad_request)
}

/// Turns *Keep conversations across restarts* on or off and sets its
/// cleanup choice (hours, 0 never): a job on the PC that restarts Strata
/// once it is idle. Never wakes the PC.
#[server(prefix = "/admin/api", endpoint = "strata-conversations")]
pub async fn set_conversation_cache(
    keep: bool,
    delete_after_hours: u32,
) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?
        .set_conversation_cache(keep, delete_after_hours)
        .await
        .map_err(bad_request)
}

/// A forced Strata restart: the PC service cancels a running job, kills
/// Strata and starts it again where it can. Never wakes the PC.
#[server(prefix = "/admin/api", endpoint = "strata-force-restart")]
pub async fn force_restart_strata() -> Result<ForcedRestart, ServerFnError> {
    require_login(false).await?;
    backend()?.force_restart_strata().await.map_err(bad_request)
}

/// Has Strata write the update summary now, waking the PC first if it
/// sleeps (#193).
#[server(prefix = "/admin/api", endpoint = "strata-update-summary")]
pub async fn generate_update_summary() -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?
        .generate_update_summary()
        .await
        .map_err(bad_request)
}

#[server(prefix = "/admin/api", endpoint = "strata-cancel")]
pub async fn cancel_strata_job() -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.cancel_strata_job().await.map_err(bad_request)
}

/// The optimization prompt for an installed model; never wakes the PC.
#[server(prefix = "/admin/api", endpoint = "strata-optimization-prompt")]
pub async fn get_optimization_prompt(model: String) -> Result<String, ServerFnError> {
    require_login(false).await?;
    backend()?
        .optimization_prompt(model)
        .await
        .map_err(bad_request)
}

// --- The code benchmark, run by the container code-bench on the NAS ---

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeBenchState {
    Running,
    Done,
    Failed,
    Cancelled,
}

/// One task of a run, as the runner reports it (tools/code-bench/runner.py).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodeBenchTask {
    pub name: String,
    pub title: String,
    /// `pending`, `running`, `done` or `cancelled`.
    pub state: String,
    #[serde(default)]
    pub total_secs: Option<f64>,
    /// Model calls opencode made.
    #[serde(default)]
    pub steps: u32,
    #[serde(default)]
    pub input_tokens: u64,
    #[serde(default)]
    pub output_tokens: u64,
    /// Output tokens over the time the model calls took.
    #[serde(default)]
    pub output_tps: Option<f64>,
    /// The model's last text to the user, e.g. why it stopped without a
    /// change; none when it wrote none, also in runs from before it was kept.
    #[serde(default)]
    pub last_message: Option<String>,
    /// Hidden tests passed, out of `total`.
    #[serde(default)]
    pub passed: u32,
    #[serde(default)]
    pub total: u32,
    /// opencode was stopped at the time limit.
    #[serde(default)]
    pub timed_out: bool,
    /// The Python files the agent left, by path (a `files` task).
    #[serde(default)]
    pub files: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub test_output: String,
    #[serde(default)]
    pub error: Option<String>,
    /// `files` (its files and hidden tests sent along), `repo` (a checkout in
    /// the runner's image, scored by the feature's tests) or `new-repo` (a
    /// project built from TASK.md, scored by the runner's hidden tests).
    #[serde(default = "files_kind")]
    pub kind: String,
    /// The change: against the checkout for a `repo` task, against an empty
    /// folder for a `files` or `new-repo` task, whose whole project is new.
    #[serde(default)]
    pub diff: Option<String>,
    /// A `repo` task: tests that passed on the checkout and fail after the
    /// change, as `<test binary>::<test>`.
    #[serde(default)]
    pub broken: Vec<String>,
    /// The linter and compiler warnings the change adds, as their tools print
    /// them without positions: only new ones in a `repo` task, every one in a
    /// `files` or `new-repo` task.
    #[serde(default)]
    pub warnings_added: Vec<String>,
    /// The change's size: non-test source lines added and removed, leaving
    /// out test, lock and generated files.
    #[serde(default)]
    pub lines_changed: u64,
    /// The same for the reference solution: how large the change is against it.
    #[serde(default)]
    pub reference_lines_changed: u64,
    /// The reference change (a `repo` task) or reference solution (a `files`
    /// or `new-repo` task), against an empty folder.
    #[serde(default)]
    pub reference_diff: Option<String>,
    /// The judge's grade of the change; none when no judge graded it, also in
    /// runs from before the judge.
    #[serde(default)]
    pub quality: Option<CodeBenchQuality>,
    /// Why there is no quality score, e.g. that no judge is set or the judge
    /// failed; kept next to the task, so the run goes on.
    #[serde(default)]
    pub quality_error: Option<String>,
}

/// The judge's grade of a task's change, criterion by criterion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodeBenchQuality {
    /// The mean of the criteria's grades, 0 to 10, one decimal.
    pub grade: f64,
    /// One sentence per criterion, with that criterion's grade.
    pub reasons: Vec<CodeBenchReason>,
    /// The warnings the change added, as the linter printed them.
    pub warnings_added: Vec<String>,
    /// The change's counted lines over the reference's, one decimal; none
    /// while the reference has no counted line.
    #[serde(default)]
    pub size_ratio: Option<f64>,
    /// The quality score: the grade minus the warnings and the size, never
    /// below 0, one decimal.
    pub score: f64,
}

/// One criterion of the judge's rubric, with its grade and sentence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodeBenchReason {
    pub criterion: String,
    pub grade: f64,
    pub reason: String,
}

impl CodeBenchTask {
    /// What the task counts for, out of `total`: hidden tests passed, one
    /// off for each earlier test it broke, never below 0.
    pub fn score(&self) -> u32 {
        self.passed
            .saturating_sub(u32::try_from(self.broken.len()).unwrap_or(u32::MAX))
    }
}

fn files_kind() -> String {
    "files".into()
}

/// A run of the tasks with one model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodeBenchRun {
    pub model: String,
    pub state: CodeBenchState,
    #[serde(default)]
    pub error: Option<String>,
    /// Unix seconds.
    pub started: u64,
    #[serde(default)]
    pub ended: Option<u64>,
    pub tasks: Vec<CodeBenchTask>,
    /// Local time of the end, filled in by the proxy.
    #[serde(default)]
    pub at_text: String,
    /// Given by the proxy when it keeps the run; the runner's own id is
    /// not kept.
    #[serde(default)]
    pub id: u64,
    /// What the model ran with; `None`: settings not recorded.
    #[serde(default)]
    pub settings: Option<RunSettings>,
    /// From older proxies, which noted a later failed run on the result it
    /// left standing: why, and when (Unix seconds). Read once into a failed
    /// run of its own, never written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_later: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_at: Option<u64>,
    /// The judge model that graded the run's tasks; none when no judge
    /// graded them or the run comes from before the judge.
    #[serde(default)]
    pub judge_model: Option<String>,
    /// A later grade came from another judge model, so the run's quality is
    /// not comparable with runs one judge graded.
    #[serde(default)]
    pub judge_mixed: bool,
}

impl CodeBenchRun {
    /// The tasks' scores together.
    pub fn score(&self) -> u32 {
        self.tasks.iter().map(CodeBenchTask::score).sum()
    }

    /// The mean quality of the graded tasks, one decimal; none when no task
    /// was graded.
    pub fn quality(&self) -> Option<f64> {
        let scores: Vec<f64> = self
            .tasks
            .iter()
            .filter_map(|t| t.quality.as_ref().map(|q| q.score))
            .collect();
        if scores.is_empty() {
            return None;
        }
        let mean = scores.iter().sum::<f64>() / scores.len() as f64;
        Some((mean * 10.0).round() / 10.0)
    }
}

/// A model's code benchmark runs, newest first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodeBenchModelRuns {
    pub model: String,
    /// The PC service's last report lists the model.
    pub installed: bool,
    pub runs: Vec<CodeBenchRun>,
}

/// A task of the code benchmark, for the card: what a run holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodeBenchTaskInfo {
    pub name: String,
    pub title: String,
    /// Its time limit in seconds.
    pub limit_secs: u64,
}

/// The progress of a run that benchmarks all models: `Model {model} of
/// {models} · task {task} of {tasks}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodeBenchAll {
    /// Models in the run (m), and the one being benchmarked now (n), 1-based.
    pub models: usize,
    pub model: usize,
    /// Tasks per model (N) and the one being solved now (k), 1-based.
    pub tasks: usize,
    pub task: usize,
    /// The model active before the run, activated again at the end.
    pub restore: String,
}

/// The code benchmark card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodeBenchPage {
    /// Why no run can start now, e.g. the container does not answer.
    pub problem: Option<String>,
    /// The running run, or the last one if it did not finish.
    pub run: Option<CodeBenchRun>,
    /// Each model's kept runs, finished and failed.
    pub history: Vec<CodeBenchModelRuns>,
    /// A run over all models, or the last one that did not finish.
    pub all: Option<CodeBenchAll>,
    /// How many models are installed, so the card knows a run over all needs
    /// at least two.
    #[serde(default)]
    pub models: usize,
    /// The tasks every run holds, with their limits, for the dialogs and
    /// for results of older runs that lack some.
    #[serde(default)]
    pub tasks: Vec<CodeBenchTaskInfo>,
}

/// Which suite of the code benchmark a run, its card and its results are of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeBenchSuite {
    /// The four fixed tasks of the code benchmark.
    Code,
    /// The extended code benchmark's heavier tasks.
    Extended,
}

impl CodeBenchSuite {
    /// The card's heading.
    pub fn title(self) -> &'static str {
        match self {
            Self::Code => "Code benchmark",
            Self::Extended => "Extended code benchmark",
        }
    }

    /// The card's name in the HTML, for the browser checks.
    pub fn data(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Extended => "extended",
        }
    }
}

/// The card's data for `suite`. `fresh` when the first render asks or a
/// model job ended, when the installed models may have changed; a
/// progress poll keeps the proxy's last model report.
#[server(prefix = "/admin/api", endpoint = "code-bench")]
pub async fn get_code_bench(
    suite: CodeBenchSuite,
    fresh: bool,
) -> Result<CodeBenchPage, ServerFnError> {
    require_login(false).await?;
    Ok(backend()?.code_bench(suite, fresh).await)
}

/// Lets the active model solve the suite's tasks; the PC wakes with the
/// first request.
#[server(prefix = "/admin/api", endpoint = "code-bench-start")]
pub async fn start_code_bench(suite: CodeBenchSuite) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?
        .start_code_bench(suite)
        .await
        .map_err(bad_request)
}

/// Runs the suite for every installed model in turn; the model active
/// before it comes back at the end.
#[server(prefix = "/admin/api", endpoint = "code-bench-start-all")]
pub async fn start_code_bench_all(suite: CodeBenchSuite) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?
        .start_code_bench_all(suite)
        .await
        .map_err(bad_request)
}

#[server(prefix = "/admin/api", endpoint = "code-bench-cancel")]
pub async fn cancel_code_bench(suite: CodeBenchSuite) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?
        .cancel_code_bench(suite)
        .await
        .map_err(bad_request)
}

/// The model ids the code benchmark's judge lists, for the model field; an
/// error says why there are none.
#[server(prefix = "/admin/api", endpoint = "judge-models")]
pub async fn get_judge_models() -> Result<Vec<String>, ServerFnError> {
    require_login(false).await?;
    // A judge that cannot answer must not leave a 400 on a page it renders
    // during SSR: the page's status is fixed when its first chunk leaves, so
    // it cannot be corrected afterwards, and the page still has to arrive as
    // the page it is (#478). A page render is the one context with a
    // RequestUrl; over the endpoint the 400 still says why the choices are
    // empty.
    let page_render = use_context::<RequestUrl>().is_some();
    backend()?.judge_models().await.map_err(|e| {
        if page_render {
            ServerFnError::new(e)
        } else {
            bad_request(e)
        }
    })
}

/// Which benchmark a run is of: the speed benchmark, the code benchmark or
/// the extended code benchmark.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BenchmarkKind {
    Speed,
    Code,
    Extended,
}

impl From<CodeBenchSuite> for BenchmarkKind {
    fn from(suite: CodeBenchSuite) -> Self {
        match suite {
            CodeBenchSuite::Code => Self::Code,
            CodeBenchSuite::Extended => Self::Extended,
        }
    }
}

/// Deletes one run of a benchmark; never wakes the PC.
#[server(prefix = "/admin/api", endpoint = "benchmark-delete-run")]
pub async fn delete_benchmark_run(benchmark: BenchmarkKind, id: u64) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?
        .delete_benchmark_run(benchmark, id)
        .map_err(bad_request)
}

/// Deletes all runs of a benchmark for a model no longer installed; never
/// wakes the PC.
#[server(prefix = "/admin/api", endpoint = "benchmark-delete-model")]
pub async fn delete_benchmark_model(
    benchmark: BenchmarkKind,
    model: String,
) -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?
        .delete_benchmark_model(benchmark, &model)
        .map_err(bad_request)
}

/// A job as the page asks for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StrataJobForm {
    pub kind: StrataJobKind,
    pub family: Option<String>,
    pub size: Option<String>,
    pub context: Option<u32>,
    pub model: Option<String>,
    /// Strata's experimental speed projection, for setup and another model;
    /// on or off for an installed one.
    pub speed_projection: bool,
    /// Picture reading for a model being installed or added.
    pub pictures: bool,
    /// How a tune looks and what it judges speed by.
    pub tune_mode: TuneMode,
    pub tune_use: TuneUse,
    /// The preset to apply or undo, by its id.
    pub preset: Option<String>,
    /// The engine options to save, as the field holds them.
    pub options: Option<String>,
    /// The engine environment to save, as its field holds it.
    pub env: Option<String>,
    /// The expert profile to use, learn or delete; `None` is the one Strata
    /// ships.
    pub profile: Option<String>,
    /// Learn into `profile`; `false` ends learning.
    pub learn: bool,
    /// `profile` is a new one: refused when the model has it already.
    pub new_profile: bool,
    /// The limits of a round of learning, as their fields hold them.
    pub tokens: Option<String>,
    pub minutes: Option<String>,
}

// --- History: the PC's states over a range of days ---

/// How much time one bar of the history covers; the proxy picks it from the
/// length of the range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryBucket {
    /// Ranges up to 62 days.
    #[default]
    Day,
    /// Up to 366 days; weeks start on Monday.
    Week,
    Month,
}

/// Where the energy of a bar comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnergySource {
    /// From the power plug: every hour with samples for at least half its
    /// minutes.
    Measured,
    /// From the watt settings (energy estimate).
    #[default]
    Estimated,
    /// Some hours measured, some estimated.
    Mixed,
}

impl EnergySource {
    /// The word for it on the History page and in its CSV.
    pub fn word(&self) -> &'static str {
        match self {
            Self::Measured => "measured",
            Self::Estimated => "estimated",
            Self::Mixed => "mixed",
        }
    }
}

/// Energy and savings over a bar or the whole range. € use today's
/// price for all of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Energy {
    pub kwh: f64,
    pub eur: f64,
    /// Against running awake around the clock: asleep hours × (awake W −
    /// asleep W), always from the settings.
    pub saved_kwh: f64,
    pub saved_eur: f64,
    pub source: EnergySource,
}

/// The settings the energy estimate and the € use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PowerSettings {
    pub awake_watts: f64,
    pub asleep_watts: f64,
    pub price_ct_per_kwh: f64,
}

/// One bar of the history: a day, a week or a month, as `HistoryView::bucket`
/// says.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryDay {
    /// The first day of the bar in the NAS's time zone, e.g. `2026-10-19`;
    /// for the first bar not before the range's first day.
    pub date: String,
    /// The bar as the page names it: `2026-10-17` for a day or a week from
    /// that day, `2026-10` for a month.
    pub label: String,
    pub awake_h: f64,
    pub gaming_h: f64,
    pub asleep_h: f64,
    /// Time the proxy could not observe; never counted as sleep or awake.
    pub unknown_h: f64,
    pub energy: Energy,
}

/// The same hours summed over the whole range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HistoryTotals {
    pub awake_h: f64,
    pub gaming_h: f64,
    pub asleep_h: f64,
    pub unknown_h: f64,
    pub energy: Energy,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryView {
    /// One entry per bar, oldest first.
    pub days: Vec<HistoryDay>,
    pub bucket: HistoryBucket,
    pub totals: HistoryTotals,
    /// The range's first and last day, `2026-10-13` and `2026-10-19`.
    pub from: String,
    pub to: String,
    pub power: PowerSettings,
    /// False while no PC service is set up: the proxy cannot see what the PC
    /// does on its own, so the history stays incomplete.
    pub agent_configured: bool,
}

/// The history over `range`: `7d` for the last 7 days today included, `12m`
/// for the last twelve months, `all` back to the first event, or two days
/// as `2026-01-01..2026-03-31`, both included.
#[server(prefix = "/admin/api", endpoint = "history")]
pub async fn get_history(range: String) -> Result<HistoryView, ServerFnError> {
    require_login(false).await?;
    Ok(backend()?.history(range).await)
}

/// The header of the history's CSV download.
const CSV_HEADER: &str =
    "date,awake_h,gaming_h,asleep_h,unknown_h,kwh,eur,saved_kwh,saved_eur,source";

/// The History as a CSV file: the header line, then one row per bar, oldest
/// first — no label column, no totals. Hours have two decimals, energy three,
/// euros two; every line ends with `\r\n` and nothing is quoted.
pub fn history_csv(view: &HistoryView) -> String {
    let mut out = String::from(CSV_HEADER);
    out.push_str("\r\n");
    for day in &view.days {
        let e = day.energy;
        out.push_str(&format!(
            "{},{:.2},{:.2},{:.2},{:.2},{:.3},{:.2},{:.3},{:.2},{}\r\n",
            day.date,
            day.awake_h,
            day.gaming_h,
            day.asleep_h,
            day.unknown_h,
            e.kwh,
            e.eur,
            e.saved_kwh,
            e.saved_eur,
            e.source.word(),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_request_row_without_a_state_is_finished() {
        // As the request log stored rows before running rows came.
        let row: RequestRow = serde_json::from_str(
            r#"{"id":3,"at":1761426000,"key":"Test","model":null,"api":"chat","start":"prompt","answer":"text","prompt_tokens":5,"cached_tokens":0,"output_tokens":2,"prefill_tokens":null,"prefill_ms":null,"generation_tokens":null,"generation_ms":null,"first_token_ms":null,"wait_ms":0,"duration_ms":40,"outcome":{"kind":"done"}}"#,
        )
        .unwrap();
        assert_eq!(row.state, RequestState::Finished);
        assert_eq!(row.thinking_tokens, None);
    }

    fn bar(
        date: &str,
        awake: f64,
        gaming: f64,
        asleep: f64,
        unknown: f64,
        energy: Energy,
    ) -> HistoryDay {
        HistoryDay {
            date: date.to_string(),
            label: date.to_string(),
            awake_h: awake,
            gaming_h: gaming,
            asleep_h: asleep,
            unknown_h: unknown,
            energy,
        }
    }

    fn view_of(days: Vec<HistoryDay>) -> HistoryView {
        HistoryView {
            days,
            bucket: HistoryBucket::Day,
            totals: HistoryTotals::default(),
            from: "2026-10-13".into(),
            to: "2026-10-19".into(),
            power: PowerSettings::default(),
            agent_configured: true,
        }
    }

    #[test]
    fn csv_lists_the_header_and_one_row_per_bar_oldest_first() {
        let view = view_of(vec![
            bar(
                "2026-10-13",
                5.0,
                1.0,
                17.0,
                1.0,
                Energy {
                    kwh: 0.4,
                    eur: 0.12,
                    saved_kwh: 0.05,
                    saved_eur: 0.014,
                    source: EnergySource::Estimated,
                },
            ),
            bar(
                "2026-10-14",
                2.0,
                0.0,
                22.0,
                0.0,
                Energy {
                    kwh: 0.2,
                    eur: 0.06,
                    saved_kwh: 0.06,
                    saved_eur: 0.018,
                    source: EnergySource::Measured,
                },
            ),
        ]);
        let csv = history_csv(&view);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(
            lines[0],
            "date,awake_h,gaming_h,asleep_h,unknown_h,kwh,eur,saved_kwh,saved_eur,source"
        );
        assert_eq!(
            lines[1],
            "2026-10-13,5.00,1.00,17.00,1.00,0.400,0.12,0.050,0.01,estimated"
        );
        assert_eq!(
            lines[2],
            "2026-10-14,2.00,0.00,22.00,0.00,0.200,0.06,0.060,0.02,measured"
        );
        assert_eq!(lines.len(), 3);
        assert!(csv.ends_with("\r\n"));
    }

    #[test]
    fn csv_rounds_hours_to_two_and_energy_to_three_decimals() {
        let view = view_of(vec![bar(
            "2026-10-13",
            5.4567,
            1.2,
            17.004,
            0.34,
            Energy {
                kwh: 1.23456,
                eur: 0.3612,
                saved_kwh: 0.5,
                saved_eur: 0.144,
                source: EnergySource::Mixed,
            },
        )]);
        let csv = history_csv(&view);
        assert_eq!(
            csv.lines().nth(1).unwrap(),
            "2026-10-13,5.46,1.20,17.00,0.34,1.235,0.36,0.500,0.14,mixed"
        );
    }

    #[test]
    fn csv_names_all_three_energy_sources() {
        for (source, word) in [
            (EnergySource::Measured, "measured"),
            (EnergySource::Estimated, "estimated"),
            (EnergySource::Mixed, "mixed"),
        ] {
            let view = view_of(vec![bar(
                "2026-10-13",
                0.0,
                0.0,
                0.0,
                0.0,
                Energy {
                    source,
                    ..Energy::default()
                },
            )]);
            let expected = format!(",{word}\r\n");
            assert!(history_csv(&view).ends_with(&expected));
        }
    }

    #[test]
    fn csv_of_a_week_view_lists_the_weeks_with_their_dates() {
        let mut view = view_of(vec![
            bar(
                "2026-09-28",
                40.0,
                5.0,
                120.0,
                3.0,
                Energy {
                    kwh: 3.2,
                    eur: 0.96,
                    saved_kwh: 1.4,
                    saved_eur: 0.42,
                    source: EnergySource::Estimated,
                },
            ),
            bar(
                "2026-10-05",
                35.0,
                8.0,
                121.0,
                0.0,
                Energy {
                    kwh: 2.9,
                    eur: 0.87,
                    saved_kwh: 1.5,
                    saved_eur: 0.45,
                    source: EnergySource::Estimated,
                },
            ),
        ]);
        view.bucket = HistoryBucket::Week;
        let csv = history_csv(&view);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1].split(',').next().unwrap(), "2026-09-28");
        assert_eq!(lines[2].split(',').next().unwrap(), "2026-10-05");
    }

    #[test]
    fn csv_of_an_empty_history_is_the_header_line_only() {
        let csv = history_csv(&view_of(vec![]));
        assert_eq!(
            csv,
            "date,awake_h,gaming_h,asleep_h,unknown_h,kwh,eur,saved_kwh,saved_eur,source\r\n"
        );
    }
}

/// Where a broken request body broke, as the Transport check tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrokenSide {
    /// Broken when it reached the proxy.
    Arrival,
    /// The PC service's relay got fewer or other bytes than the proxy sent.
    Network,
    /// Passed on whole, and Strata refused it as invalid JSON.
    Strata,
}

impl BrokenSide {
    pub const ALL: [Self; 3] = [Self::Arrival, Self::Network, Self::Strata];

    /// The label value of the metrics endpoint.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Arrival => "arrival",
            Self::Network => "network",
            Self::Strata => "strata",
        }
    }
}

/// What the PC service's relay counted of a body Strata refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RelayCount {
    /// The PC service sent no counts: one older than 1.5.0.
    NotMeasured,
    Measured {
        /// Bytes it got from the proxy.
        received: u64,
        /// Bytes it handed on to Strata.
        passed: u64,
        /// Whether what it got has the proxy's SHA-256; `None` when it
        /// did not say.
        checksum_matches: Option<bool>,
    },
}

/// One request whose body broke on its way to Strata: numbers and the
/// parser's message only; the body itself is fetched on its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BrokenBodyRow {
    /// Grows with every row.
    pub id: u64,
    /// Unix time in seconds when the request reached the proxy.
    pub at: u64,
    /// `at` in the NAS's time zone, filled in when the row is sent.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub time: String,
    /// The name of the API key that sent it.
    pub key: String,
    pub path: String,
    pub side: BrokenSide,
    /// The `Content-Length` the client announced; `None` without one.
    pub announced: Option<u64>,
    /// The bytes the proxy received.
    pub received: u64,
    /// Where the JSON breaks: a byte of what arrived (side `arrival`), or
    /// the character Strata's message names.
    pub break_at: u64,
    /// The proxy's parser message, or Strata's.
    pub message: String,
    /// What the proxy sent on: bytes and characters (Unicode code points,
    /// as Strata counts them). `None` for a body broken on arrival.
    pub sent_bytes: Option<u64>,
    pub sent_chars: Option<u64>,
    /// The relay's counts; `None` when the request went to Strata directly
    /// or broke on arrival.
    pub relay: Option<RelayCount>,
    /// Its body is saved and can be downloaded.
    #[serde(default)]
    pub saved: bool,
}

/// The *Transport* settings: the switch and the last broken requests.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TransportCheckView {
    /// `SAVE_BROKEN_BODIES` is on.
    pub saving: bool,
    /// Newest first.
    pub rows: Vec<BrokenBodyRow>,
}

#[server(prefix = "/admin/api", endpoint = "transport-check")]
pub async fn get_transport_check() -> Result<TransportCheckView, ServerFnError> {
    require_login(false).await?;
    Ok(backend()?.transport_check().await)
}

/// Deletes every saved body; the rows stay.
#[server(prefix = "/admin/api", endpoint = "delete-broken-bodies")]
pub async fn delete_broken_bodies() -> Result<(), ServerFnError> {
    require_login(false).await?;
    backend()?.delete_broken_bodies().await.map_err(bad_request)
}
