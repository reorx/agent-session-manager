//! Durable session snapshots. The main JSONL is the commit marker for discovery. Codex threads and
//! agy conversations are kept as packages (`codex::snapshot`, `agy::snapshot`) that are staged,
//! then published at once (`publish`); the helpers they share are at the end of this file.
use std::{fs::{self, File}, path::{Path, PathBuf}, io::{Read, Seek, SeekFrom}, sync::atomic::{AtomicU64, Ordering}, time::{SystemTime, UNIX_EPOCH}};
use anyhow::{Result, Context, ensure};
use crate::{claude::{paths::ClaudeDir, discover::discover_transcripts}, config::canonical_root, model::{Provider, SessionId}};

#[derive(Clone, Debug)]
pub enum Trash { System, Dir(PathBuf) }
impl Trash {
    pub fn from_env() -> Self {
        std::env::var_os("ASM_TRASH_DIR").map(|p| Self::Dir(p.into())).unwrap_or(Self::System)
    }
}
/// The favorites folder, the trash favorites go to, and whether the folder is set by
/// `ASM_FAVORITES_DIR` (`config::environment_override` when the app starts), so not to be changed.
#[derive(Clone, Debug)]
pub struct FavoritesDir { pub root: PathBuf, pub trash: Trash, pub from_env: bool }
impl FavoritesDir { pub fn claude(&self) -> ClaudeDir { ClaudeDir::new(self.root.join("claude")) } }

pub(crate) fn validate_component(s: &str) -> Result<()> {
    ensure!(!s.is_empty() && s != "." && !s.contains('/') && !s.contains("..") && !s.contains('\\') && !s.contains('\0'), "invalid session or project id"); Ok(())
}
fn transcript(root: &Path, project: &str, id: &str) -> Result<PathBuf> {
    validate_component(project)?; validate_component(id)?;
    Ok(root.join("claude/projects").join(project).join(format!("{id}.jsonl")))
}
/// Favorites hold Claude sessions only so far: their snapshots mirror Claude's directory layout.
fn claude_native(id: &SessionId) -> Result<&str> {
    ensure!(id.provider() == Provider::Claude, "favorites of {} sessions are not supported", id.provider().as_str());
    Ok(id.native())
}
/// Claude still has the record file of session `id` in the encoded project directory `project`.
pub fn original_exists(claude: &ClaudeDir, project: &str, id: &SessionId) -> bool {
    id.provider() == Provider::Claude && claude.projects_dir().join(project).join(format!("{}.jsonl", id.native())).is_file()
}
/// Snapshot the record file `source` of session `id`, from the encoded project directory `project`.
pub fn save(root: &Path, source: &Path, project: &str, id: &SessionId) -> Result<()> {
    let id = claude_native(id)?;
    let target = transcript(root, project, id)?;
    ensure!(!discover_transcripts(&ClaudeDir::new(root.join("claude")))?.iter().any(|f| f.session_id == id), "already a favorite");
    ensure!(!target.with_extension("").try_exists()?, "orphan favorite directory exists; recover it before saving this session");
    let staging = root.join("claude/.staging").join(id);
    fs::create_dir_all(staging.parent().unwrap())?;
    fs::create_dir(&staging).context("create staging (an unfinished operation may need recovery)")?;
    let result = stage_and_publish(source, &staging, &target, id);
    if result.is_err() { let _ = fs::remove_dir_all(&staging); }
    result
}
fn stage_and_publish(source: &Path, staging: &Path, target: &Path, id: &str) -> Result<()> {
    let main = staging.join(format!("{id}.jsonl"));
    copy_file(source, &main)?;
    let source_dir = source.with_extension("");
    if source_dir.try_exists()? { copy_tree(&source_dir, &staging.join(id))?; }
    fs::create_dir_all(target.parent().unwrap())?;
    ensure!(!target.try_exists()?, "already a favorite");
    // An orphan directory is never silently overwritten.
    let staged_dir = staging.join(id);
    let target_dir = target.with_extension("");
    ensure!(!target_dir.try_exists()?, "orphan favorite directory exists");
    let has_directory = staged_dir.try_exists()?;
    if has_directory { fs::rename(&staged_dir, &target_dir)?; }
    if let Err(error) = fs::rename(main, target) {
        if has_directory { fs::rename(&target_dir, &staged_dir).context("restore staged session directory")?; }
        return Err(error.into());
    }
    fs::remove_dir(staging)?;
    Ok(())
}
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    copy_tree_with(from, to, copy_file)
}

pub(crate) fn copy_tree_with(from: &Path, to: &Path, copy: fn(&Path, &Path) -> Result<()>) -> Result<()> {
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        ensure!(!entry.file_type()?.is_symlink(), "snapshot contains symlink: {}", entry.path().display());
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() { copy_tree_with(&entry.path(), &dest, copy)?; } else { copy(&entry.path(), &dest)?; }
    }
    File::open(to)?.set_modified(fs::metadata(from)?.modified()?)?;
    Ok(())
}
/// Copy `from` keeping its modification time; a `*.jsonl` copy ends at its last complete line.
pub(crate) fn copy_file(from: &Path, to: &Path) -> Result<()> {
    let modified = fs::metadata(from)?.modified()?;
    fs::copy(from, to)?;
    let mut file = fs::OpenOptions::new().read(true).write(true).open(to)?;
    if to.extension().is_some_and(|e| e == "jsonl") { truncate_partial_line(&mut file)?; }
    file.set_modified(modified)?;
    Ok(())
}
fn truncate_partial_line(file: &mut File) -> Result<()> {
    let mut end = file.metadata()?.len();
    let mut buffer = [0u8; 8192];
    while end > 0 {
        let start = end.saturating_sub(buffer.len() as u64);
        file.seek(SeekFrom::Start(start))?;
        let bytes = &mut buffer[..(end - start) as usize]; file.read_exact(bytes)?;
        if let Some(pos) = bytes.iter().rposition(|b| *b == b'\n') { file.set_len(start + pos as u64 + 1)?; return Ok(()); }
        end = start;
    }
    file.set_len(0)?; Ok(())
}
pub fn remove(root: &Path, project: &str, id: &SessionId, trash: &Trash) -> Result<()> {
    let id = claude_native(id)?;
    let path = transcript(root, project, id)?;
    ensure!(path.try_exists()?, "not a favorite");
    let dir = path.with_extension("");
    let mut paths = vec![path]; if dir.try_exists()? { paths.push(dir); }
    trash_paths(id, paths, trash)
}

pub(crate) fn trash_paths(id: &str, paths: Vec<PathBuf>, trash: &Trash) -> Result<()> {
    match trash {
        Trash::System => {
            #[cfg(target_os = "macos")]
            {
                use trash::macos::{DeleteMethod, TrashContextExtMacos};
                let mut context = trash::TrashContext::default();
                context.set_delete_method(DeleteMethod::NsFileManager);
                for path in paths { context.delete(path)?; }
            }
            #[cfg(not(target_os = "macos"))]
            for path in paths { trash::delete(path)?; }
        }
        Trash::Dir(root) => {
            fs::create_dir_all(root)?;
            let destination = root.join(format!("{id}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()));
            fs::create_dir(&destination)?;
            for path in paths { fs::rename(&path, destination.join(path.file_name().unwrap()))?; }
        }
    }
    Ok(())
}
/// What a migration did: every source's favorites together (what `asm favorites-dir` prints),
/// and agy's apart.
#[derive(Default, Debug)]
pub struct Migration { pub moved: usize, pub skipped: usize, pub agy_moved: usize, pub agy_skipped: usize }
pub fn validate_migration(old: &Path, new: &Path, claude: &ClaudeDir) -> Result<()> {
    let old = canonical_root(old)?; let new = canonical_root(new)?; let claude = canonical_root(claude.root())?;
    ensure!(!new.starts_with(&old) && !old.starts_with(&new), "favorites roots must not be equal or nested");
    ensure!(!new.starts_with(&claude), "favorites root must not be inside Claude directory"); Ok(())
}
pub fn migrate(old: &Path, new: &Path, claude: &ClaudeDir) -> Result<Migration> {
    migrate_with_commit(old, new, claude, || Ok(()))
}

/// Run configuration/index updates only after all files move; roll files back on any failure.
pub fn migrate_with_commit(old: &Path, new: &Path, claude: &ClaudeDir, commit: impl FnOnce() -> Result<()>) -> Result<Migration> {
    validate_migration(old, new, claude)?;
    let existing: std::collections::HashSet<_> = discover_transcripts(&ClaudeDir::new(new.join("claude")))?.into_iter().map(|f| f.session_id).collect();
    let files = discover_transcripts(&ClaudeDir::new(old.join("claude")))?;
    let mut report = Migration::default();
    let mut planned = Vec::new();
    for f in files {
        if existing.contains(&f.session_id) { report.skipped += 1; continue; }
        planned.push((f.path, transcript(new, &f.encoded_dir, &f.session_id)?, Provider::Claude));
    }
    for (id, path) in crate::codex::snapshot::discover_legacy_compatible(old)? {
        let target = new.join("codex").join(&id);
        if path_exists(&target).with_context(|| format!("inspect migration destination {}", target.display()))? {
            crate::codex::snapshot::validate_duplicate(&path, &target, &id)
                .with_context(|| format!("Codex favorite migration destination conflicts at {}", target.display()))?;
            report.skipped += 1;
            continue;
        }
        planned.push((path, target, Provider::Codex));
    }
    for (id, path) in crate::agy::snapshot::discover_legacy_compatible(old)? {
        let target = new.join("agy").join(&id);
        if path_exists(&target).with_context(|| format!("inspect migration destination {}", target.display()))? {
            crate::agy::snapshot::validate_duplicate(&path, &target, &id)
                .with_context(|| format!("Antigravity favorite migration destination conflicts at {}", target.display()))?;
            report.skipped += 1;
            report.agy_skipped += 1;
            continue;
        }
        planned.push((path, target, Provider::Agy));
    }
    for (i, (from, to, provider)) in planned.iter().enumerate() {
        if let Err(error) = move_favorite(*provider, from, to) {
            rollback_migration(&planned[..i]).with_context(|| format!("migration failed: {error}; rollback failed"))?;
            return Err(error);
        }
    }
    if let Err(error) = commit() {
        rollback_migration(&planned).with_context(|| format!("configuration failed: {error}; rollback failed"))?;
        return Err(error);
    }
    report.moved = planned.len();
    report.agy_moved = planned.iter().filter(|(_, _, provider)| *provider == Provider::Agy).count();
    Ok(report)
}

fn rollback_migration(moved: &[(PathBuf, PathBuf, Provider)]) -> Result<()> {
    let mut failure = Ok(());
    for (from, to, provider) in moved.iter().rev() {
        failure = failure.and(move_favorite(*provider, to, from));
    }
    failure
}

fn move_favorite(provider: Provider, from: &Path, to: &Path) -> Result<()> {
    match provider {
        Provider::Claude => move_session(from, to),
        Provider::Codex | Provider::Agy => move_package(from, to, package_owner(provider)),
    }
}
fn move_session(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to.parent().unwrap())?;
    let from_dir = from.with_extension(""); let to_dir = to.with_extension("");
    if from_dir.try_exists()? { move_path(&from_dir, &to_dir)?; }
    if let Err(error) = move_path(from, to) {
        if to_dir.try_exists()? { move_path(&to_dir, &from_dir).context("restore session directory")?; }
        return Err(error);
    }
    Ok(())
}
fn move_path(from: &Path, to: &Path) -> Result<()> {
    ensure!(!to.try_exists()?, "migration destination already exists: {}", to.display());
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(18) => {
            let staging = to.with_file_name(format!(".migration-{}-{}", to.file_name().unwrap().to_string_lossy(), std::process::id()));
            ensure!(!staging.try_exists()?, "unfinished migration staging exists");
            let copied = if from.is_dir() { copy_tree(from, &staging) } else { copy_file(from, &staging) };
            if let Err(error) = copied {
                if staging.is_dir() { fs::remove_dir_all(&staging)?; } else if staging.try_exists()? { fs::remove_file(&staging)?; }
                return Err(error);
            }
            fs::rename(&staging, to)?;
            if from.is_dir() { fs::remove_dir_all(from)?; } else { fs::remove_file(from)?; }
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

// ---- packages (Codex threads, agy conversations) -----------------------------------------------

static SERIAL: AtomicU64 = AtomicU64::new(0);

/// A name no other package being made, by this process or another, has.
pub(crate) fn generation() -> Result<String> {
    Ok(format!("{}-{}-{}", SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(), std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)))
}

pub(crate) fn path_exists(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Whose packages these are, as errors name them: "Codex" (as before agy shared these helpers),
/// "Antigravity", or "Claude" (whose favorites are no packages: no error names it so far).
pub(crate) fn package_owner(provider: Provider) -> &'static str {
    match provider {
        Provider::Agy => "Antigravity",
        Provider::Codex => "Codex",
        Provider::Claude => "Claude",
    }
}

/// A complete package must never replace another entry, even when two writers race. `owner`
/// names whose package it is in the error (`package_owner`).
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn publish(from: &Path, to: &Path, owner: &str) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from_c = CString::new(from.as_os_str().as_bytes())?;
    let to_c = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: the two path pointers refer to live, NUL-terminated strings.
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from_c.as_ptr(), to_c.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let result = unsafe { libc::renameat2(libc::AT_FDCWD, from_c.as_ptr(), libc::AT_FDCWD, to_c.as_ptr(), libc::RENAME_NOREPLACE) };
    if result != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| format!("publish {owner} favorite at {}", to.display()));
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn publish(from: &Path, to: &Path, _owner: &str) -> Result<()> {
    ensure!(!path_exists(to)?, "favorite destination already exists");
    Ok(fs::rename(from, to)?)
}

/// Move one published package, keeping its files byte for byte even across volumes. `owner`
/// names whose package it is in the errors (`package_owner`).
pub(crate) fn move_package(from: &Path, to: &Path, owner: &str) -> Result<()> {
    move_package_with(from, to, owner, |from, to| publish(from, to, owner))
}

/// `move_package` with the rename it publishes by (a test makes it fail across "volumes").
fn move_package_with(from: &Path, to: &Path, owner: &str, rename: impl Fn(&Path, &Path) -> Result<()>) -> Result<()> {
    let parent = to.parent().with_context(|| format!("no {owner} favorites directory"))?;
    fs::create_dir_all(parent)?;
    match rename(from, to) {
        Ok(()) => return Ok(()),
        Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|e| e.raw_os_error() == Some(libc::EXDEV)) => {}
        Err(error) => return Err(error),
    }
    let name = format!(".migration-{}", generation()?);
    let staged = parent.join(&name);
    let result = copy_tree_with(from, &staged, copy_verbatim).and_then(|()| rename(&staged, to));
    if let Err(error) = result {
        if staged.is_dir() { fs::remove_dir_all(&staged)?; }
        return Err(error);
    }

    // Moving the old package out of discovery is atomic on its own volume. If that fails,
    // leave the old package intact and withdraw the newly published copy.
    let retired = from.with_file_name(name);
    if let Err(error) = rename(from, &retired) {
        fs::remove_dir_all(to).with_context(|| format!("withdraw the new {owner} package after migration failed"))?;
        return Err(error);
    }
    let _ = fs::remove_dir_all(retired);
    Ok(())
}

/// Copy `from` as it is, its modification time too, and flush it to disk.
pub(crate) fn copy_verbatim(from: &Path, to: &Path) -> Result<()> {
    fs::copy(from, to)?;
    let file = File::open(to)?;
    file.set_modified(fs::metadata(from)?.modified()?)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rename that cannot cross from `a/` to `b/` (two volumes), and fails on the `n`th call
    /// when `fail_at` says so.
    fn volumes(root: &Path, fail_at: Option<usize>) -> impl Fn(&Path, &Path) -> Result<()> {
        let calls = std::cell::Cell::new(0);
        let a = root.join("a");
        move |from: &Path, to: &Path| {
            calls.set(calls.get() + 1);
            if fail_at == Some(calls.get()) {
                anyhow::bail!("injected failure");
            }
            if from.starts_with(&a) != to.starts_with(&a) {
                return Err(std::io::Error::from_raw_os_error(libc::EXDEV).into());
            }
            publish(from, to, "Antigravity")
        }
    }

    fn package(root: &Path) -> PathBuf {
        let package = root.join("a/agy/p1");
        fs::create_dir_all(package.join("media")).unwrap();
        fs::write(package.join("manifest.json"), b"{}").unwrap();
        fs::write(package.join("transcript_full.jsonl"), b"{\"type\":\"USER_INPUT\"}\n").unwrap();
        fs::write(package.join("media/step_1_media_0.png"), [0u8, 1, 2, 3]).unwrap();
        let old = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        File::options().write(true).open(package.join("transcript_full.jsonl")).unwrap().set_modified(old).unwrap();
        package
    }

    fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
        let mut out = Vec::new();
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                out.extend(files(&path).into_iter().map(|(p, b, t)| (Path::new(path.file_name().unwrap()).join(p), b, t)));
            } else {
                out.push((PathBuf::from(path.file_name().unwrap()), fs::read(&path).unwrap(), fs::metadata(&path).unwrap().modified().unwrap()));
            }
        }
        out.sort();
        out
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        fs::read_dir(dir).map(|d| d.map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with('.')).collect()).unwrap_or_default()
    }

    /// Across volumes a package is copied (bytes and modification times as they were), published
    /// whole, and the old one taken out of discovery; nothing of the move is left on either side.
    #[test]
    fn a_package_moves_to_another_volume_whole_and_leaves_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let from = package(tmp.path());
        let before = files(&from);
        let to = tmp.path().join("b/agy/p1");
        move_package_with(&from, &to, "Antigravity", volumes(tmp.path(), None)).unwrap();
        assert_eq!(files(&to), before);
        assert!(!from.exists());
        assert_eq!((leftovers(&tmp.path().join("a/agy")), leftovers(&tmp.path().join("b/agy"))), (vec![], vec![]));
    }

    /// A package's errors say whose package it is: Codex's read as they did before the helpers were
    /// shared with agy (F7).
    #[test]
    fn a_package_error_says_whose_package_it_is() {
        let tmp = tempfile::tempdir().unwrap();
        let from = package(tmp.path());
        let taken = tmp.path().join("b/agy/p1");
        fs::create_dir_all(&taken).unwrap();
        let error = publish(&from, &taken, package_owner(Provider::Codex)).unwrap_err();
        assert_eq!(format!("{error}"), format!("publish Codex favorite at {}", taken.display()));
        let error = move_package(&from, Path::new("/"), package_owner(Provider::Codex)).unwrap_err();
        assert_eq!(format!("{error}"), "no Codex favorites directory");
        let error = move_package(&from, Path::new("/"), package_owner(Provider::Agy)).unwrap_err();
        assert_eq!(format!("{error}"), "no Antigravity favorites directory");
        // R3 (agy-p2-review): a Claude package is not called Codex's
        assert_eq!(package_owner(Provider::Claude), "Claude");
        assert!(from.join("manifest.json").is_file());
        // a copy published across volumes whose old package cannot be retired, and that cannot be
        // withdrawn either (its folder is closed)
        let to = tmp.path().join("b/agy/p2");
        let calls = std::cell::Cell::new(0);
        let failing = |f: &Path, t: &Path| -> Result<()> {
            calls.set(calls.get() + 1);
            match calls.get() {
                1 => Err(std::io::Error::from_raw_os_error(libc::EXDEV).into()),
                2 => {
                    publish(f, t, "Codex")?;
                    mode(&tmp.path().join("b/agy"), 0o500);
                    Ok(())
                }
                _ => anyhow::bail!("cannot retire"),
            }
        };
        let error = move_package_with(&from, &to, "Codex", failing).unwrap_err();
        mode(&tmp.path().join("b/agy"), 0o755);
        assert_eq!(format!("{error}"), "withdraw the new Codex package after migration failed");
    }

    fn mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    /// A copy that cannot be published leaves the old package as it was and no copy; one whose old
    /// package cannot be retired is withdrawn.
    #[test]
    fn a_move_across_volumes_that_fails_keeps_the_old_package_alone() {
        for fail_at in [2, 3] {
            let tmp = tempfile::tempdir().unwrap();
            let from = package(tmp.path());
            let before = files(&from);
            let to = tmp.path().join("b/agy/p1");
            assert!(move_package_with(&from, &to, "Antigravity", volumes(tmp.path(), Some(fail_at))).is_err(), "{fail_at}");
            assert_eq!(files(&from), before, "{fail_at}");
            assert!(!to.exists(), "{fail_at}");
            assert_eq!((leftovers(&tmp.path().join("a/agy")), leftovers(&tmp.path().join("b/agy"))), (vec![], vec![]), "{fail_at}");
        }
    }
}
