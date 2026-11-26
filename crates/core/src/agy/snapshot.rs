//! A favorite package keeps an agy conversation after agy cleans it up (plan
//! `2026-11-24-agy-integration`, `conversation-search.md` §4): the row's metadata, the conversation's
//! log as the readers read it (`transcript_full.jsonl`, else `transcript.jsonl`; the log also has
//! the `PLANNER_RESPONSE` records P3's usage is read from), and the media files the log names.
//! The package is staged and published at once (`favorites::publish`), so discovery never sees half
//! of one; a migration moves it whole (`favorites::move_package`). Layout:
//! `<favorites>/agy/<conversation id>/{manifest.json, transcript_full.jsonl, media/...}`.

use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::{AgyDir, transcript::{Line, complete_lines}};
use crate::{
    favorites::{Trash, copy_file, copy_verbatim, generation, package_owner, path_exists, publish, trash_paths, validate_component},
    model::{Origin, Provider, SessionId, SessionSummary, SnapshotRef},
};

const VERSION: u32 = 1;
const MANIFEST: &str = "manifest.json";
const MEDIA: &str = "media";
/// The names a conversation's log goes by (`AgyDir::locate_transcript`).
const LOG_NAMES: [&str; 2] = ["transcript_full.jsonl", "transcript.jsonl"];

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Manifest {
    version: u32,
    pub generation: String,
    /// The row as the index had it when it was saved, without where its files were.
    pub summary: SessionSummary,
    /// The log's name, in the package as in agy's `logs/` directory.
    pub log: String,
    /// The media files kept in `media/`.
    #[serde(default)]
    pub media: Vec<String>,
    /// The media files the log names that were not kept, and why.
    #[serde(default)]
    pub media_missing: Vec<MissingMedia>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MissingMedia {
    pub uri: String,
    pub why: String,
}

impl Manifest {
    /// The favorite's row: the saved metadata, read from the package's own log (`Locator::agy_log`).
    /// What only the original can tell (whether agy can resume it) is the scan's to set.
    pub(crate) fn into_row(self, package: PathBuf) -> SessionSummary {
        let mut row = self.summary;
        let log = package.join(&self.log);
        let agy = row.agy.get_or_insert_with(Default::default);
        agy.snapshot = Some(SnapshotRef { path: package, generation: self.generation });
        agy.transcript_path = Some(log.clone());
        row.file_path = Some(log);
        row.favorite = true;
        row.origin = Origin::Transcript;
        row.transcript_missing = false;
        row
    }
}

fn package(root: &Path, id: &SessionId) -> Result<PathBuf> {
    ensure!(id.provider() == Provider::Agy, "not an Antigravity conversation");
    validate_component(id.native())?;
    ensure!(!id.native().starts_with('.'), "invalid Antigravity conversation id");
    Ok(root.join("agy").join(id.native()))
}

/// Save conversation `row` (a row of the index) as a favorite under `root`, from its log in `dir`
/// as it is now. Nothing is left behind when it fails.
pub fn save(root: &Path, dir: &AgyDir, row: &SessionSummary) -> Result<()> {
    let target = package(root, &row.id)?;
    ensure!(!row.favorite && !path_exists(&target)?, "already a favorite");
    let log = dir.locate_transcript(row.id.native()).context("Antigravity has no transcript log of this conversation to save")?;
    let generation = generation()?;
    let staging = root.join("agy/.staging").join(&generation);
    fs::create_dir_all(staging.parent().unwrap())?;
    fs::create_dir(&staging)?;
    let result = stage(&staging, &log, row, generation).and_then(|()| publish(&staging, &target, package_owner(Provider::Agy)));
    if result.is_err() {
        fs::remove_dir_all(&staging).context("clean up failed Antigravity favorite staging")?;
    }
    result
}

fn stage(staging: &Path, log: &Path, row: &SessionSummary, generation: String) -> Result<()> {
    let name = log.file_name().and_then(|n| n.to_str()).filter(|n| LOG_NAMES.contains(n)).context("not an Antigravity transcript log")?.to_string();
    let copy = staging.join(&name);
    copy_file(log, &copy).with_context(|| format!("copy Antigravity transcript log {}", log.display()))?;
    File::open(&copy)?.sync_all()?;
    let (media, media_missing) = copy_media(staging, &copy, log, row.id.native())?;
    let manifest = Manifest { version: VERSION, generation, summary: metadata(row), log: name, media, media_missing };
    write_json(&staging.join(MANIFEST), &manifest)
}

fn metadata(row: &SessionSummary) -> SessionSummary {
    let mut row = row.clone();
    row.file_path = None;
    if let Some(agy) = &mut row.agy {
        agy.transcript_path = None;
        agy.snapshot = None;
    }
    row
}

/// Keep the media files the saved log names that are in the conversation's own `logs/media/`
/// (regular files only: a link could lead anywhere); say why of the others.
fn copy_media(staging: &Path, copy: &Path, log: &Path, id: &str) -> Result<(Vec<String>, Vec<MissingMedia>)> {
    let bytes = fs::read(copy)?;
    let uris: BTreeSet<String> = complete_lines(&bytes).0.into_iter()
        .filter_map(|(_, line)| Line::parse(line))
        .flat_map(|line| line.media.into_iter().filter_map(|m| m.uri))
        .collect();
    let own = format!("/brain/{id}/.system_generated/logs/{MEDIA}/");
    let from_dir = log.with_file_name(MEDIA);
    let (mut kept, mut missing) = (Vec::new(), Vec::new());
    for uri in uris {
        let name = uri.rsplit_once(&own).map(|(_, name)| name).filter(|name| validate_component(name).is_ok() && !name.starts_with('.'));
        let Some(name) = name.map(str::to_string) else {
            missing.push(MissingMedia { uri, why: "not in the conversation's media folder".into() });
            continue;
        };
        let from = from_dir.join(&name);
        match from.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                fs::create_dir_all(staging.join(MEDIA))?;
                copy_verbatim(&from, &staging.join(MEDIA).join(&name)).with_context(|| format!("copy {}", from.display()))?;
                kept.push(name);
            }
            Ok(_) => missing.push(MissingMedia { uri, why: "not a regular file".into() }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => missing.push(MissingMedia { uri, why: "gone".into() }),
            Err(error) => return Err(error).with_context(|| format!("inspect {}", from.display())),
        }
    }
    Ok((kept, missing))
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut writer = BufWriter::new(File::create(path)?);
    serde_json::to_writer(&mut writer, value)?;
    writer.flush()?;
    writer.get_ref().sync_all()?;
    Ok(())
}

/// The manifest of the package at `path`, which must be conversation `id`'s.
pub(crate) fn manifest(path: &Path, id: &str) -> Result<Manifest> {
    let file = path.join(MANIFEST);
    let manifest: Manifest = serde_json::from_reader(BufReader::new(File::open(&file).with_context(|| format!("open {}", file.display()))?))
        .with_context(|| format!("read {}", file.display()))?;
    ensure!(manifest.version == VERSION, "unsupported Antigravity favorite version {}", manifest.version);
    ensure!(!id.is_empty() && manifest.summary.id == SessionId::agy(id), "Antigravity favorite identity does not match {id}");
    ensure!(LOG_NAMES.contains(&manifest.log.as_str()), "unknown Antigravity favorite log {}", manifest.log);
    Ok(manifest)
}

/// The published package of conversation `id` at `path`, as its row.
pub(crate) fn row_at(path: &Path, id: &str) -> Result<SessionSummary> {
    let manifest = manifest(path, id)?;
    check_regular_file(&path.join(&manifest.log))?;
    Ok(manifest.into_row(path.to_path_buf()))
}

/// Validate the published package at `path` for conversation `id` and return its log file path.
pub fn log_path(path: &Path, id: &str) -> Result<PathBuf> {
    let manifest = manifest(path, id)?;
    let log = path.join(&manifest.log);
    check_regular_file(&log)?;
    Ok(log)
}

/// A published agy favorite package or one of its public files, recognized by its manifest.
pub fn transcript_at(path: &Path) -> Result<Option<SessionSummary>> {
    let package = if path.is_dir() {
        path
    } else if path.is_file() && matches!(path.file_name().and_then(|n| n.to_str()), Some(MANIFEST | "transcript_full.jsonl" | "transcript.jsonl")) {
        path.parent().unwrap_or(Path::new(""))
    } else {
        return Ok(None);
    };
    let file = package.join(MANIFEST);
    if !file.is_file() {
        return Ok(None);
    }
    let bytes = fs::read(&file).with_context(|| format!("read {}", file.display()))?;
    let Ok(content) = std::str::from_utf8(&bytes) else { return Ok(None) };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(content) else {
        return Ok(None);
    };
    if map.contains_key("view") || !["summary", "log", "generation"].iter().all(|key| map.contains_key(*key)) {
        return Ok(None);
    }
    let manifest: Manifest = serde_json::from_str(content).with_context(|| format!("read {}", file.display()))?;
    ensure!(manifest.version == VERSION, "unsupported Antigravity favorite version {}", manifest.version);
    ensure!(
        manifest.summary.id.provider() == Provider::Agy && !manifest.summary.id.native().is_empty(),
        "Antigravity favorite manifest has no valid conversation identity"
    );
    ensure!(LOG_NAMES.contains(&manifest.log.as_str()), "unknown Antigravity favorite log {}", manifest.log);
    check_regular_file(&package.join(&manifest.log))?;
    Ok(Some(manifest.into_row(package.to_path_buf())))
}

/// The packages under `root`, excluding staging and entries without a manifest.
pub(crate) fn discover(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut packages = Vec::new();
    let dir = root.join("agy");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(packages),
        Err(error) => return Err(error).with_context(|| format!("read Antigravity favorites in {}", dir.display())),
    };
    for entry in entries {
        let entry = entry?;
        let Some(id) = entry.file_name().into_string().ok().filter(|id| !id.starts_with('.') && validate_component(id).is_ok()) else { continue };
        if entry.file_type()?.is_dir() && entry.path().join(MANIFEST).try_exists()? {
            packages.push((id, entry.path()));
        }
    }
    packages.sort();
    Ok(packages)
}

/// A favorites root from before agy's packages may have an unrelated ordinary file named `agy`.
pub(crate) fn discover_legacy_compatible(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    if root.join("agy").symlink_metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Ok(Vec::new());
    }
    discover(root)
}

/// Only a complete package of this conversation is safe to keep instead of migrating `source`:
/// its manifest, its log, and every media file the source keeps when it is the same copy.
pub(crate) fn validate_duplicate(source: &Path, target: &Path, id: &str) -> Result<()> {
    ensure!(target.symlink_metadata()?.is_dir(), "not a package directory: {}", target.display());
    check_regular_file(&target.join(MANIFEST))?;
    let kept = manifest(target, id)?;
    check_regular_file(&target.join(&kept.log))?;
    let original = manifest(source, id)?;
    let media = match kept.generation == original.generation {
        true => original.media,
        false => kept.media,
    };
    for name in media {
        validate_component(&name)?;
        check_regular_file(&target.join(MEDIA).join(name))?;
    }
    Ok(())
}

fn check_regular_file(path: &Path) -> Result<()> {
    let metadata = path.symlink_metadata().with_context(|| format!("inspect {}", path.display()))?;
    ensure!(metadata.is_file(), "not a regular file: {}", path.display());
    Ok(())
}

/// Does agy still have the log the favorite `snapshot` of conversation `id` was saved from? Its
/// `transcript.jsonl` alone is no copy of a saved `transcript_full.jsonl`; an unreadable package
/// asks for confirmation too.
pub fn original_exists(dir: &AgyDir, snapshot: &SnapshotRef, id: &SessionId) -> bool {
    let Ok(manifest) = manifest(&snapshot.path, id.native()) else { return false };
    let Some(log) = dir.locate_transcript(id.native()) else { return false };
    log.file_name().is_some_and(|name| name == manifest.log.as_str())
}

/// Move the favorite of conversation `id` to the trash.
pub fn remove(root: &Path, id: &SessionId, trash: &Trash) -> Result<()> {
    remove_package(root, id, None, trash)
}

/// Move the favorite of conversation `id` to the trash, if it is still the copy `generation`.
pub fn remove_generation(root: &Path, id: &SessionId, generation: &str, trash: &Trash) -> Result<()> {
    remove_package(root, id, Some(generation), trash)
}

fn remove_package(root: &Path, id: &SessionId, generation: Option<&str>, trash: &Trash) -> Result<()> {
    let path = package(root, id)?;
    let manifest = manifest(&path, id.native()).context("not an Antigravity favorite")?;
    ensure!(generation.is_none_or(|generation| generation == manifest.generation), "the Antigravity favorite has been replaced");
    trash_paths(id.row_key(), vec![path], trash)
}
