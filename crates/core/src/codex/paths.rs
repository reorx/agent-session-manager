//! Where Codex keeps its data: the Codex home (`CODEX_HOME`, `~/.codex`), the directory of its
//! SQLite databases, and the rollout files, which Codex compresses, decompresses and moves.

use std::path::{Path, PathBuf};

use crate::model::RolloutForm;

/// A Codex home directory (`~/.codex`, or what `CODEX_HOME` names) as ASM reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexDir {
    root: PathBuf,
    /// The user's home: `<home>/.codex` is Codex's default, which a resume command need not name.
    home: PathBuf,
    /// `CODEX_SQLITE_HOME` as ASM found it.
    sqlite_home_env: Option<PathBuf>,
}

/// Where the database directory came from (`CodexDir::db_dir`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbDirFrom {
    /// `sqlite_home` in `<root>/config.toml`.
    Config,
    /// `CODEX_SQLITE_HOME`.
    Env,
    /// The Codex home itself, the default.
    Root,
}

impl CodexDir {
    /// The Codex home at `root`, nothing read from the environment.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        CodexDir { root: root.into(), home: crate::claude::paths::home_dir(), sqlite_home_env: None }
    }

    /// The Codex home ASM reads by default: `ASM_CODEX_DIR`, else `CODEX_HOME`, else `~/.codex`;
    /// with `CODEX_SQLITE_HOME` when it is set.
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let home = crate::claude::paths::home_dir();
        let root = var("ASM_CODEX_DIR").or_else(|| var("CODEX_HOME")).unwrap_or_else(|| home.join(".codex"));
        CodexDir { root, home, sqlite_home_env: var("CODEX_SQLITE_HOME") }
    }

    /// Override the home while keeping the database-directory environment.
    pub fn with_root(mut self, root: PathBuf) -> Self {
        self.root = root;
        self
    }

    /// The same directory, for a user whose home is `home`.
    pub fn with_home(mut self, home: &Path) -> Self {
        self.home = home.to_path_buf();
        self
    }

    /// The same directory, with `CODEX_SQLITE_HOME` set to `dir` (`None`: unset).
    pub fn with_sqlite_home_env(mut self, dir: Option<PathBuf>) -> Self {
        self.sqlite_home_env = dir;
        self
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Codex's default home, `~/.codex`: a command run by the user finds it without being told.
    pub fn is_default(&self) -> bool {
        self.root == self.home.join(".codex")
    }

    /// The directory of Codex's databases: `sqlite_home` in `config.toml`, else
    /// `CODEX_SQLITE_HOME`, else the Codex home. A config file that does not parse counts as
    /// not setting it.
    pub fn db_dir(&self) -> (PathBuf, DbDirFrom) {
        if let Some(dir) = self.config_sqlite_home() {
            return (dir, DbDirFrom::Config);
        }
        match &self.sqlite_home_env {
            Some(dir) => (self.expand(dir), DbDirFrom::Env),
            None => (self.root.clone(), DbDirFrom::Root),
        }
    }

    /// `CODEX_SQLITE_HOME` when it is what decides the database directory: a resume command has
    /// to pass it on.
    pub fn sqlite_home_for_commands(&self) -> Option<&Path> {
        match self.db_dir().1 {
            DbDirFrom::Env => self.sqlite_home_env.as_deref(),
            _ => None,
        }
    }

    fn config_sqlite_home(&self) -> Option<PathBuf> {
        let text = std::fs::read_to_string(self.root.join("config.toml")).ok()?;
        let table: toml::Table = text.parse().ok()?;
        let dir = table.get("sqlite_home")?.as_str().filter(|s| !s.is_empty())?;
        Some(self.expand(Path::new(dir)))
    }

    /// `~` is the user's home; a relative path is taken under the Codex home.
    fn expand(&self, dir: &Path) -> PathBuf {
        if let Ok(rest) = dir.strip_prefix("~") {
            return self.home.join(rest);
        }
        match dir.is_absolute() {
            true => dir.to_path_buf(),
            false => self.root.join(dir),
        }
    }

    pub fn history_file(&self) -> PathBuf {
        self.root.join("history.jsonl")
    }

    pub fn session_index_file(&self) -> PathBuf {
        self.root.join("session_index.jsonl")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.root.join("sessions")
    }

    pub fn archived_dir(&self) -> PathBuf {
        self.root.join("archived_sessions")
    }

    /// Where thread `native`'s rollout is now, given the path Codex recorded (`recorded`): that
    /// path, the same with `.zst` added or removed, else the file named by the thread's id under
    /// `sessions/` or `archived_sessions/`. `None` when it is nowhere. Codex compresses,
    /// decompresses and moves rollouts, so look it up again right before using it.
    pub fn locate_rollout(&self, native: &str, recorded: Option<&Path>) -> Option<(PathBuf, RolloutForm)> {
        if let Some(found) = recorded.and_then(probe_recorded) {
            return Some(found);
        }
        RolloutFiles::find(self).take(native)
    }
}

/// The recorded path, else its other form.
pub(crate) fn probe_recorded(recorded: &Path) -> Option<(PathBuf, RolloutForm)> {
    if recorded.as_os_str().is_empty() {
        return None;
    }
    let text = recorded.to_string_lossy();
    let other = match text.strip_suffix(".zst") {
        Some(plain) => PathBuf::from(plain),
        None => PathBuf::from(format!("{text}.zst")),
    };
    [recorded.to_path_buf(), other].into_iter().find(|p| p.is_file()).map(|p| {
        let form = form_of(&p);
        (p, form)
    })
}

pub(crate) fn form_of(path: &Path) -> RolloutForm {
    match path.extension().is_some_and(|e| e == "zst") {
        true => RolloutForm::Compressed,
        false => RolloutForm::Plain,
    }
}

/// The thread id a rollout file is named after: `rollout-<time>-<uuid>.jsonl[.zst]`.
pub(crate) fn rollout_id(name: &str) -> Option<&str> {
    let stem = name.strip_suffix(".zst").unwrap_or(name).strip_suffix(".jsonl")?;
    if !stem.starts_with("rollout-") || stem.len() < 36 + 8 {
        return None;
    }
    // a name with other characters may not split there
    let id = stem.get(stem.len() - 36..)?;
    let uuid_like = id.char_indices().all(|(i, c)| match i {
        8 | 13 | 18 | 23 => c == '-',
        _ => c.is_ascii_hexdigit(),
    });
    uuid_like.then_some(id)
}

/// Every rollout file under `sessions/` and `archived_sessions/`, by the thread id it is named
/// after.
#[derive(Debug, Default)]
pub(crate) struct RolloutFiles {
    by_id: std::collections::HashMap<String, Vec<PathBuf>>,
}

impl RolloutFiles {
    pub(crate) fn find(dir: &CodexDir) -> RolloutFiles {
        let mut files = RolloutFiles::default();
        for top in [dir.sessions_dir(), dir.archived_dir()] {
            files.walk(&top, 0);
        }
        for paths in files.by_id.values_mut() {
            // a plain file before its compressed twin (Codex is between the two), then by path
            paths.sort_by_key(|p| (form_of(p) == RolloutForm::Compressed, p.clone()));
        }
        files
    }

    fn walk(&mut self, dir: &Path, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if kind.is_dir() && depth < 4 {
                self.walk(&entry.path(), depth + 1);
            } else if kind.is_file() && let Some(id) = rollout_id(&name) {
                self.by_id.entry(id.to_string()).or_default().push(entry.path());
            }
        }
    }

    /// The file of thread `native`.
    pub(crate) fn get(&self, native: &str) -> Option<(PathBuf, RolloutForm)> {
        let path = self.by_id.get(native)?.first()?.clone();
        let form = form_of(&path);
        Some((path, form))
    }

    fn take(mut self, native: &str) -> Option<(PathBuf, RolloutForm)> {
        let path = self.by_id.remove(native)?.into_iter().next()?;
        let form = form_of(&path);
        Some((path, form))
    }

    pub(crate) fn ids(&self) -> impl Iterator<Item = &str> {
        self.by_id.keys().map(String::as_str)
    }

    /// Where thread `native`'s rollout is: the recorded path or its other form, else the file
    /// named after it.
    pub(crate) fn locate(&self, native: &str, recorded: Option<&Path>) -> Option<(PathBuf, RolloutForm)> {
        recorded.and_then(probe_recorded).or_else(|| self.get(native))
    }

    /// Whether `path` is in `archived_sessions/`.
    pub(crate) fn archived(dir: &CodexDir, path: &Path) -> bool {
        path.starts_with(dir.archived_dir())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_database_directory_is_the_config_s_then_the_environment_s_then_the_home() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = CodexDir::new(tmp.path()).with_home(Path::new("/Users/me"));
        assert_eq!(dir.db_dir(), (tmp.path().to_path_buf(), DbDirFrom::Root));
        let env = dir.clone().with_sqlite_home_env(Some(PathBuf::from("~/db")));
        assert_eq!(env.db_dir(), (PathBuf::from("/Users/me/db"), DbDirFrom::Env));
        assert_eq!(env.sqlite_home_for_commands(), Some(Path::new("~/db")));
        std::fs::write(tmp.path().join("config.toml"), "model = \"x\"\nsqlite_home = \"/var/codex\"\n[profiles.a]\nmodel = \"y\"\n").unwrap();
        assert_eq!(env.db_dir(), (PathBuf::from("/var/codex"), DbDirFrom::Config));
        assert_eq!(env.sqlite_home_for_commands(), None, "Codex reads its config itself");
        std::fs::write(tmp.path().join("config.toml"), "sqlite_home = [unclosed").unwrap();
        assert_eq!(env.db_dir().1, DbDirFrom::Env, "a config that does not parse sets nothing");
    }

    #[test]
    fn only_the_default_home_goes_unnamed() {
        assert!(CodexDir::new("/Users/me/.codex").with_home(Path::new("/Users/me")).is_default());
        assert!(!CodexDir::new("/Users/me/codex").with_home(Path::new("/Users/me")).is_default());
    }

    #[test]
    fn a_rollout_file_is_known_by_the_id_it_is_named_after() {
        let id = "019a0001-c0de-7000-8000-000000000001";
        assert_eq!(rollout_id(&format!("rollout-2026-09-20T10-00-00-{id}.jsonl")), Some(id));
        assert_eq!(rollout_id(&format!("rollout-2026-09-20T10-00-00-{id}.jsonl.zst")), Some(id));
        assert_eq!(rollout_id(&format!("rollout-2026-09-20T10-00-00-{id}.json")), None);
        assert_eq!(rollout_id("rollout-x.jsonl"), None);
        assert_eq!(rollout_id(&format!("notes-2026-09-20T10-00-00-{id}.jsonl")), None);
        assert_eq!(rollout_id(&format!("rollout-x\u{e9}{}.jsonl", "x".repeat(35))), None, "split inside a character");
        assert_eq!(rollout_id(&format!("rollout-2026-09-20T10-00-00-{}.jsonl", "\u{e9}".repeat(18))), None);
    }
}
