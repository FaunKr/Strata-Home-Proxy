//! `GET /strata`: Strata on the PC, its models, Strata's catalog,
//! benchmarks and what an update brings.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{MachineFacts, StrataJob, StrataOptions};

/// The longest context `set_context` takes: the model's trained length,
/// which needs no rope scaling. Longer ones only Setup sets up.
pub const MAX_SWITCHED_CONTEXT: u32 = 262_144;

/// `GET /strata` as the PC service answers it: what the Strata page shows,
/// and the incoming commits, which stay on the NAS.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrataReport {
    #[serde(flatten)]
    pub info: StrataInfo,
    /// What newer commits bring, while there are some; missing before the
    /// first check and from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<Incoming>,
}

impl StrataReport {
    pub fn into_parts(self) -> (StrataInfo, Option<Incoming>) {
        (self.info, self.update)
    }
}

/// Strata on the PC. Never holds the Strata key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrataInfo {
    pub installed: bool,
    /// How Strata is installed; `None` before it is and from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<StrataInstall>,
    /// An old Strata folder from source is still there: the one Strata
    /// runs from, or the one left after the switch to the Strata Terminal;
    /// `false` from older services.
    #[serde(default)]
    pub old_strata_folder: bool,
    /// The Strata Terminal's Strata has answered `/health` once; `false`
    /// before and from older services.
    #[serde(default)]
    pub terminal_served: bool,
    /// The Strata Terminal's version, or the short commit of a Strata
    /// folder from source.
    #[serde(default)]
    pub version: Option<String>,
    /// Whether Strata's source has newer commits; `None` until known.
    #[serde(default)]
    pub update_available: Option<bool>,
    pub models: Vec<StrataModel>,
    pub families: Vec<StrataFamily>,
    /// Strata's catalog as the installed Strata reads it; empty while it is
    /// being read, when it cannot be read and without Strata.
    pub catalog: Vec<StrataSize>,
    /// The PC service is reading Strata's catalog; `false` from older
    /// services.
    #[serde(default, skip_serializing_if = "is_false")]
    pub catalog_reading: bool,
    /// Why Strata's catalog could not be read (an older Strata, a failed
    /// read): the model choice asks for a Strata update instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_unreadable: Option<String>,
    #[serde(default)]
    pub recommended: Option<String>,
    pub contexts: Vec<u32>,
    pub default_context: u32,
    pub ram_gb: f64,
    /// Dedicated VRAM of the biggest card, which Gyro's fit and the
    /// recommendation count; `None` without a card or from older services.
    #[serde(default)]
    pub vram_gb: Option<f64>,
    #[serde(default)]
    pub disk_free_gb: Option<f64>,
    pub data_dir: String,
    /// What the PC is; missing from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineFacts>,
    /// The last successful run, for proxies that know only one.
    #[serde(default)]
    pub benchmark: Option<StrataBenchmark>,
    /// Each model's last run; empty from older services.
    #[serde(default)]
    pub benchmarks: Vec<StrataBenchmark>,
    #[serde(default)]
    pub job: Option<StrataJob>,
    /// What the installed Strata Terminal offers to tune; `None` before it
    /// was read, without a Terminal and from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<StrataOptions>,
    /// Saved conversations: Strata's conversation cache on the SSD, kept
    /// across restarts; `None` from older services and while Strata runs
    /// from an old Strata folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_cache: Option<ConversationCache>,
}

/// *Keep conversations across restarts* and what it keeps.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationCache {
    /// The switch: the models whose engine takes it start with
    /// `--conversation-spill-persist`.
    pub keep: bool,
    /// Saved conversations not used for this many hours are deleted every
    /// hour; 0: never (Strata's own size cap alone).
    #[serde(default = "default_conversation_cleanup")]
    pub delete_after_hours: u32,
    /// Bytes of the saved conversations on the SSD.
    #[serde(default)]
    pub bytes: u64,
    /// The installed models (by model id) that keep conversations.
    #[serde(default)]
    pub models: Vec<String>,
}

/// The cleanup choices `set_conversation_cache` takes, in hours; 0 is
/// never.
pub const CONVERSATION_CLEANUP_HOURS: [u32; 5] = [0, 6, 24, 72, 168];

/// The cleanup choice when none is given: 3 days.
pub const DEFAULT_CONVERSATION_CLEANUP_HOURS: u32 = 72;

/// A cleanup choice `set_conversation_cache` takes: one of
/// [`CONVERSATION_CLEANUP_HOURS`].
pub fn is_conversation_cleanup(hours: u32) -> bool {
    CONVERSATION_CLEANUP_HOURS.contains(&hours)
}

/// [`DEFAULT_CONVERSATION_CLEANUP_HOURS`] for serde.
pub fn default_conversation_cleanup() -> u32 {
    DEFAULT_CONVERSATION_CLEANUP_HOURS
}

/// How Strata is installed on the PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrataInstall {
    /// The Strata Terminal, from Strata's install script.
    Terminal,
    /// An older Strata folder from source (a Git clone).
    Source,
}

/// An installed model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrataModel {
    /// Setup's id, e.g. `IQ3_XXS` or `coder-IQ1_M`.
    pub id: String,
    #[serde(default)]
    pub family: Option<String>,
    #[serde(default)]
    pub size: Option<String>,
    /// Bytes of all files it uses, those other models use too included.
    pub disk_bytes: u64,
    /// What deleting it frees: its files in the Strata data folder that no
    /// other model uses; `None` from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removable_bytes: Option<u64>,
    pub active: bool,
    /// Its config loads a control vector, Strata's or another one; `None`
    /// from older services.
    #[serde(default)]
    pub speed_projection: Option<bool>,
    /// The context it starts with (`--max-context` or `--max-ctx`); `None`
    /// if its config does not say, or from older services.
    #[serde(default)]
    pub context: Option<u32>,
    /// The contexts Strata offers for its size alone (a Qwen4-35B-A3B
    /// build's own list), which `set_context` takes, beyond
    /// [`MAX_SWITCHED_CONTEXT`] too; `None` for a model that takes the
    /// catalog's list, or from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contexts: Option<Vec<u32>>,
    /// Strata's recovery from repeated reasoning passages: `off`, `stop` or
    /// `recover`; `None` from older services.
    #[serde(default)]
    pub loop_recovery: Option<String>,
    /// What a request without sampling fields gets; `None` while Strata's
    /// version cannot be read, or from older services.
    #[serde(default)]
    pub sampling: Option<StrataSampling>,
    /// Whether its run config has a picture reader: without a `vision`
    /// section `off`, with one `gpu` or `cpu` by `vision.gpu`; `None` for a
    /// config that cannot be read, or from older services.
    #[serde(default)]
    pub pictures: Option<Pictures>,
    /// Its run config as JSON text, laid out as Strata writes it, without
    /// `api_key` and with every path cut to its file name; `None` if it
    /// cannot be read, or from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
    /// Its engine options set by hand (`user_args`), each path cut to its
    /// file name; empty without any, `None` when its Strata keeps none
    /// (no `args_written`), or from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_args: Option<Vec<String>>,
    /// The args Strata starts it with, `user_args` over `args`, cut the
    /// same way; `None` from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_args: Option<Vec<String>>,
    /// Its engine environment (`env`), each path cut to its file name;
    /// empty without any, `None` from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    /// Its Chat settings from Strata's web app as JSON text, cut the same
    /// way; `None` without the file, or from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_settings: Option<String>,
    /// The output of its latest load; `None` before one was seen, or from
    /// older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_lines: Option<crate::LoadLines>,
    /// Whether Strata's tuner can tune it; `None` from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunable: Option<bool>,
    /// Why it cannot be tuned, when it cannot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tune_unavailable: Option<String>,
    /// Its latest tune; `None` before one, or from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_tune: Option<crate::StrataTune>,
    /// Its presets for its current choices; `None` before Strata was asked,
    /// without the Strata Terminal, or from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presets: Option<crate::StrataPresets>,
    /// Its expert profiles; `None` for a model whose run config names no
    /// expert profile, without the Strata Terminal, or from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expert_profiles: Option<crate::ExpertProfiles>,
}

/// Picture reading of an installed model, as its run config has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pictures {
    /// No `vision` section: the model reads no pictures.
    Off,
    /// A `vision` section whose reader is the CPU one.
    Cpu,
    /// A `vision` section with the GPU reader (`vision.gpu` is true).
    Gpu,
}

/// Which defaults the PC's Strata applies to a request without sampling
/// fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SamplingSupport {
    /// The model card's sets, then the config and the Chat settings.
    ModelCard,
    /// Only the config's block and the Chat settings.
    Config,
    /// None: Strata decodes greedily.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SamplingSource {
    ModelCard,
    Config,
    ChatSettings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SamplingField {
    pub name: String,
    pub value: f64,
    pub source: SamplingSource,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrataSampling {
    pub support: SamplingSupport,
    /// With thinking; empty is greedy.
    pub thinking: Vec<SamplingField>,
    /// Without thinking.
    pub instruct: Vec<SamplingField>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrataFamily {
    pub id: String,
    pub title: String,
    /// Setup offers the experimental speed projection; older services do
    /// not say so.
    #[serde(default)]
    pub speed_projection: bool,
    /// Setup can set up picture reading for this family; older services do
    /// not say so.
    #[serde(default)]
    pub pictures: bool,
}

/// A size from Strata's catalog.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrataSize {
    /// Model id, e.g. `coder-IQ1_M`.
    pub id: String,
    pub family: String,
    pub size: String,
    pub download_gb: f64,
    pub ram_gb: u32,
    /// `ram_gb` is RAM and VRAM together (Gyro); `false` from older services.
    #[serde(default)]
    pub memory_with_vram: bool,
    /// The PC has the memory for it.
    pub fits: bool,
    /// Parts are downloaded already; installing continues there.
    pub partly_downloaded: bool,
    /// Strata's one line about the size; empty from older services.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// Strata's verdict for this PC, e.g. `fits` or `tight: …`; missing
    /// when Strata gave none and from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    /// Strata marks the size experimental; `false` from older services.
    #[serde(default, skip_serializing_if = "is_false")]
    pub experimental: bool,
    /// Setup can set up picture reading for this size; missing from older
    /// services, which say it per family (`StrataFamily::pictures`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pictures: Option<bool>,
}

/// A model's last benchmark run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrataBenchmark {
    pub model: String,
    /// Tokens per second while answering, e.g. `38.5 Token/s`; empty when
    /// the run failed.
    pub result: String,
    /// Unix seconds.
    pub at: u64,
    /// Local time text for the web UI, filled in by the proxy; the
    /// PC service never sends it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub at_text: String,
    /// Chat decode tokens per second; missing from older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decode_tps: Option<f64>,
    /// Tokens per second reading a 4K prompt, if the benchmark said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tps: Option<f64>,
    /// What it was measured with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_projection: Option<bool>,
    /// Short commit of the Strata folder, or the Strata Terminal's
    /// version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Why its run in a comparison gave no result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What measured it; missing from older records, which came from
    /// `BENCH.bat`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<BenchTool>,
}

/// The benchmark that made a result. The two measure differently, so their
/// tokens/s are not comparable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BenchTool {
    /// `BENCH.bat` of a Strata folder from source.
    BenchBat,
    /// Strata's standard benchmark, `strata bench run`.
    StrataBench,
}

/// What an update would bring: the commits Strata's Git source has and the
/// Strata folder lacks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Incoming {
    /// Full hash of the upstream commit.
    pub upstream: String,
    /// All incoming commits; `commits` holds at most 200 of them.
    pub total: u64,
    /// Newest first.
    pub commits: Vec<IncomingCommit>,
    pub files: Vec<ChangedFile>,
    /// URL of the upstream remote.
    #[serde(default)]
    pub remote: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingCommit {
    pub hash: String,
    /// Commit time, Unix seconds.
    pub time: u64,
    pub subject: String,
    #[serde(default)]
    pub body: String,
}

/// A file the incoming commits change; binary files count 0 lines.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    pub added: u64,
    pub removed: u64,
}

fn is_false(b: &bool) -> bool {
    !b
}
