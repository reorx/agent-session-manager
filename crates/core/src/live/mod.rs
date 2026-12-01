//! Sessions that are running now and how long their prompt cache will last.
//!
//! Nothing here reads the index: the processes come from Claude Code's pid files
//! (`procs.rs`), the cache from the end of each transcript (`tail.rs`), and what to tell the user
//! is decided by pure functions (`policy.rs`). `herdr.rs` talks to the terminal multiplexer the
//! sessions run in. The app's `asm-live` thread owns a `LiveTracker` and polls it.

pub mod herdr;
pub mod policy;
pub mod procs;
pub mod tail;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::claude::paths::{ClaudeDir, encode_project_path};
pub use procs::{LiveStatus, TerminalHint};
pub use tail::CacheWindow;

use tail::TailState;

/// A running interactive session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSession {
    pub session_id: String,
    pub pid: u32,
    /// Empty when the pid file does not say.
    pub cwd: String,
    /// Claude Code's name for the session (`/rename`, or one it derived).
    pub name: Option<String>,
    pub status: LiveStatus,
    /// `None` until the session has written a transcript.
    pub transcript: Option<PathBuf>,
    /// `None` without an answered main-thread request (a session just opened) or after a compaction.
    pub cache: Option<CacheWindow>,
}

/// What `poll` keeps of a session between two polls.
struct Tracked {
    path: PathBuf,
    /// Size and modification time at the last read: unchanged means nothing to read.
    seen: (u64, Option<SystemTime>),
    tail: Option<TailState>,
}

/// The running sessions and their transcripts' tails.
pub struct LiveTracker {
    claude: ClaudeDir,
    tracked: HashMap<String, Tracked>,
}

impl LiveTracker {
    pub fn new(claude: ClaudeDir) -> Self {
        LiveTracker { claude, tracked: HashMap::new() }
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.claude.root().join("sessions")
    }

    /// The sessions whose process is alive, by pid, with what is known of their cache. Reads a
    /// transcript only when it changed since the last poll; a session that ended is forgotten.
    pub fn poll(&mut self) -> Vec<LiveSession> {
        let mut files = procs::read_pid_files(&self.sessions_dir());
        files.retain(|file| procs::is_alive(file.pid, file.started_at_ms));
        // a resumed session leaves the old pid file next to the new one: the newer process counts
        files.sort_by_key(|file| std::cmp::Reverse(file.started_at_ms));
        let mut seen = std::collections::HashSet::new();
        files.retain(|file| seen.insert(file.session_id.clone()));
        files.sort_by_key(|file| file.pid);
        self.tracked.retain(|id, _| seen.contains(id));
        files
            .into_iter()
            .map(|file| {
                let (transcript, cache) = self.read(&file.session_id, &file.cwd);
                LiveSession {
                    session_id: file.session_id,
                    pid: file.pid,
                    cwd: file.cwd,
                    name: file.name,
                    status: file.status,
                    transcript,
                    cache,
                }
            })
            .collect()
    }

    fn read(&mut self, session_id: &str, cwd: &str) -> (Option<PathBuf>, Option<CacheWindow>) {
        if self.tracked.get(session_id).is_some_and(|t| !t.path.exists()) {
            self.tracked.remove(session_id);
        }
        if !self.tracked.contains_key(session_id) {
            let Some(path) = self.find_transcript(session_id, cwd) else { return (None, None) };
            self.tracked.insert(session_id.to_owned(), Tracked { path, seen: (0, None), tail: None });
        }
        let tracked = self.tracked.get_mut(session_id).expect("inserted above");
        refresh(tracked);
        (Some(tracked.path.clone()), tracked.tail.as_ref().and_then(TailState::window))
    }

    /// `projects/<encoded cwd>/<id>.jsonl`, else the same file name in any project directory
    /// (a session that moved into another directory keeps writing to its first one).
    fn find_transcript(&self, session_id: &str, cwd: &str) -> Option<PathBuf> {
        let projects = self.claude.projects_dir();
        let name = format!("{session_id}.jsonl");
        if !cwd.is_empty() {
            let direct = projects.join(encode_project_path(cwd)).join(&name);
            if direct.is_file() {
                return Some(direct);
            }
        }
        std::fs::read_dir(&projects).ok()?.filter_map(Result::ok).map(|dir| dir.path().join(&name)).find(|path| path.is_file())
    }
}

/// Reads what changed in the transcript. A file that cannot be read keeps what it had.
fn refresh(tracked: &mut Tracked) {
    let Ok(meta) = std::fs::metadata(&tracked.path) else { return };
    let now = (meta.len(), meta.modified().ok());
    if tracked.tail.is_some() && tracked.seen == now {
        return;
    }
    let result = match tracked.tail.as_mut() {
        Some(tail) => tail.append(&tracked.path),
        None => TailState::open(&tracked.path).map(|tail| tracked.tail = Some(tail)),
    };
    match result {
        Ok(()) => tracked.seen = now,
        Err(err) => eprintln!("live: {}: {err}", tracked.path.display()),
    }
}

/// The shortest time between two looks at the transcripts (`PidFileWatch`).
const WATCH_GAP_MS: i64 = 10 * 60_000;

/// Notices that Claude Code no longer keeps pid files where we look: sessions are being written
/// while `sessions/` has no `.json` at all. Having none is also what an idle machine looks like,
/// and telling the two apart means walking every transcript, so that is done at most once in ten
/// minutes.
#[derive(Debug, Default)]
pub struct PidFileWatch {
    looked_ms: Option<i64>,
    warned: bool,
}

impl PidFileWatch {
    /// True when it is time to say so (once, until pid files show again). `recently_written` is
    /// the costly look, and is only called when there is no pid file of any kind.
    pub fn check(&mut self, sessions_dir: &Path, now_ms: i64, recently_written: impl FnOnce() -> bool) -> bool {
        if has_pid_files(sessions_dir) {
            self.warned = false;
            return false;
        }
        if self.warned || self.looked_ms.is_some_and(|looked| now_ms - looked < WATCH_GAP_MS) {
            return false;
        }
        self.looked_ms = Some(now_ms);
        self.warned = recently_written();
        self.warned
    }
}

fn has_pid_files(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| entries.filter_map(Result::ok).any(|entry| entry.path().extension().is_some_and(|ext| ext == "json")))
}

/// True when a transcript under `projects` was written in the last `within_ms`. Reads the
/// modification time of every project's files (`PidFileWatch` says how often).
pub fn recent_transcript_activity(projects: &Path, now_ms: i64, within_ms: i64) -> bool {
    let Ok(dirs) = std::fs::read_dir(projects) else { return false };
    dirs.filter_map(Result::ok).filter_map(|dir| std::fs::read_dir(dir.path()).ok()).flat_map(|files| files.filter_map(Result::ok)).any(|file| {
        let modified = file.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
        modified.is_some_and(|d| now_ms - d.as_millis() as i64 <= within_ms)
    })
}
