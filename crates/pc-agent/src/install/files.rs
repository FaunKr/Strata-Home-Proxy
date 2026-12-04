//! The files a model uses, from its run config, counted the way Strata's
//! own Models panel counts them (`used_files`, `disk_usage` and
//! `removal_plan` in Strata's `tools/strata_mcp.py`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{ConfigFields, same_spelling};

/// The flags of `args` whose value is a model's file or folder: Strata's
/// own lists (`FILE_FLAGS`, `DIR_FLAGS` of `strata_mcp.py`) and `--model`,
/// the `.strata` file of the `strata-q4-lite` engine
/// (`qwen4_family.STRATA_BUILD_FLAGS`). A flag's value that is another flag
/// (Hy4-Flash's `--mtp` is a switch) names nothing.
const FILE_FLAGS: [&str; 7] = [
    "--model",
    "--native",
    "--ple-gguf",
    "--embd-gguf",
    "--native-dense-gguf",
    "--pack",
    "--mtp",
];

/// Run config entries besides `args` that name a file of the model: the
/// tokenizer folder and the sidecars Strata turns into engine flags at the
/// start (`qwen4_family.MTP_CONFIG_KEY`, `LOOP_CONFIG_KEY`,
/// `ling32_family.MTP_CONFIG_KEY`).
const FILE_KEYS: [&str; 4] = ["tokenizer", "qwen4_mtp", "qwen4_loop", "ling32_mtp"];

/// The files a model uses, each once: its path as [`same_spelling`] gives
/// it, with the path as named and its bytes.
pub(super) type Files = BTreeMap<PathBuf, (PathBuf, u64)>;

/// The paths a run config names: the value of each of [`FILE_FLAGS`] in
/// `args`, every other `.gguf` or `.strata` file there with all parts of a
/// GGUF in parts (the config names the first), the picture reader's
/// `vision.mmproj` and [`FILE_KEYS`]; absolute paths only. Never `exe`,
/// `cwd` or `log`.
pub(super) fn named(fields: &ConfigFields) -> Vec<PathBuf> {
    let args: Vec<&str> = fields
        .get("args")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut named: Vec<&str> = args
        .windows(2)
        .filter(|pair| FILE_FLAGS.contains(&pair[0]) && !pair[1].starts_with("--"))
        .map(|pair| pair[1])
        .collect();
    named.extend(args.iter().filter(|a| {
        let a = a.to_lowercase();
        a.ends_with(".gguf") || a.ends_with(".strata")
    }));
    named.extend(
        fields
            .get("vision")
            .and_then(|v| v.get("mmproj"))
            .and_then(Value::as_str),
    );
    named.extend(
        FILE_KEYS
            .iter()
            .filter_map(|key| fields.get(*key).and_then(Value::as_str)),
    );
    named
        .into_iter()
        .flat_map(with_parts)
        .filter(|p| p.is_absolute())
        .collect()
}

/// A path, and for the first part of a GGUF in parts
/// (`name-00001-of-00004.gguf`) every part (`SHARD_NAME` and `with_shards`
/// in `strata_mcp.py`).
fn with_parts(path: &str) -> Vec<PathBuf> {
    let parts = path
        .strip_suffix(".gguf")
        .and_then(|stem| {
            let (rest, total) = stem.rsplit_once("-of-")?;
            let (base, _) = rest.rsplit_once('-')?;
            let five = |s: &str| s.len() == 5 && s.bytes().all(|b| b.is_ascii_digit());
            (five(total) && five(&rest[base.len() + 1..])).then_some((base, total))
        })
        .map(|(base, total)| {
            let n: u32 = total.parse().unwrap_or(0);
            (1..=n)
                .map(|i| PathBuf::from(format!("{base}-{i:05}-of-{total}.gguf")))
                .collect::<Vec<_>>()
        });
    parts.unwrap_or_else(|| vec![PathBuf::from(path)])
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_part_of_a_gguf_in_parts_names_every_part() {
        assert_eq!(
            with_parts("C:/m/Model-IQ3_S-00001-of-00003.gguf"),
            [
                "C:/m/Model-IQ3_S-00001-of-00003.gguf",
                "C:/m/Model-IQ3_S-00002-of-00003.gguf",
                "C:/m/Model-IQ3_S-00003-of-00003.gguf"
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn a_gguf_in_one_part_names_itself() {
        assert_eq!(
            with_parts("C:/m/Gyro-S.gguf"),
            [PathBuf::from("C:/m/Gyro-S.gguf")]
        );
    }
}
