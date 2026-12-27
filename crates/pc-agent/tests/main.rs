//! The integration tests as one binary: one link instead of one per file.
//! Every file here needs its `mod` line (scripts/check.sh checks it).

mod common;

mod agent;
mod command;
mod expert_profiles;
mod hardware;
mod jsonschema;
mod load_lines;
mod managed_values;
mod model_configs;
mod model_download;
mod model_files;
mod presets;
mod relay;
mod run_config_repair;
mod saved_conversations;
mod strata;
mod strata_catalog;
mod strata_models;
mod strata_output;
mod strata_process;
mod strata_switch;
mod strata_terminal;
mod strata_uncatalogued;
mod tune;
mod update;
