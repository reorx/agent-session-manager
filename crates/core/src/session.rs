//! Facts about a session that the app and the `asm` CLI both show: how to resume it, what kind
//! of session it is, which files it wrote. One copy, so the two never disagree.

use crate::agy::AgyDir;
use crate::agy::paths::is_uuid;
use crate::codex::CodexDir;
use crate::model::{Carrier, Provider, ResumeBlocker, SessionId, SessionSummary};

/// `cd '<project>' && claude --resume <id>`, or without the `cd` once the folder is gone (Claude
/// Code looks the id up in every project). `None` for an id that is not a plain session id, and
/// for a session of another provider (resuming those comes with them).
pub fn resume_command(id: &SessionId, project_path: &str, dir_exists: bool) -> Option<String> {
    if id.provider() != Provider::Claude {
        return None;
    }
    let id = id.native();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    Some(match dir_exists {
        true => format!("cd {} && claude --resume {id}", shell_quote(project_path)),
        false => format!("claude --resume {id}"),
    })
}

/// The project's name as the app and the CLI show it: the last component of the project folder,
/// else (no folder, or the root directory, which has no last component) Claude's directory name,
/// as before projects were keyed by their path.
pub fn project_name(s: &SessionSummary) -> String {
    match s.project_path.as_deref().or(s.cwd.as_deref()).and_then(|p| std::path::Path::new(p).file_name()) {
        Some(name) => name.to_string_lossy().into_owned(),
        None => s.encoded_dir.clone().unwrap_or_else(|| s.project_key.clone()),
    }
}

/// Single quotes keep spaces, `$`, backticks and the like literal; a quote inside closes the
/// quoting, adds an escaped quote and opens it again.
pub fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// `[CODEX_HOME=<home>] [CODEX_SQLITE_HOME=<dir>] codex resume -C '<cwd>' <id>`: Codex opens the
/// thread in its working directory (`-C`), wherever the command is run. The Codex home is named
/// when it is not `~/.codex`, the database directory when `CODEX_SQLITE_HOME` chose it. Archived
/// and compressed threads resume too: Codex unarchives or decompresses them itself. The error
/// says why it cannot be resumed (`ResumeBlocker::reason`); `dir_exists` is whether the working
/// directory still exists.
pub fn codex_resume_command(s: &SessionSummary, dir_exists: bool, dir: &CodexDir) -> Result<String, ResumeBlocker> {
    let Some(thread) = s.codex.as_ref() else { return Err(ResumeBlocker::NotAThreadId) };
    if s.locator().carrier == Carrier::History {
        return Err(ResumeBlocker::Deleted);
    }
    if let Some(blocker) = &thread.resume_blocker {
        return Err(blocker.clone());
    }
    let Some(cwd) = s.cwd.as_deref().filter(|c| !c.is_empty()) else { return Err(ResumeBlocker::NoDirectory) };
    if !dir_exists {
        return Err(ResumeBlocker::DirectoryGone);
    }
    let id = s.id.native();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(ResumeBlocker::NotAThreadId);
    }
    let mut env = String::new();
    if !dir.is_default() {
        env.push_str(&format!("CODEX_HOME={} ", shell_quote(&dir.root().to_string_lossy())));
    }
    if let Some(db) = dir.sqlite_home_for_commands() {
        env.push_str(&format!("CODEX_SQLITE_HOME={} ", shell_quote(&db.to_string_lossy())));
    }
    Ok(format!("{env}codex resume -C {} {id}", shell_quote(cwd)))
}

/// `[cd '<cwd>' && ]agy --resume <id>`: Antigravity CLI has no environment variable to select
/// another data directory (`ANTIGRAVITY_APP_DATA_DIR` is output-only), and silently starts a new
/// session when `--resume` cannot find `conversations/<id>.db`. So resuming requires: non-history
/// row, `conversations/<id>.db` present, a valid UUID id, and `dir.is_default()`. A missing
/// working directory does not block resume; `cd '<cwd>' && ` is prepended only when `dir_exists`
/// is true and the conversation has at most one workspace.
pub fn agy_resume_command(s: &SessionSummary, dir_exists: bool, dir: &AgyDir) -> Result<String, ResumeBlocker> {
    let Some(agy) = s.agy.as_ref() else { return Err(ResumeBlocker::NotAThreadId) };
    if s.locator().carrier == Carrier::History {
        return Err(ResumeBlocker::Deleted);
    }
    if let Some(blocker) = &agy.resume_blocker {
        return Err(blocker.clone());
    }
    if !agy.has_conv_db {
        return Err(ResumeBlocker::NoRecord);
    }
    let id = s.id.native();
    if !is_uuid(id) {
        return Err(ResumeBlocker::NotAThreadId);
    }
    if !dir.is_default() {
        return Err(ResumeBlocker::NotDefaultRoot);
    }
    let single_ws = agy.workspaces.len() <= 1;
    match (single_ws, dir_exists, s.cwd.as_deref().filter(|c| !c.is_empty())) {
        (true, true, Some(cwd)) => Ok(format!("cd {} && agy --resume {id}", shell_quote(cwd))),
        _ => Ok(format!("agy --resume {id}")),
    }
}

/// The app's Kind column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionKind {
    Cli,
    Sdk,
    Background,
    /// Only the prompts are left in the client's `history.jsonl`.
    History,
    /// A Codex thread another thread spawned.
    Subagent,
    /// `codex exec`.
    Exec,
    /// A Codex thread started by another client of Codex's app server (an editor extension, a
    /// desktop app, a dispatcher): its originator says which.
    AppServer,
    /// A Codex thread nothing above fits.
    Other,
}

impl SessionKind {
    pub fn of(s: &SessionSummary) -> SessionKind {
        if s.locator().carrier == Carrier::History {
            SessionKind::History
        } else if let Some(thread) = &s.codex {
            codex_kind(thread.source.as_deref(), thread.originator.as_deref(), thread.thread_source.as_deref())
        } else if let Some(agy) = &s.agy {
            if agy.parent_id.as_deref().is_some_and(|p| !p.is_empty()) || agy.nesting_depth > 0 {
                SessionKind::Subagent
            } else {
                SessionKind::Cli
            }
        } else {
            Self::from_metadata(s.is_background, s.entrypoint.as_deref())
        }
    }

    pub fn from_metadata(is_background: bool, entrypoint: Option<&str>) -> Self {
        if is_background {
            SessionKind::Background
        } else if entrypoint == Some("sdk-cli") {
            SessionKind::Sdk
        } else {
            SessionKind::Cli
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SessionKind::Cli => "cli",
            SessionKind::Sdk => "sdk",
            SessionKind::Background => "background",
            SessionKind::History => "history",
            SessionKind::Subagent => "subagent",
            SessionKind::Exec => "exec",
            SessionKind::AppServer => "app-server",
            SessionKind::Other => "other",
        }
    }
}

/// A Codex thread's Kind from the three raw fields it was started with, first rule that holds
/// (plan `sessions.md`): spawned by another thread (`thread_source` `subagent`, or the structured
/// subagent source; an empty `thread_source` is not one); `codex exec` (originator `codex_exec`
/// or source `exec`); the terminal client (originator `codex-tui`); another app-server client
/// (any other originator); else Other.
pub fn codex_kind(source: Option<&str>, originator: Option<&str>, thread_source: Option<&str>) -> SessionKind {
    let originator = originator.filter(|o| !o.is_empty());
    if thread_source == Some("subagent") || source.is_some_and(crate::codex::rollout::is_subagent_source) {
        SessionKind::Subagent
    } else if originator == Some("codex_exec") || source == Some("exec") {
        SessionKind::Exec
    } else if originator == Some("codex-tui") {
        SessionKind::Cli
    } else if originator.is_some() {
        SessionKind::AppServer
    } else {
        SessionKind::Other
    }
}

/// `files_touched` with the project's files relative to it, listed first. Claude Code records a
/// file under the session's working directory relative to it already, and others absolute.
pub fn files_touched(s: &SessionSummary) -> Vec<String> {
    let project = s.project_path.as_deref().or(s.cwd.as_deref()).map(|p| p.trim_end_matches('/')).filter(|p| !p.is_empty());
    let (mut inside, mut outside): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    for path in &s.files_touched {
        match project.and_then(|p| path.strip_prefix(p)?.strip_prefix('/')) {
            Some(rel) => inside.push(rel),
            None if !path.starts_with('/') => inside.push(path),
            None => outside.push(path),
        }
    }
    // the others come sorted from the BTreeSet
    inside.sort_unstable();
    inside.dedup();
    inside.into_iter().chain(outside).map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "11111111-aaaa-4bbb-8ccc-000000000001";

    #[test]
    fn the_resume_command_changes_into_the_project_folder_quoted() {
        assert_eq!(resume_command(&SessionId::claude(ID), "/Users/me/Code/alpha", true).as_deref(), Some(format!("cd '/Users/me/Code/alpha' && claude --resume {ID}").as_str()));
        assert_eq!(
            resume_command(&SessionId::claude(ID), "/Users/me/O'Brien $HOME `x`", true).as_deref(),
            Some(format!(r"cd '/Users/me/O'\''Brien $HOME `x`' && claude --resume {ID}").as_str())
        );
        assert_eq!(resume_command(&SessionId::claude(ID), "/missing", false), Some(format!("claude --resume {ID}")));
        assert_eq!(resume_command(&SessionId::claude("1111; rm -rf x"), "/p", true), None);
        assert_eq!(resume_command(&SessionId::codex(ID), "/Users/me/Code/alpha", true), None);
    }

    #[test]
    fn the_kind_follows_history_background_and_entrypoint_in_that_order() {
        let mut s = SessionSummary::transcript(ID, "-p", std::path::Path::new("/p/x.jsonl"));
        assert_eq!(SessionKind::of(&s), SessionKind::Cli);
        s.entrypoint = Some("sdk-cli".into());
        assert_eq!(SessionKind::of(&s).as_str(), "sdk");
        s.is_background = true;
        assert_eq!(SessionKind::of(&s).as_str(), "background");
        s.transcript_missing = true;
        assert_eq!(SessionKind::of(&s).as_str(), "history");
    }

    #[test]
    fn files_inside_the_project_come_first_and_relative() {
        let mut s = SessionSummary::transcript(ID, "-p", std::path::Path::new("/p/x.jsonl"));
        s.project_path = Some("/Users/me/Code/alpha/".into());
        s.files_touched = ["/Users/me/Code/alpha/src/b.rs", "src/a.rs", "/tmp/notes.md", "/Users/me/Code/alphabet/x.rs"].map(String::from).into();
        assert_eq!(files_touched(&s), ["src/a.rs", "src/b.rs", "/Users/me/Code/alphabet/x.rs", "/tmp/notes.md"]);
    }
}
