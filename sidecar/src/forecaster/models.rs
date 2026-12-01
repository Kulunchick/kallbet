//! The models directory the retrain job (#71) publishes into, and the choice
//! of the model a live bot uses.
//!
//! Layout: `<dir>/<name>/<version>/<name>.json` (+ `<name>.txt` for
//! LightGBM), one directory per published model. The job writes a version
//! under a dot-name and renames it into place once every file is synced, so
//! a version directory is complete or absent; names starting with `.` are
//! never read. Versions sort by name, oldest first (the job names them
//! `<created_at %Y%m%dT%H%M%SZ>-<data digest prefix>`). A flat
//! `<dir>/<name>.json`, as the #65 exporter wrote it (the committed fixture),
//! is the oldest candidate.
//!
//! [`load_newest`] takes the newest version that loads and names every newer
//! one that did not, so a corrupt or mismatched new model never replaces a
//! good one. [`fingerprint`] changes whenever a candidate appears, goes or
//! changes, which is how a running sidecar notices a publish.
use super::{Forecaster, LoadError, LoadProblem};
use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// The metadata files that may hold a model of `name`, newest first.
pub fn candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    let mut versions: Vec<(String, PathBuf)> = fs::read_dir(dir.join(name))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|entry| {
            let version = entry.file_name().into_string().ok()?;
            (!version.starts_with('.')).then(|| (version, entry.path()))
        })
        .collect();
    versions.sort();
    let mut out: Vec<PathBuf> = versions
        .into_iter()
        .rev()
        .map(|(_, path)| path.join(format!("{name}.json")))
        .collect();
    let flat = dir.join(format!("{name}.json"));
    if flat.is_file() {
        out.push(flat);
    }
    out
}

/// A model chosen from the directory, and every newer candidate that was
/// passed over, with why.
pub struct Loaded {
    pub model: Result<Forecaster, LoadError>,
    pub rejected: Vec<LoadError>,
}

/// The newest candidate of `name` that loads. With none that loads, the
/// error is the newest candidate's (or "no model file").
pub fn load_newest(dir: &Path, name: &str) -> Loaded {
    let mut rejected = vec![];
    for path in candidates(dir, name) {
        match Forecaster::load(&path) {
            Ok(model) => {
                return Loaded {
                    model: Ok(model),
                    rejected,
                };
            }
            Err(e) => rejected.push(e),
        }
    }
    let model = if rejected.is_empty() {
        Err(LoadError {
            problem: LoadProblem::NoModelFile,
            message: format!(
                "forecaster ({}): no model file for {name}",
                dir.display()
            ),
        })
    } else {
        Err(rejected.remove(0))
    };
    Loaded { model, rejected }
}

/// Changes when a candidate of any of `names` appears, disappears or is
/// rewritten (path, size and modification time of every file of every
/// candidate).
pub fn fingerprint(dir: &Path, names: &[&str]) -> String {
    let mut parts = vec![];
    for name in names {
        for meta in candidates(dir, name) {
            let files: Vec<PathBuf> = match meta.parent() {
                Some(version) if version != dir => fs::read_dir(version)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .collect(),
                _ => vec![meta.clone(), meta.with_extension("txt")],
            };
            for file in files {
                let stamp = fs::metadata(&file).ok().map(|m| {
                    let modified = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_nanos());
                    (m.len(), modified)
                });
                parts.push(format!("{}:{stamp:?}", file.display()));
            }
        }
    }
    parts.sort();
    parts.join("\n")
}
