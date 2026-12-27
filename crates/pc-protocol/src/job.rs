//! Strata jobs: `POST /strata/jobs`, `GET /strata/job` and
//! `POST /strata/job/cancel`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::TuneSpeed;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrataJobKind {
    Install,
    AddModel,
    Activate,
    Delete,
    Update,
    Benchmark,
    SetKey,
    SetSpeedProjection,
    SetContext,
    /// Turns a model's picture reading on or off, with one setup run.
    SetPictures,
    CompareModels,
    /// From the old Strata folder to the Strata Terminal, with the active
    /// model.
    SwitchToTerminal,
    /// Deletes the old Strata folder once the Terminal's Strata has served.
    RemoveOldStrataFolder,
    /// Strata's auto-tuner for one model.
    Tune,
    /// Makes a preset the one Strata starts the model with.
    ApplyPreset,
    /// Back to the preset that was active before (or the standard settings).
    UndoPreset,
    /// Replaces a model's engine options set by hand (`user_args`).
    SetUserArgs,
    /// Replaces a model's engine options set by hand and its engine
    /// environment (`env`) together, with one restart.
    SetEngineSettings,
    /// Switches a model's active preset off: back to the standard settings,
    /// the preset stays saved.
    PresetOff,
    /// Turns relay mode on or off, with one restart of Strata once it is
    /// idle.
    SetRelay,
    /// Sets up again the models whose run config points into a Strata
    /// folder an update deleted; the PC service starts it by itself.
    RepairRunConfigs,
    /// Makes a profile a model's active expert profile, starts or ends its
    /// learning.
    ExpertProfile,
    /// Deletes a learned expert profile.
    DeleteExpertProfile,
    /// Holds learning for a benchmark, or lifts the hold.
    HoldLearning,
    /// Turns *Keep conversations across restarts* on or off and sets the
    /// cleanup choice, with one restart of Strata once it is idle when the
    /// active model's options change.
    SetConversationCache,
}

impl StrataJobKind {
    pub const ALL: [Self; 25] = [
        Self::Install,
        Self::AddModel,
        Self::Activate,
        Self::Delete,
        Self::Update,
        Self::Benchmark,
        Self::SetKey,
        Self::SetSpeedProjection,
        Self::SetContext,
        Self::SetPictures,
        Self::CompareModels,
        Self::SwitchToTerminal,
        Self::RemoveOldStrataFolder,
        Self::Tune,
        Self::ApplyPreset,
        Self::UndoPreset,
        Self::SetUserArgs,
        Self::SetEngineSettings,
        Self::PresetOff,
        Self::SetRelay,
        Self::RepairRunConfigs,
        Self::ExpertProfile,
        Self::DeleteExpertProfile,
        Self::HoldLearning,
        Self::SetConversationCache,
    ];
}

/// How long the tuner looks: *Quick* (about 20 min) or *Thorough* (up to
/// 2 h).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TuneMode {
    #[default]
    Quick,
    Thorough,
}

/// What the tuner judges speed by: *Coding* counts long prompts as well,
/// *Chat* only the answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TuneUse {
    #[default]
    Coding,
    Chat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrataJobState {
    Running,
    Done,
    Failed,
    Cancelled,
    /// The PC or its service restarted while it ran.
    Interrupted,
}

/// A job on the PC. Never holds a key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StrataJob {
    /// Counts up per job on the PC; missing from older services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    pub kind: StrataJobKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub state: StrataJobState,
    /// Setup's step, e.g. "4/7: Downloading the model".
    #[serde(default)]
    pub step: Option<String>,
    #[serde(default)]
    pub percent: Option<u8>,
    #[serde(default)]
    pub done_bytes: Option<u64>,
    #[serde(default)]
    pub total_bytes: Option<u64>,
    #[serde(default)]
    pub bytes_per_sec: Option<u64>,
    #[serde(default)]
    pub eta_secs: Option<u64>,
    /// The last lines of output.
    #[serde(default)]
    pub lines: Vec<String>,
    /// A running tune's measurements so far, in the tuner's order; the
    /// model's own settings first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub speeds: Vec<TuneSpeed>,
    #[serde(default)]
    pub error: Option<String>,
    /// What came out, e.g. a benchmark's tokens per second.
    #[serde(default)]
    pub result: Option<String>,
    /// Unix seconds; 0 from older services.
    #[serde(default)]
    pub started: u64,
    #[serde(default)]
    pub ended: Option<u64>,
}

/// `POST /strata/jobs`. The PC service refuses fields it does not know, so an
/// optional field stays out when unset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum StrataJobRequest {
    /// Puts Strata on the PC. `family`, `size` and `context` come together
    /// or not at all: an older proxy sends a model to install with Strata,
    /// a newer one none, and the first model comes with `AddModel`.
    Install {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        family: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<u32>,
        api_key: String,
        /// Strata's experimental speed projection; only for families whose
        /// catalog entry offers it.
        #[serde(default, skip_serializing_if = "is_false")]
        experimental_speed_projection: bool,
        /// Whether setup sets up picture reading for this model.
        #[serde(default, skip_serializing_if = "is_false")]
        pictures: bool,
    },
    AddModel {
        family: String,
        size: String,
        context: u32,
        /// The key the proxy uses; without it the PC service's own.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        api_key: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        experimental_speed_projection: bool,
        #[serde(default, skip_serializing_if = "is_false")]
        pictures: bool,
    },
    Activate {
        model: String,
    },
    Delete {
        model: String,
    },
    Update,
    Benchmark,
    SetKey {
        api_key: String,
    },
    SetSpeedProjection {
        model: String,
        on: bool,
    },
    SetContext {
        model: String,
        context: u32,
    },
    /// Turns picture reading for `model` on or off.
    SetPictures {
        model: String,
        on: bool,
    },
    CompareModels,
    SwitchToTerminal,
    RemoveOldStrataFolder,
    /// Runs Strata's auto-tuner for `model` for speed; its result is saved
    /// as a preset but not applied.
    Tune {
        model: String,
        mode: TuneMode,
        #[serde(rename = "use")]
        usage: TuneUse,
    },
    /// `preset`: a preset of `model`, by its id.
    ApplyPreset {
        model: String,
        preset: String,
    },
    /// Undoes `preset`, the model's active preset.
    UndoPreset {
        model: String,
        preset: String,
    },
    /// `user_args` replace the model's engine options set by hand; empty
    /// removes them. Paths may come cut as `GET /strata` shows them.
    SetUserArgs {
        model: String,
        user_args: Vec<String>,
    },
    /// Replaces the model's engine environment (`env`, empty removes it)
    /// and, when given, its engine options set by hand as `SetUserArgs`
    /// does. Paths may come cut as `GET /strata` shows them.
    SetEngineSettings {
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user_args: Option<Vec<String>>,
        env: BTreeMap<String, String>,
    },
    /// Switches the active preset of `model` off (`strata presets off`).
    PresetOff {
        model: String,
    },
    /// Relay mode on or off: the Strata Terminal's Strata listens on the PC
    /// only and the proxy reaches it through `/relay`, or the other way.
    SetRelay {
        on: bool,
    },
    /// Sets up again every model whose run config points into a Strata
    /// folder that is gone, as the PC service does by itself at its start.
    RepairRunConfigs,
    /// Makes `profile` the active expert profile of `model` (`None`: the one
    /// Strata ships). `learn` starts learning into it (a name without a file
    /// starts from the shipped one) or, `false` for the learning profile,
    /// ends learning and keeps it active.
    ExpertProfile {
        model: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<String>,
        #[serde(default, skip_serializing_if = "is_false")]
        learn: bool,
    },
    /// Deletes a learned expert profile of `model`.
    DeleteExpertProfile {
        model: String,
        profile: String,
    },
    /// Holds learning for every model (Strata runs without saving), or lifts
    /// the hold.
    HoldLearning {
        on: bool,
    },
    /// *Keep conversations across restarts* (`keep`) and the hours after
    /// which saved conversations not used go (0: never; 72 when missing).
    SetConversationCache {
        keep: bool,
        #[serde(default = "crate::strata::default_conversation_cleanup")]
        delete_after_hours: u32,
    },
}

impl StrataJobRequest {
    pub fn kind(&self) -> StrataJobKind {
        match self {
            Self::Install { .. } => StrataJobKind::Install,
            Self::AddModel { .. } => StrataJobKind::AddModel,
            Self::Activate { .. } => StrataJobKind::Activate,
            Self::Delete { .. } => StrataJobKind::Delete,
            Self::Update => StrataJobKind::Update,
            Self::Benchmark => StrataJobKind::Benchmark,
            Self::SetKey { .. } => StrataJobKind::SetKey,
            Self::SetSpeedProjection { .. } => StrataJobKind::SetSpeedProjection,
            Self::SetContext { .. } => StrataJobKind::SetContext,
            Self::SetPictures { .. } => StrataJobKind::SetPictures,
            Self::CompareModels => StrataJobKind::CompareModels,
            Self::SwitchToTerminal => StrataJobKind::SwitchToTerminal,
            Self::RemoveOldStrataFolder => StrataJobKind::RemoveOldStrataFolder,
            Self::Tune { .. } => StrataJobKind::Tune,
            Self::ApplyPreset { .. } => StrataJobKind::ApplyPreset,
            Self::UndoPreset { .. } => StrataJobKind::UndoPreset,
            Self::SetUserArgs { .. } => StrataJobKind::SetUserArgs,
            Self::SetEngineSettings { .. } => StrataJobKind::SetEngineSettings,
            Self::PresetOff { .. } => StrataJobKind::PresetOff,
            Self::SetRelay { .. } => StrataJobKind::SetRelay,
            Self::RepairRunConfigs => StrataJobKind::RepairRunConfigs,
            Self::ExpertProfile { .. } => StrataJobKind::ExpertProfile,
            Self::DeleteExpertProfile { .. } => StrataJobKind::DeleteExpertProfile,
            Self::HoldLearning { .. } => StrataJobKind::HoldLearning,
            Self::SetConversationCache { .. } => StrataJobKind::SetConversationCache,
        }
    }
}

fn is_false(b: &bool) -> bool {
    !b
}

/// A name `set_engine_settings` takes for the engine environment: letters,
/// digits and `_`, not starting with a digit.
pub fn is_env_name(name: &str) -> bool {
    name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name.chars().next().is_some_and(|c| !c.is_ascii_digit())
}
