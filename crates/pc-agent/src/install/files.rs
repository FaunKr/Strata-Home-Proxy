//! The files a model uses, from its run config, counted the way Strata's
//! own Models panel counts them (`used_files`, `disk_usage` and
//! `removal_plan` in Strata's `tools/strata_mcp.py`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{ConfigFields, USER_KEY, same_spelling};

/// Run config entries besides `args` that name a file of the model: the
/// tokenizer folder and the sidecars Strata turns into engine flags at the
/// start (`qwen4_family.MTP_CONFIG_KEY`, `LOOP_CONFIG_KEY`,
/// `ling32_family.MTP_CONFIG_KEY`).
const FILE_KEYS: [&str; 4] = ["tokenizer", "qwen4_mtp", "qwen4_loop", "ling32_mtp"];

/// The files a model uses, each once: its path as [`same_spelling`] gives
/// it, with the path as named and its bytes.
pub(super) type Files = BTreeMap<PathBuf, (PathBuf, u64)>;

/// The paths a run config names: every absolute path among `args` and
/// `user_args`, the picture reader's `vision.mmproj` and [`FILE_KEYS`].
/// Never `exe`, `cwd` or `log`.
pub(super) fn named(fields: &ConfigFields) -> Vec<PathBuf> {
    let strings = |key: &str| {
        fields
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect::<Vec<_>>()
    };
    let mut named: Vec<String> = strings("args");
    named.extend(strings(USER_KEY));
    named.extend(
        fields
            .get("vision")
            .and_then(|v| v.get("mmproj"))
            .and_then(Value::as_str)
            .map(String::from),
    );
    named.extend(
        FILE_KEYS
            .iter()
            .filter_map(|key| fields.get(*key).and_then(Value::as_str).map(String::from)),
    );
    named
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .collect()
}

/// Strata's own program files: folders no model's file lies in. A data
/// folder inside one (an old Strata folder with the data folder in it)
/// is not part of them.
pub(super) struct Programs {
    folders: Vec<PathBuf>,
    data: PathBuf,
}

impl Programs {
    pub(super) fn new(folders: &[PathBuf], data: &Path) -> Self {
        Self {
            folders: folders.iter().map(|f| same_spelling(f)).collect(),
            data: same_spelling(data),
        }
    }

    fn holds(&self, spelled: &Path) -> bool {
        self.folders.iter().any(|f| {
            spelled.starts_with(f) && !(self.data.starts_with(f) && spelled.starts_with(&self.data))
        })
    }
}

/// The files of `paths` that exist, a folder with every file inside it;
/// Strata's program files left out.
pub(super) fn collect(paths: impl IntoIterator<Item = PathBuf>, programs: &Programs) -> Files {
    let mut files = Files::new();
    for path in paths {
        let spelled = same_spelling(&path);
        if !programs.holds(&spelled) {
            add(&mut files, &path, spelled);
        }
    }
    files
}

fn add(files: &mut Files, path: &Path, spelled: PathBuf) {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return;
    };
    if meta.is_dir() {
        for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let inner = if cfg!(windows) {
                PathBuf::from(name.to_string_lossy().to_lowercase())
            } else {
                PathBuf::from(&name)
            };
            add(files, &entry.path(), spelled.join(inner));
        }
    } else if meta.is_file() {
        files.insert(spelled, (path.to_path_buf(), meta.len()));
    }
}

/// The files of `own` that deleting its model frees: inside the data
/// folder, and used by none of `others`.
pub(super) fn removable<'a>(
    own: &'a Files,
    others: &[&Files],
    data: &Path,
) -> impl Iterator<Item = &'a (PathBuf, u64)> {
    let data = same_spelling(data);
    own.iter()
        .filter(move |(key, _)| {
            key.starts_with(&data) && !others.iter().any(|other| other.contains_key(*key))
        })
        .map(|(_, file)| file)
}

/// Deletes the folders inside `dir` that hold no file, and `dir` itself
/// when it ends up empty.
pub(super) fn remove_empty(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            remove_empty(&entry.path());
        }
    }
    // Fails while a file is left, which is what keeps it.
    let _ = std::fs::remove_dir(dir);
}
