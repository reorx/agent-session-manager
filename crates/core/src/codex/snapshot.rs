//! A favorite package owns a thread's materialized view, metadata and any available rollout.
//! Only atomically published packages are discovered. The history rows keep their identities
//! and raw item JSON so the live reader's item and turn rules also apply to the copy.
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs::{self, File},
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::{CodexDir, conversation::open_history, history::{HistoryDb, ItemFilter, ThreadRead}, items::related_threads, paths::RolloutFiles};
use crate::{
    favorites::{Trash, copy_tree_with, trash_paths, validate_component},
    model::{HistoryView, Provider, RolloutForm, SessionId, SessionSummary, SnapshotRef, Unreadable},
};

const VERSION: u32 = 1;
const MANIFEST: &str = "manifest.json";
const CONVERSATION: &str = "conversation.json";
static SERIAL: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Manifest {
    version: u32,
    pub generation: String,
    pub summary: SessionSummary,
    pub view: HistoryView,
    rollout: Option<RolloutForm>,
    children: Vec<String>,
}

impl Manifest {
    pub(crate) fn into_row(self, path: PathBuf) -> SessionSummary {
        let mut row = self.summary;
        let thread = row.codex.get_or_insert_with(Default::default);
        thread.snapshot = Some(SnapshotRef { path, generation: self.generation });
        thread.history_prefix = self.view.prefix;
        thread.history_gap = self.view.gap;
        row.favorite = true;
        row.origin = crate::model::Origin::Transcript;
        row.transcript_missing = false;
        row
    }
}

fn package(root: &Path, id: &SessionId) -> Result<PathBuf> {
    ensure!(id.provider() == Provider::Codex, "not a Codex thread");
    validate_component(id.native())?;
    ensure!(!id.native().starts_with('.'), "invalid Codex thread id");
    Ok(root.join("codex").join(id.native()))
}

/// Save the thread seen by the locator and the children it refers to. `sessions` supplies the
/// indexed metadata and relationship facts for those child threads.
pub fn save(root: &Path, dir: &CodexDir, row: &SessionSummary, sessions: &[SessionSummary]) -> Result<()> {
    let target = package(root, &row.id)?;
    ensure!(!row.favorite && !path_exists(&target)?, "already a favorite");
    let view = row.history_view().context("no Codex conversation to save")?;
    let history = open_history(dir)?;
    let generation = generation()?;
    let staging = root.join("codex/.staging").join(&generation);
    fs::create_dir_all(staging.parent().unwrap())?;
    fs::create_dir(&staging)?;
    let result = stage(&staging, dir, &history, row, view, sessions, generation)
        .and_then(|()| publish(&staging, &target));
    if result.is_err() {
        fs::remove_dir_all(&staging).context("clean up failed Codex favorite staging")?;
    }
    result
}

fn stage(staging: &Path, dir: &CodexDir, history: &HistoryDb, row: &SessionSummary, mut view: HistoryView, sessions: &[SessionSummary], generation: String) -> Result<()> {
    let read = history.read_view(&view, ItemFilter::default(), true)?.context("Codex's history no longer has this thread")?;
    let files = RolloutFiles::find(dir);
    let rollout = copy_rollout(staging, &files, row)?;
    let children = save_children(staging, &files, history, &view, &read, sessions, &generation)?;
    view.gap = read.gap.clone();
    write_json(&staging.join(CONVERSATION), &read)?;
    let manifest = Manifest { version: VERSION, generation, summary: metadata(row), view, rollout, children };
    write_json(&staging.join(MANIFEST), &manifest)
}

fn metadata(row: &SessionSummary) -> SessionSummary {
    let mut row = row.clone();
    row.file_path = None;
    if let Some(thread) = &mut row.codex {
        thread.rollout = None;
        thread.snapshot = None;
    }
    row
}

fn copy_rollout(to: &Path, files: &RolloutFiles, row: &SessionSummary) -> Result<Option<RolloutForm>> {
    let recorded = row.locator().original_file();
    let found = files.locate(row.id.native(), recorded);
    ensure!(recorded.is_none() || found.is_some(), "Codex rollout moved or disappeared before saving {}", row.id.native());
    let Some((from, form)) = found else { return Ok(None) };
    let to = to.join(rollout_name(form));
    fs::copy(&from, &to).with_context(|| format!("copy Codex rollout {}", from.display()))?;
    File::open(to)?.sync_all()?;
    Ok(Some(form))
}

fn rollout_name(form: RolloutForm) -> &'static str {
    match form {
        RolloutForm::Plain => "rollout.jsonl",
        RolloutForm::Compressed => "rollout.jsonl.zst",
    }
}

fn child_ids(read: &ThreadRead, sessions: &[SessionSummary]) -> BTreeSet<String> {
    let identities: HashSet<_> = read.parts.iter().map(|part| part.thread.as_str()).collect();
    let own = &read.own().thread;
    let mut result: BTreeSet<_> = sessions.iter()
        .filter(|s| s.codex.as_ref().and_then(|t| t.parent_id.as_ref()) == Some(own))
        .map(|s| s.id.native().to_string()).collect();
    result.extend(read.parts.iter().flat_map(|part| &part.items).flat_map(related_threads));
    result.retain(|id| !identities.contains(id.as_str()));
    result
}

fn save_children(staging: &Path, files: &RolloutFiles, history: &HistoryDb, view: &HistoryView, read: &ThreadRead, sessions: &[SessionSummary], generation: &str) -> Result<Vec<String>> {
    let by_id: HashMap<_, _> = sessions.iter().filter(|s| s.id.provider() == Provider::Codex).map(|s| (s.id.native(), s)).collect();
    let mut seen: HashSet<_> = view.prefix.iter().map(|part| part.thread.clone()).collect();
    seen.insert(view.thread.clone());
    let mut pending = child_ids(read, sessions);
    let children_dir = staging.join("children");
    let mut saved = BTreeSet::new();
    while let Some(id) = pending.pop_first() {
        if seen.contains(&id) || validate_component(&id).is_err() || id.starts_with('.') {
            continue;
        }
        let fallback = SessionSummary::codex(&id, None, Default::default());
        let row = by_id.get(id.as_str()).copied().unwrap_or(&fallback);
        let mut view = row.history_view().unwrap_or_else(|| HistoryView { thread: id.clone(), ..Default::default() });
        view.snapshot = None;
        let read = history.read_view(&view, ItemFilter::default(), true)?;
        let target = children_dir.join(&id);
        if read.is_none() {
            if let Some(snapshot) = row.locator().snapshot() {
                let manifest = manifest(&snapshot.path, &id)?;
                ensure!(manifest.generation == snapshot.generation, "the Codex favorite has been replaced");
                copy_saved_children(&children_dir, snapshot, &manifest, &mut seen, &mut saved)?;
                continue;
            }
            if files.locate(&id, row.locator().original_file()).is_none() {
                continue;
            }
        }
        fs::create_dir_all(&target)?;
        let rollout = copy_rollout(&target, files, row)?;
        let children = match read {
            Some(read) => {
                let children = child_ids(&read, sessions);
                pending.extend(children.iter().cloned());
                view.gap = read.gap.clone();
                write_json(&target.join(CONVERSATION), &read)?;
                children.into_iter().collect()
            }
            None => Vec::new(),
        };
        let manifest = Manifest { version: VERSION, generation: generation.into(), summary: metadata(row), view, rollout, children };
        write_json(&target.join(MANIFEST), &manifest)?;
        seen.insert(id.clone());
        saved.insert(id);
    }
    Ok(saved.into_iter().collect())
}

/// A standalone child favorite owns its descendants in a flat `children/` directory.
fn copy_saved_children(target: &Path, snapshot: &SnapshotRef, root: &Manifest, seen: &mut HashSet<String>, saved: &mut BTreeSet<String>) -> Result<()> {
    let id = &root.view.thread;
    copy_saved_thread(&snapshot.path, &target.join(id), root, true)?;
    seen.insert(id.clone());
    saved.insert(id.clone());
    for id in &root.children {
        let from = child_path(&snapshot.path, id)?;
        if seen.insert(id.clone()) {
            let child = manifest(&from, id)?;
            copy_saved_thread(&from, &target.join(id), &child, false)?;
            saved.insert(id.clone());
        }
    }
    Ok(())
}

fn copy_saved_thread(from: &Path, to: &Path, manifest: &Manifest, needs_body: bool) -> Result<()> {
    let has_body = check_content_files(from, manifest, needs_body)?;
    fs::create_dir_all(to)?;
    for name in [Some(MANIFEST), has_body.then_some(CONVERSATION), manifest.rollout.map(rollout_name)].into_iter().flatten() {
        copy_verbatim(&from.join(name), &to.join(name))?;
    }
    Ok(())
}

fn child_path(package: &Path, id: &str) -> Result<PathBuf> {
    validate_component(id)?;
    ensure!(!id.starts_with('.'), "invalid Codex child thread id {id}");
    Ok(package.join("children").join(id))
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut writer = BufWriter::new(File::create(path)?);
    serde_json::to_writer(&mut writer, value)?;
    writer.flush()?;
    writer.get_ref().sync_all()?;
    Ok(())
}

fn generation() -> Result<String> {
    Ok(format!("{}-{}-{}", SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(), std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)))
}

pub(crate) fn path_exists(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Move one published package, preserving the rollout byte for byte even across volumes.
pub(crate) fn move_package(from: &Path, to: &Path) -> Result<()> {
    let parent = to.parent().context("no Codex favorites directory")?;
    fs::create_dir_all(parent)?;
    match publish(from, to) {
        Ok(()) => return Ok(()),
        Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|e| e.raw_os_error() == Some(libc::EXDEV)) => {}
        Err(error) => return Err(error),
    }
    let name = format!(".migration-{}", generation()?);
    let staged = parent.join(&name);
    let result = copy_tree_with(from, &staged, copy_verbatim).and_then(|()| publish(&staged, to));
    if let Err(error) = result {
        if staged.is_dir() { fs::remove_dir_all(&staged)?; }
        return Err(error);
    }

    // Moving the old package out of discovery is atomic on its own volume. If that fails,
    // leave the old package intact and withdraw the newly published copy.
    let retired = from.with_file_name(name);
    if let Err(error) = publish(from, &retired) {
        fs::remove_dir_all(to).context("withdraw the new Codex package after migration failed")?;
        return Err(error);
    }
    let _ = fs::remove_dir_all(retired);
    Ok(())
}

fn copy_verbatim(from: &Path, to: &Path) -> Result<()> {
    fs::copy(from, to)?;
    let file = File::open(to)?;
    file.set_modified(fs::metadata(from)?.modified()?)?;
    file.sync_all()?;
    Ok(())
}

/// A complete package must never replace another entry, even when two writers race.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn publish(from: &Path, to: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from_c = CString::new(from.as_os_str().as_bytes())?;
    let to_c = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: the two path pointers refer to live, NUL-terminated strings.
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from_c.as_ptr(), to_c.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let result = unsafe { libc::renameat2(libc::AT_FDCWD, from_c.as_ptr(), libc::AT_FDCWD, to_c.as_ptr(), libc::RENAME_NOREPLACE) };
    if result != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("publish Codex favorite at {}", to.display()));
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn publish(from: &Path, to: &Path) -> Result<()> {
    ensure!(!path_exists(to)?, "favorite destination already exists");
    Ok(fs::rename(from, to)?)
}

pub(crate) fn manifest(path: &Path, id: &str) -> Result<Manifest> {
    let file = path.join(MANIFEST);
    let manifest: Manifest = serde_json::from_reader(BufReader::new(File::open(&file).with_context(|| format!("open {}", file.display()))?))?;
    validate_manifest(&manifest, id)?;
    Ok(manifest)
}

fn validate_manifest(manifest: &Manifest, id: &str) -> Result<()> {
    ensure!(manifest.version == VERSION, "unsupported Codex favorite version {}", manifest.version);
    ensure!(!id.is_empty() && manifest.summary.id == SessionId::codex(id) && manifest.view.thread == id && manifest.view.snapshot.is_none(), "Codex favorite identity does not match {id}");
    Ok(())
}

/// A published package or one of its public files, recognized by its manifest.
pub fn transcript_at(path: &Path) -> Result<Option<SessionSummary>> {
    let package = if path.is_dir() {
        path
    } else if path.is_file() && matches!(path.file_name().and_then(|n| n.to_str()), Some(MANIFEST | CONVERSATION | "rollout.jsonl" | "rollout.jsonl.zst")) {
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
    if !super::rollout::members(content).is_some_and(|m| ["summary", "view", "generation"].iter().all(|key| m.contains_key(*key))) {
        return Ok(None);
    }
    let manifest: Manifest = serde_json::from_str(content).with_context(|| format!("read {}", file.display()))?;
    validate_manifest(&manifest, &manifest.view.thread)?;
    Ok(Some(manifest.into_row(package.to_path_buf())))
}

/// Only a complete package of this identity is safe to keep instead of migrating the source.
pub(crate) fn validate_duplicate(source: &Path, target: &Path, id: &str) -> Result<()> {
    let root = validate_saved_thread(target, id, true)?;
    let original = manifest(source, id)?;
    let same_generation = root.generation == original.generation;
    ensure!(!same_generation || root.children == original.children, "same-generation Codex favorites declare different children");
    for child in root.children {
        let needs_body = same_generation && path_exists(&child_path(source, &child)?.join(CONVERSATION))?;
        validate_saved_thread(&child_path(target, &child)?, &child, needs_body)?;
    }
    Ok(())
}

fn validate_saved_thread(path: &Path, id: &str, needs_body: bool) -> Result<Manifest> {
    ensure!(path.symlink_metadata()?.is_dir(), "not a package directory: {}", path.display());
    check_regular_file(&path.join(MANIFEST))?;
    let manifest = manifest(path, id)?;
    if check_content_files(path, &manifest, needs_body)? {
        read_body(path, id)?;
    }
    Ok(manifest)
}

fn check_regular_file(path: &Path) -> Result<()> {
    let metadata = path.symlink_metadata().with_context(|| format!("inspect {}", path.display()))?;
    ensure!(metadata.is_file(), "not a regular file: {}", path.display());
    Ok(())
}

fn check_content_files(path: &Path, manifest: &Manifest, needs_body: bool) -> Result<bool> {
    let body = path.join(CONVERSATION);
    let has_body = needs_body || manifest.rollout.is_none() || path_exists(&body)?;
    if has_body {
        check_regular_file(&body)?;
    }
    if let Some(form) = manifest.rollout {
        check_regular_file(&path.join(rollout_name(form)))?;
    }
    Ok(has_body)
}

/// A legacy Claude-only favorites root may have an unrelated ordinary file named `codex`.
pub(crate) fn discover_legacy_compatible(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    if root.join("codex").symlink_metadata().is_ok_and(|metadata| metadata.is_file()) {
        return Ok(Vec::new());
    }
    discover(root)
}

/// Package directories, excluding staging and entries without a manifest.
pub(crate) fn discover(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut packages = Vec::new();
    let dir = root.join("codex");
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(packages),
        Err(error) => return Err(error).with_context(|| format!("read Codex favorites in {}", dir.display())),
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

pub(crate) fn read(view: &HistoryView) -> Result<ThreadRead> {
    let SnapshotRef { path, generation } = view.snapshot.as_ref().context("no Codex snapshot location")?;
    let manifest = manifest(path, &view.thread)?;
    ensure!(&manifest.generation == generation, "the Codex favorite has been replaced");
    read_body(path, &view.thread)
}

fn read_body(path: &Path, id: &str) -> Result<ThreadRead> {
    let file = path.join(CONVERSATION);
    let read: ThreadRead = serde_json::from_reader(BufReader::new(File::open(&file)?))
        .with_context(|| format!("read {}", file.display()))?;
    ensure!(read.parts.last().is_some_and(|part| part.thread == id), "missing the favorite's own conversation for {id}");
    Ok(read)
}

pub(crate) fn conversation_exists(view: &HistoryView) -> bool {
    view.snapshot.as_ref().is_some_and(|snapshot| snapshot.path.join(CONVERSATION).is_file())
}

pub(crate) fn unreadable(error: anyhow::Error) -> Unreadable {
    Unreadable::Snapshot(format!("{error:#}"))
}

/// Can the saved view still be read from Codex? An unavailable history database or a missing
/// part of the fork's prefix calls for confirmation before trashing the snapshot.
pub fn original_exists(dir: &CodexDir, view: &HistoryView) -> bool {
    let Ok(history) = open_history(dir) else { return false };
    history.view_parts(view, true).is_ok_and(|parts| parts.is_some_and(|parts| parts.gap == view.gap))
}

pub fn remove(root: &Path, id: &SessionId, trash: &Trash) -> Result<()> {
    remove_package(root, id, None, trash)
}

pub fn remove_generation(root: &Path, id: &SessionId, generation: &str, trash: &Trash) -> Result<()> {
    remove_package(root, id, Some(generation), trash)
}

fn remove_package(root: &Path, id: &SessionId, generation: Option<&str>, trash: &Trash) -> Result<()> {
    let path = package(root, id)?;
    let manifest = manifest(&path, id.native()).context("not a Codex favorite")?;
    ensure!(generation.is_none_or(|generation| generation == manifest.generation), "the Codex favorite has been replaced");
    trash_paths(id.row_key(), vec![path], trash)
}
