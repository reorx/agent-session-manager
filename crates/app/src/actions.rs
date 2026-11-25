//! What can be done with a session: copy its resume command or ID, reveal its transcript, open
//! its project folder, export it as TXT, favorite it. The detail header, the table's context menu
//! and the shortcuts dispatch the same actions; `available` decides from a few facts about a row
//! which of them can run, and says why the others cannot.
//!
//! Those facts need the file system (is the project folder there, is a favorite's original, where
//! is a Codex rollout now), so `check` runs only when they matter: when a row is selected (for
//! the header), when the context menu opens, and when an action runs. Never per row of the table.
//!
//! A Codex thread has rules of its own (`available_codex`): its resume command and the reason it
//! has none come from core (`session::codex_resume_command`), Finder shows its rollout where it
//! is now (Codex compresses and moves it), and export reads its history view.
//!
//! So has an Antigravity conversation (`available_agy`): its resume command and every reason it
//! has none come from core (`session::agy_resume_command`, `reason_for(Provider::Agy)`), checked
//! against its conversation database as it is now; Finder shows only its own transcript log,
//! never agy's shared `conversation_summaries.db`; export reads its log while the log is there
//! (`agy::conversation::read_transcript`), a favorite's from its package's copy; it can be made a
//! favorite while its log is there (`agy::snapshot::save`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_session_core::agy::AgyDir;
use agent_session_core::claude::paths::{ClaudeDir, home_dir};
use agent_session_core::codex::CodexDir;
use agent_session_core::favorites;
use agent_session_core::model::{Carrier, ExportSource, Provider, Reader, ResumeBlocker, SessionSummary, Unreadable};
pub use agent_session_core::session::resume_command;
use agent_session_core::session::{agy_resume_command, codex_resume_command};
use gpui_kit::component::WindowExt;
use gpui_kit::*;

use crate::AppRoot;
use crate::model::SessionRow;

pub const TRANSCRIPT_GONE: &str = "The transcript is gone";
pub const NO_ID: &str = "This session has no ID";
/// Claude Code could load the copy by its path, but would then write into the favorites folder
/// (kb/sessions/2026-10-27-asm-m4b-resume.md §4), so it is not offered yet.
pub const FAVORITE_ONLY: &str = "Only the favorite copy is left; restoring from a favorite is not supported here yet";
pub const NO_FOLDER: &str = "The project folder no longer exists";
/// What the reader thread answers for a mismatched session identity and content source.
pub const UNSUPPORTED: &str = "Sessions of this source cannot be read or exported here yet";
/// Finder: Codex deleted the thread, only its prompts are left.
pub const CODEX_DELETED: &str = "Codex deleted this thread; its record file is gone";
/// Finder: the rollout is in none of the places Codex keeps it.
pub const CODEX_NO_ROLLOUT: &str = "Codex's record file of this thread was not found";
pub const CODEX_NO_CWD: &str = "No working directory is recorded for this thread";
/// Open project folder: an agy conversation with no workspace (agy records none for some).
pub const AGY_NO_CWD: &str = "No workspace is recorded for this conversation";
const NOTHING_SELECTED: &str = "No session is selected";

/// `Err` carries the reason shown in a tooltip or a notification.
pub type Availability = Result<(), SharedString>;

/// Which actions a session allows.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionActions {
    pub favorite: Availability,
    pub copy_resume: Availability,
    pub copy_id: Availability,
    pub reveal: Availability,
    pub open_folder: Availability,
    pub export: Availability,
    /// What Copy resume copies; `None` while it cannot.
    pub resume: Option<String>,
    /// What Finder selects: the transcript, or the rollout where it is now; `None` while it cannot.
    pub reveal_path: Option<PathBuf>,
    /// What Open project folder opens; `None` while it cannot.
    pub folder: Option<PathBuf>,
}

impl Default for SessionActions {
    fn default() -> Self {
        let no = || Err(NOTHING_SELECTED.into());
        Self { favorite: no(), copy_resume: no(), copy_id: no(), reveal: no(), open_folder: no(), export: no(), resume: None, reveal_path: None, folder: None }
    }
}

fn reason(text: &'static str) -> Availability {
    Err(text.into())
}

/// `original_exists`: the transcript Claude Code keeps is still there (a favorite may be all
/// that is left of it); `dir_exists`: the project folder is.
pub fn available(row: &SessionRow, original_exists: bool, dir_exists: bool) -> SessionActions {
    let transcript = match (row.reader, &row.transcript_path) {
        (Reader::Unsupported, _) => reason(UNSUPPORTED),
        (_, Some(_)) => Ok(()),
        (_, None) => reason(TRANSCRIPT_GONE),
    };
    let copy_id = if row.id_known { Ok(()) } else { reason(NO_ID) };
    let original = if original_exists { Ok(()) } else { reason(FAVORITE_ONLY) };
    let resumable = transcript.clone().and(copy_id.clone()).and(original);
    let resume = resumable.as_ref().ok().and_then(|_| resume_command(&row.session_id, &row.project_path, dir_exists));
    SessionActions {
        favorite: transcript.clone(),
        // an id unfit for a command line has no command either
        copy_resume: if resume.is_some() { Ok(()) } else { resumable.and(reason(NO_ID)) },
        copy_id,
        reveal_path: transcript.is_ok().then(|| row.transcript_path.clone()).flatten(),
        reveal: transcript.clone(),
        open_folder: if dir_exists { Ok(()) } else { reason(NO_FOLDER) },
        folder: dir_exists.then(|| PathBuf::from(row.project_path.as_ref())),
        export: transcript,
        resume,
    }
}

/// What Codex thread `s` allows. `dir_exists`: its working directory is there; `rollout`: where
/// its rollout is now (`CodexDir::locate_rollout`), `None` when it is nowhere. Resume
/// requires a live rollout. Finder uses the snapshot directory for a favorite.
pub fn available_codex(s: &SessionSummary, dir_exists: bool, rollout: Option<PathBuf>, codex: &CodexDir) -> SessionActions {
    let command = codex_resume_command(s, dir_exists, codex).and_then(|command| if rollout.is_some() { Ok(command) } else { Err(ResumeBlocker::NoRecord) });
    let cwd = s.cwd.as_deref().filter(|c| !c.is_empty());
    let locator = s.locator();
    let reveal_path = locator.snapshot().and_then(|_| locator.reveal_path()).map(Path::to_path_buf).or(rollout);
    let reveal = match (&reveal_path, locator.carrier) {
        (Some(_), _) => Ok(()),
        (None, Carrier::History) => reason(CODEX_DELETED),
        (None, _) => reason(CODEX_NO_ROLLOUT),
    };
    let open_folder = match cwd {
        None => reason(CODEX_NO_CWD),
        Some(_) if !dir_exists => reason(NO_FOLDER),
        Some(_) => Ok(()),
    };
    let export: Availability = if locator.can_export() { Ok(()) } else { Err(locator.unreadable().map_or_else(|| UNSUPPORTED.into(), |why| why.reason()).into()) };
    SessionActions {
        favorite: export.clone(),
        copy_resume: command.as_ref().map(|_| ()).map_err(|blocker| blocker.reason().into()),
        copy_id: Ok(()),
        reveal,
        folder: open_folder.is_ok().then(|| cwd.map(PathBuf::from)).flatten(),
        open_folder,
        export,
        resume: command.ok(),
        reveal_path,
    }
}

/// What Antigravity conversation `s` allows, as things are on disk now: `dir_exists`, its
/// working directory is there; `has_conv_db`, agy's `conversations/<id>.db` still is (without it
/// `agy --resume` silently starts a new session); `transcript`, where its transcript log is now
/// (`AgyDir::locate_transcript`; a favorite's: its package's copy, when that is there). `agy` is
/// the root the row was read from: only agy's default root can be resumed. Every reason is
/// core's, in Antigravity's words (C6).
pub fn available_agy(s: &SessionSummary, dir_exists: bool, has_conv_db: bool, transcript: Option<PathBuf>, agy: &AgyDir) -> SessionActions {
    // core's order of reasons (deleted, recorded blocker, no database, id, root) on the database
    // as it is now: one gone since the scan blocks as one the scan found missing
    let mut now = s.clone();
    if let Some(facts) = now.agy.as_mut() {
        facts.has_conv_db &= has_conv_db;
    }
    let command = agy_resume_command(&now, dir_exists, agy);
    let locator = s.locator();
    let cwd = s.cwd.as_deref().filter(|c| !c.is_empty());
    // a favorite's snapshot (P2), else the conversation's own log; never the shared state database
    let transcript_now = transcript.is_some();
    let reveal_path = locator.snapshot().map(|snapshot| snapshot.path.clone()).or(transcript);
    let recorded = s.agy.as_ref().is_some_and(|a| a.transcript_path.is_some());
    let reveal = match (&reveal_path, locator.carrier) {
        (Some(_), _) => Ok(()),
        (None, Carrier::History) => Err(Unreadable::Deleted.reason_for(Provider::Agy).into()),
        (None, _) if recorded => Err(Unreadable::Gone.reason_for(Provider::Agy).into()),
        (None, _) => Err(Unreadable::NoTranscript.reason_for(Provider::Agy).into()),
    };
    let open_folder = match cwd {
        None => reason(AGY_NO_CWD),
        Some(_) if !dir_exists => reason(NO_FOLDER),
        Some(_) => Ok(()),
    };
    // the log the scan found, while a log is there now; without one, why (core's reason)
    let export = match locator.export_source() {
        Some(_) if transcript_now => Ok(()),
        Some(_) => Err(Unreadable::Gone.reason_for(Provider::Agy).into()),
        None => Err(locator.unreadable_reason().unwrap_or_else(|| UNSUPPORTED.to_string()).into()),
    };
    // a favorite can always be taken out; a conversation is saved from its log as it is now
    let favorite = if s.favorite { Ok(()) } else { export.clone() };
    SessionActions {
        favorite,
        copy_resume: command.as_ref().map(|_| ()).map_err(|blocker| blocker.reason_for(Provider::Agy).into()),
        copy_id: Ok(()),
        reveal,
        folder: open_folder.is_ok().then(|| cwd.map(PathBuf::from)).flatten(),
        open_folder,
        export,
        resume: command.ok(),
        reveal_path,
    }
}

/// `available` (or `available_codex`, `available_agy`) for a row as things are on disk now.
pub fn check(row: &SessionRow, claude: &ClaudeDir, codex: &CodexDir, agy: &AgyDir) -> SessionActions {
    if let Some(s) = &row.agy {
        let dir_exists = s.cwd.as_deref().map(Path::new).is_some_and(|d| d.is_absolute() && d.is_dir());
        let id = s.id.native();
        let transcript = match s.favorite {
            true => s.locator().agy_log().filter(|log| log.is_file()).map(Path::to_path_buf),
            false => agy.locate_transcript(id),
        };
        return available_agy(s, dir_exists, agy.has_conv_db(id), transcript, agy);
    }
    if let Some(s) = &row.codex {
        let dir_exists = s.cwd.as_deref().map(Path::new).is_some_and(|d| d.is_absolute() && d.is_dir());
        // looked for again only when the scan had one: a thread it found none for (deleted, or
        // never written) would walk both rollout trees on every selection; the next scan
        // finds a rollout that turns up
        let recorded = s.codex.as_ref().and_then(|t| t.rollout.as_deref());
        let rollout = recorded.and_then(|recorded| codex.locate_rollout(s.id.native(), Some(recorded))).map(|(path, _)| path);
        return available_codex(s, dir_exists, rollout, codex);
    }
    let dir = Path::new(row.project_path.as_ref());
    let dir_exists = dir.is_absolute() && dir.is_dir();
    let original_exists = !row.favorite || favorites::original_exists(claude, row.encoded_dir.as_deref().unwrap_or_default(), &row.session_id);
    available(row, original_exists, dir_exists)
}

/// `<project>-<first 8 of the id>.txt`.
pub fn export_name(row: &SessionRow) -> String {
    let project: String = row.project.chars().map(|c| if matches!(c, '/' | '\\' | ':') || c.is_control() { '-' } else { c }).collect();
    let short: String = row.id.chars().take(8).collect();
    format!("{project}-{short}.txt")
}

// Each acts on the session with `id`, or on the selected one when it is `None`: the context
// menu names the row it was opened on, the shortcuts and the header buttons mean the selection.
// A menu looks its shortcut up by action equality, so `Some(..)` items draw their hint themselves.

#[derive(Clone, Debug, PartialEq, serde::Deserialize, gpui_kit::Action)]
#[action(namespace = app, no_json)]
pub struct CopySessionId {
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, gpui_kit::Action)]
#[action(namespace = app, no_json)]
pub struct CopyResume {
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, gpui_kit::Action)]
#[action(namespace = app, no_json)]
pub struct RevealTranscript {
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, gpui_kit::Action)]
#[action(namespace = app, no_json)]
pub struct OpenProjectFolder {
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, gpui_kit::Action)]
#[action(namespace = app, no_json)]
pub struct ExportTranscript {
    pub id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, gpui_kit::Action)]
#[action(namespace = app, no_json)]
pub struct HideProject {
    pub id: Option<String>,
}

impl AppRoot {
    /// The row an action is for, with what it allows as things are on disk now.
    pub(crate) fn action_target(&self, id: Option<&str>, cx: &App) -> Option<(Arc<SessionRow>, SessionActions)> {
        let row = match id {
            Some(id) => self.table.read(cx).delegate().rows.iter().find(|r| r.id == id).cloned(),
            None => self.selected.clone(),
        }?;
        let actions = check(&row, &self.claude, &self.codex, &self.agy);
        Some((row, actions))
    }

    /// Run `act` if `allowed` says the session allows it; otherwise say why it does not and do nothing.
    fn run_action(
        &mut self,
        id: Option<&str>,
        allowed: fn(&SessionActions) -> &Availability,
        window: &mut Window,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut Self, &SessionRow, &SessionActions, &mut Window, &mut Context<Self>),
    ) {
        let Some((row, actions)) = self.action_target(id, cx) else { return };
        match allowed(&actions) {
            Ok(()) => act(self, &row, &actions, window, cx),
            Err(reason) => {
                #[cfg(test)]
                self.notices.push(reason.clone());
                window.push_notification(reason.clone(), cx)
            }
        }
    }

    pub(crate) fn copy_session_id(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.run_action(id, |a| &a.copy_id, window, cx, |_, row, _, window, cx| {
            // the id the client knows the session by: a Codex thread's without `codex:`
            cx.write_to_clipboard(ClipboardItem::new_string(row.session_id.native().to_string()));
            window.push_notification("已复制 session ID", cx);
        });
    }

    pub(crate) fn copy_resume(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.run_action(id, |a| &a.copy_resume, window, cx, |_, _, actions, window, cx| {
            if let Some(command) = &actions.resume {
                cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                window.push_notification("已复制 resume 命令", cx);
            }
        });
    }

    /// Select the transcript in Finder: the favorite copy for a favorite, a Codex thread's
    /// rollout where it is now, an agy conversation's transcript log.
    pub(crate) fn reveal_transcript(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.run_action(id, |a| &a.reveal, window, cx, |this, _, actions, _, cx| {
            if let Some(path) = &actions.reveal_path {
                this.hand_to_finder(path, true, cx);
            }
        });
    }

    pub(crate) fn open_project_folder(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.run_action(id, |a| &a.open_folder, window, cx, |this, _, actions, _, cx| {
            if let Some(folder) = &actions.folder {
                this.hand_to_finder(folder, false, cx);
            }
        });
    }

    /// Select `path` in Finder (`reveal`) or open it. The test platform has neither: tests read
    /// what would have been handed over from `handed_to_finder`.
    fn hand_to_finder(&mut self, path: &Path, reveal: bool, cx: &mut Context<Self>) {
        #[cfg(test)]
        {
            let _ = cx;
            self.handed_to_finder.push((path.to_path_buf(), reveal));
        }
        #[cfg(not(test))]
        match reveal {
            true => cx.reveal_path(path),
            false => cx.open_with_system(path),
        }
    }

    /// Ask where to save (in the folder of the last export of this run, at first Downloads), then
    /// have the reader thread write it; `exported` reports back.
    pub(crate) fn export_transcript(&mut self, id: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.export_transcript_to(id, None, window, cx);
    }

    pub(crate) fn export_transcript_to(&mut self, id: Option<&str>, destination: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.run_action(id, |a| &a.export, window, cx, |this, row, _, window, cx| {
            let Some(src) = export_source(row) else { return };
            let session_id = row.session_id.clone();
            if let Some(dest) = destination {
                this.store.export(session_id, src, dest);
                return;
            }
            let dir = this.last_export_dir.clone().unwrap_or_else(default_export_dir);
            let answer = cx.prompt_for_new_path(&dir, Some(&export_name(row)));
            cx.spawn_in(window, async move |this, cx| {
                let picked = answer.await;
                this.update_in(cx, |this, window, cx| {
                    match picked {
                        Ok(Ok(Some(dest))) => {
                            this.last_export_dir = dest.parent().map(Path::to_path_buf);
                            this.store.export(session_id, src, dest);
                        }
                        Ok(Err(error)) => window.push_notification(format!("{error}"), cx),
                        _ => {}
                    }
                    this.focus_view(window, cx);
                })
                .ok();
            })
            .detach();
        });
    }

    pub(crate) fn exported(&mut self, dest: &Path, result: Result<usize, String>, window: &mut Window, cx: &mut Context<Self>) {
        let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let message = match result {
            Ok(0) => format!("已导出 {name}"),
            Ok(skipped) => format!("已导出 {name}，有 {skipped} 行无法解析，已跳过"),
            Err(error) => format!("导出失败：{error}"),
        };
        window.push_notification(message, cx);
    }

    /// What View › Hide Project of Selected Session does, for any row.
    pub(crate) fn hide_project_of(&mut self, id: Option<&str>, cx: &mut Context<Self>) {
        if let Some((row, _)) = self.action_target(id, cx) {
            self.hide_project(row.project_key.clone(), cx);
        }
    }
}

pub(crate) fn export_source(row: &SessionRow) -> Option<ExportSource> {
    if let Some(summary) = row.codex.as_ref().or(row.agy.as_ref()) {
        return summary.locator().export_source();
    }
    match row.reader {
        Reader::Transcript => row.transcript_path.clone().map(ExportSource::Transcript),
        _ => None,
    }
}

/// Where a saved export goes when nothing was exported yet in this run.
pub fn default_export_dir() -> PathBuf {
    home_dir().join("Downloads")
}

#[cfg(test)]
mod tests {
    // `gpui_kit::*` exports gpui's own `test` attribute; name the standard one explicitly.
    use core::prelude::v1::test;

    use agent_session_core::model::{SessionId, SessionSummary};

    use super::*;

    use crate::model::tests::{agy_deleted_summary, agy_summary, builtin_row, codex_history_summary, codex_summary, summary};

    const ID: &str = "11111111-aaaa-4bbb-8ccc-000000000001";

    /// An agy root that is not there: `check` on Claude's and Codex's rows never looks at it.
    fn no_agy() -> AgyDir {
        AgyDir::new("/nonexistent/agy-root-of-actions-tests").with_home(Path::new("/nonexistent/home"))
    }

    fn transcript_row() -> SessionRow {
        builtin_row(&summary(ID, "/Users/me/Code/alpha", 5000))
    }

    fn favorite_row() -> SessionRow {
        let mut s = summary(ID, "/Users/me/Code/alpha", 5000);
        s.favorite = true;
        builtin_row(&s)
    }

    fn history_row(id: &str, id_known: bool) -> SessionRow {
        builtin_row(&SessionSummary::history(id, id_known, "-Users-me-Code-alpha", "/Users/me/Code/alpha"))
    }

    /// (favorite, copy_resume, copy_id, reveal, open_folder, export) that can run.
    fn enabled(a: &SessionActions) -> [bool; 6] {
        [&a.favorite, &a.copy_resume, &a.copy_id, &a.reveal, &a.open_folder, &a.export].map(|x| x.is_ok())
    }

    #[test]
    fn the_resume_command_changes_into_the_project_folder() {
        assert_eq!(resume_command(&SessionId::claude(ID), "/Users/me/Code/alpha", true).as_deref(), Some("cd '/Users/me/Code/alpha' && claude --resume 11111111-aaaa-4bbb-8ccc-000000000001"));
        let a = available(&transcript_row(), true, true);
        assert_eq!(enabled(&a), [true; 6]);
        assert_eq!(a.resume, resume_command(&SessionId::claude(ID), "/Users/me/Code/alpha", true));
    }

    #[test]
    fn the_resume_command_quotes_a_path_with_spaces() {
        assert_eq!(resume_command(&SessionId::claude(ID), "/Users/me/My Code/中文 项目", true).as_deref(), Some(format!("cd '/Users/me/My Code/中文 项目' && claude --resume {ID}").as_str()));
        assert_eq!(
            resume_command(&SessionId::claude(ID), "/Users/me/O'Brien $HOME `x`", true).as_deref(),
            Some(format!(r"cd '/Users/me/O'\''Brien $HOME `x`' && claude --resume {ID}").as_str()),
            "a quote inside the path closes, escapes and reopens; $ and backticks stay literal"
        );
        assert_eq!(resume_command(&SessionId::claude("1111; rm -rf x"), "/p", true), None, "an id that is not a plain session id is never put on a command line");
    }

    #[test]
    fn the_resume_command_without_a_project_folder_follows_step_0() {
        // Claude Code (2.1.223+) finds a session id in any project, so it resumes from wherever
        // the terminal is (kb/sessions/2026-10-27-asm-m4b-resume.md)
        assert_eq!(resume_command(&SessionId::claude(ID), "/missing/project", false), Some(format!("claude --resume {ID}")));
    }

    fn no(text: &str) -> Availability {
        Err(text.to_string().into())
    }

    const THREAD: &str = "019a0001-c0de-7000-8000-000000000001";
    const ROLLOUT: &str = "/codex/sessions/2026/11/20/rollout-2026-11-20T10-00-00-019a0001-c0de-7000-8000-000000000001.jsonl";

    fn codex_dir() -> CodexDir {
        CodexDir::new("/Users/me/.codex").with_home(Path::new("/Users/me"))
    }

    /// A Codex thread in `/Users/me/My Code/O'Brien`, as the index has it.
    fn thread() -> SessionSummary {
        codex_summary(THREAD, Some("/Users/me/My Code/O'Brien"), 5000)
    }

    /// A Codex thread that can be resumed: its working directory there, its rollout found. The
    /// command names the thread by its own id in its own directory, quoted.
    #[test]
    fn a_codex_thread_resumes_in_its_working_directory_quoted() {
        let a = available_codex(&thread(), true, Some(ROLLOUT.into()), &codex_dir());
        assert_eq!(enabled(&a), [true, true, true, true, true, true]);
        assert_eq!(a.resume.as_deref(), Some(r"codex resume -C '/Users/me/My Code/O'\''Brien' 019a0001-c0de-7000-8000-000000000001"));
        assert_eq!(a.reveal_path.as_deref(), Some(Path::new(ROLLOUT)), "Finder shows the rollout where it is now");
        assert_eq!(a.folder.as_deref(), Some(Path::new("/Users/me/My Code/O'Brien")), "the project folder is the working directory");
        assert_eq!((a.export, a.favorite), (Ok(()), Ok(())));
        // a Codex home of its own is named on the command line
        let other = available_codex(&thread(), true, Some(ROLLOUT.into()), &CodexDir::new("/tmp/codex home").with_home(Path::new("/Users/me")));
        assert!(other.resume.unwrap().starts_with("CODEX_HOME='/tmp/codex home' codex resume -C "));
    }

    #[test]
    fn a_codex_history_view_can_export_without_a_rollout_to_reveal() {
        let mut thread = thread();
        let a = available_codex(&thread, true, None, &codex_dir());
        assert_eq!(a.export, Ok(()));
        assert_eq!(a.reveal, no(CODEX_NO_ROLLOUT));
        assert!(a.reveal_path.is_none());
        thread.codex.as_mut().unwrap().in_history_db = false;
        let a = available_codex(&thread, true, None, &codex_dir());
        assert_eq!(a.export, no(&agent_session_core::model::Unreadable::NotInHistory.reason()));
    }

    /// Each reason a Codex thread cannot be resumed greys Copy resume out with core's reason;
    /// the rest of its actions do not depend on it.
    #[test]
    fn a_codex_thread_that_cannot_be_resumed_says_why() {
        use agent_session_core::model::ResumeBlocker;
        let dir = codex_dir();
        let gone = available_codex(&thread(), false, Some(ROLLOUT.into()), &dir);
        assert_eq!(gone.copy_resume, no(&ResumeBlocker::DirectoryGone.reason()));
        assert_eq!(gone.open_folder, no(NO_FOLDER));
        assert_eq!(enabled(&gone), [true, false, true, true, false, true]);

        let mut no_cwd = thread();
        no_cwd.cwd = None;
        let a = available_codex(&no_cwd, false, Some(ROLLOUT.into()), &dir);
        assert_eq!((a.copy_resume, a.open_folder), (no(&ResumeBlocker::NoDirectory.reason()), no(CODEX_NO_CWD)));

        let mut fork = thread();
        let ancestor = "019a0009-c0de-7000-8000-000000000009".to_string();
        fork.codex.as_mut().unwrap().resume_blocker = Some(ResumeBlocker::ForkAncestorMissing { ancestor: ancestor.clone() });
        let a = available_codex(&fork, true, Some(ROLLOUT.into()), &dir);
        assert_eq!(a.copy_resume, no(&ResumeBlocker::ForkAncestorMissing { ancestor }.reason()));
        assert_eq!(enabled(&a), [true, false, true, true, true, true], "Finder, the folder and export still work");

        let mut no_record = thread();
        no_record.codex.as_mut().unwrap().resume_blocker = Some(ResumeBlocker::NoRecord);
        let a = available_codex(&no_record, true, None, &dir);
        assert_eq!((a.copy_resume, a.reveal), (no(&ResumeBlocker::NoRecord.reason()), no(CODEX_NO_ROLLOUT)));

        let mut odd = thread();
        odd.id = SessionId::codex("019a; rm -rf x");
        assert_eq!(available_codex(&odd, true, None, &dir).copy_resume, no(&ResumeBlocker::NotAThreadId.reason()));
        assert!([gone.resume, a.resume].iter().all(Option::is_none));
    }

    /// A thread Codex deleted: its prompts are all that is left. Only its id can be copied; a
    /// working directory the ledger kept still opens.
    #[test]
    fn a_thread_codex_deleted_can_copy_its_id_only() {
        use agent_session_core::model::ResumeBlocker;
        let a = available_codex(&codex_history_summary(THREAD, 5000), false, None, &codex_dir());
        assert_eq!(enabled(&a), [false, false, true, false, false, false]);
        assert_eq!(a.copy_resume, no(&ResumeBlocker::Deleted.reason()));
        assert_eq!(a.reveal, no(CODEX_DELETED));
        assert_eq!(a.open_folder, no(CODEX_NO_CWD));
    }

    /// `check` stats the working directory and looks the rollout up again: Codex compresses and
    /// moves it, so the path the scan recorded may be gone while the file is still there.
    #[test]
    fn check_finds_a_codex_rollout_again_where_codex_moved_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("codex");
        let cwd = dir.path().join("My Code").join("O'Brien");
        std::fs::create_dir_all(&cwd).unwrap();
        let recorded = home.join("sessions/2026/11/20").join(format!("rollout-2026-11-20T10-00-00-{THREAD}.jsonl"));
        let compressed = PathBuf::from(format!("{}.zst", recorded.display()));
        std::fs::create_dir_all(recorded.parent().unwrap()).unwrap();
        std::fs::write(&compressed, b"").unwrap();
        let mut s = codex_summary(THREAD, cwd.to_str(), 5000);
        s.codex.as_mut().unwrap().rollout = Some(recorded);
        let row = builtin_row(&s);
        let claude = ClaudeDir::new(dir.path().join("claude"));
        let codex = CodexDir::new(&home);

        let a = check(&row, &claude, &codex, &no_agy());
        assert_eq!(enabled(&a), [true, true, true, true, true, true]);
        assert_eq!(a.reveal_path, Some(compressed.clone()));
        assert!(a.resume.unwrap().contains(&format!("-C '{}'", cwd.display().to_string().replace('\'', r"'\''"))));

        std::fs::remove_file(&compressed).unwrap();
        std::fs::remove_dir(&cwd).unwrap();
        let a = check(&row, &claude, &codex, &no_agy());
        assert_eq!(a.reveal, no(CODEX_NO_ROLLOUT));
        assert_eq!(a.copy_resume, no(&agent_session_core::model::ResumeBlocker::DirectoryGone.reason()));
        assert_eq!(a.open_folder, no(NO_FOLDER));
    }

    /// A3: the check that finds the rollout gone (the scan still had it) greys Copy resume out
    /// with `NoRecord`, as it greys Finder out: no command for a thread Codex cannot resume.
    /// A reason core gave stays (Deleted, a missing fork ancestor); a rollout Codex archived or
    /// compressed is found again and the thread still resumes.
    #[test]
    fn a_rollout_gone_since_the_scan_takes_the_resume_command_away() {
        use agent_session_core::model::ResumeBlocker;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("codex");
        let cwd = dir.path().join("My Code").join("O'Brien");
        std::fs::create_dir_all(&cwd).unwrap();
        let recorded = home.join("sessions/2026/11/20").join(format!("rollout-2026-11-20T10-00-00-{THREAD}.jsonl"));
        std::fs::create_dir_all(recorded.parent().unwrap()).unwrap();
        std::fs::write(&recorded, b"").unwrap();
        let mut s = codex_summary(THREAD, cwd.to_str(), 5000);
        s.codex.as_mut().unwrap().rollout = Some(recorded.clone());
        let row = builtin_row(&s);
        let (claude, codex) = (ClaudeDir::new(dir.path().join("claude")), CodexDir::new(&home));
        assert!(check(&row, &claude, &codex, &no_agy()).resume.is_some());

        // archived, then compressed there: found, still resumable
        let archived = home.join("archived_sessions").join(recorded.file_name().unwrap());
        std::fs::create_dir_all(archived.parent().unwrap()).unwrap();
        std::fs::rename(&recorded, &archived).unwrap();
        let a = check(&row, &claude, &codex, &no_agy());
        assert_eq!((a.reveal_path.as_ref(), a.copy_resume.is_ok()), (Some(&archived), true));
        let zst = PathBuf::from(format!("{}.zst", archived.display()));
        std::fs::rename(&archived, &zst).unwrap();
        assert_eq!(check(&row, &claude, &codex, &no_agy()).copy_resume, Ok(()));

        std::fs::remove_file(&zst).unwrap();
        let a = check(&row, &claude, &codex, &no_agy());
        assert_eq!((a.reveal.clone(), a.copy_resume.clone()), (no(CODEX_NO_ROLLOUT), no(&ResumeBlocker::NoRecord.reason())));
        assert_eq!((a.resume, a.open_folder), (None, Ok(())), "its folder is still there");

        // core's own reasons are the more precise ones and stay
        let mut fork = s.clone();
        let ancestor = "019a0009-c0de-7000-8000-000000000009".to_string();
        fork.codex.as_mut().unwrap().resume_blocker = Some(ResumeBlocker::ForkAncestorMissing { ancestor: ancestor.clone() });
        assert_eq!(check(&builtin_row(&fork), &claude, &codex, &no_agy()).copy_resume, no(&ResumeBlocker::ForkAncestorMissing { ancestor }.reason()));
        let gone = builtin_row(&codex_history_summary(THREAD, 5000));
        assert_eq!(check(&gone, &claude, &codex, &no_agy()).copy_resume, no(&ResumeBlocker::Deleted.reason()));
    }

    const CONV: &str = "a1000001-a999-4000-8000-000000000001";
    const QUOTED: &str = "/Users/me/My Code/O'Brien";
    const LOG: &str = "/Users/me/.gemini/antigravity-cli/brain/a1000001-a999-4000-8000-000000000001/.system_generated/logs/transcript_full.jsonl";

    /// agy's default root of user `/Users/me`: the only one `agy --resume` reads.
    fn default_agy() -> AgyDir {
        AgyDir::new("/Users/me/.gemini/antigravity-cli").with_home(Path::new("/Users/me"))
    }

    fn conversation() -> SessionSummary {
        agy_summary(CONV, Some(QUOTED), 5000)
    }

    fn agy_reason(blocker: ResumeBlocker) -> Availability {
        Err(blocker.reason_for(Provider::Agy).into())
    }

    /// S3: a conversation of the default root with its database: the command changes into its
    /// one workspace, quoted; Finder shows its transcript log, never the shared state database;
    /// it exports its log (agy-p2-app) and can be made a favorite from it (agy-p2-fav).
    #[test]
    fn an_agy_conversation_resumes_in_its_workspace_quoted_and_finder_shows_its_log() {
        let a = available_agy(&conversation(), true, true, Some(LOG.into()), &default_agy());
        assert_eq!(enabled(&a), [true, true, true, true, true, true]);
        assert_eq!(a.resume.as_deref(), Some(r"cd '/Users/me/My Code/O'\''Brien' && agy --resume a1000001-a999-4000-8000-000000000001"));
        assert_eq!(a.reveal_path.as_deref(), Some(Path::new(LOG)));
        assert_ne!(a.reveal_path, Some(default_agy().summary_db()), "never the database every conversation shares");
        assert_eq!(a.folder.as_deref(), Some(Path::new(QUOTED)));
        assert_eq!(a.favorite, Ok(()));
        assert_eq!(export_source(&builtin_row(&conversation())), Some(ExportSource::Agy(PathBuf::from(format!("/agy/brain/{CONV}/.system_generated/logs/transcript_full.jsonl")))));
        // a working directory gone, or two workspaces: the command alone, no `cd`
        let gone = available_agy(&conversation(), false, true, Some(LOG.into()), &default_agy());
        assert_eq!((gone.resume.as_deref(), gone.open_folder.clone()), (Some("agy --resume a1000001-a999-4000-8000-000000000001"), no(NO_FOLDER)));
        let mut two = conversation();
        two.agy.as_mut().unwrap().workspaces.push("/Users/me/Code/beta".into());
        assert_eq!(available_agy(&two, true, true, Some(LOG.into()), &default_agy()).resume.as_deref(), Some("agy --resume a1000001-a999-4000-8000-000000000001"));
    }

    /// S3: what keeps an agy conversation from being resumed greys Copy resume out with core's
    /// reason in Antigravity's words; its other actions do not depend on it.
    #[test]
    fn an_agy_conversation_that_cannot_be_resumed_says_why_in_antigravity_s_words() {
        // another root than agy's default: agy cannot be pointed at it
        let custom = AgyDir::new("/tmp/agy copy").with_home(Path::new("/Users/me"));
        let a = available_agy(&conversation(), true, true, Some(LOG.into()), &custom);
        assert_eq!((a.copy_resume.clone(), a.resume.clone()), (agy_reason(ResumeBlocker::NotDefaultRoot), None));
        assert_eq!(enabled(&a), [true, false, true, true, true, true]);

        // its conversation database: missing at the scan, or gone since
        let mut no_db = conversation();
        no_db.agy.as_mut().unwrap().has_conv_db = false;
        assert_eq!(available_agy(&no_db, true, false, Some(LOG.into()), &default_agy()).copy_resume, agy_reason(ResumeBlocker::NoRecord));
        let since = available_agy(&conversation(), true, false, Some(LOG.into()), &default_agy());
        assert_eq!((since.copy_resume, since.resume, since.reveal), (agy_reason(ResumeBlocker::NoRecord), None, Ok(())));

        // an id that is no UUID never reaches a command line
        let mut odd = conversation();
        odd.id = agent_session_core::model::SessionId::agy("a1; rm -rf x");
        assert_eq!(available_agy(&odd, true, true, None, &default_agy()).copy_resume, agy_reason(ResumeBlocker::NotAThreadId));

        // no workspace recorded: no folder, the command without `cd`
        let mut no_cwd = conversation();
        no_cwd.cwd = None;
        no_cwd.agy.as_mut().unwrap().workspaces.clear();
        let a = available_agy(&no_cwd, false, true, Some(LOG.into()), &default_agy());
        assert_eq!((a.open_folder, a.resume.as_deref()), (no(AGY_NO_CWD), Some("agy --resume a1000001-a999-4000-8000-000000000001")));

        for reason in [ResumeBlocker::NotDefaultRoot, ResumeBlocker::NoRecord, ResumeBlocker::NotAThreadId, ResumeBlocker::Deleted] {
            let text = reason.reason_for(Provider::Agy);
            assert!(!text.contains("Codex") && !text.contains("thread"), "{text}");
        }
    }

    /// S5: a conversation Antigravity deleted (a history row): only its id can be copied and a
    /// workspace the ledger kept still opens; Finder and resume say it was deleted. A
    /// conversation without a transcript log, or whose log is gone since the scan, says so.
    #[test]
    fn a_deleted_agy_conversation_can_copy_its_id_and_open_its_folder_only() {
        use agent_session_core::model::Unreadable;
        let deleted = agy_deleted_summary(CONV, Some(QUOTED), 5000);
        let a = available_agy(&deleted, true, false, None, &default_agy());
        assert_eq!(enabled(&a), [false, false, true, false, true, false]);
        assert_eq!(a.copy_resume, agy_reason(ResumeBlocker::Deleted));
        assert_eq!(a.reveal, no(&Unreadable::Deleted.reason_for(Provider::Agy)));
        assert_eq!(a.export, no(&Unreadable::Deleted.reason_for(Provider::Agy)));
        assert_eq!(a.favorite, a.export, "nothing to save it from, and why");
        let never_seen = agy_deleted_summary(CONV, None, 5000);
        assert_eq!(available_agy(&never_seen, false, false, None, &default_agy()).open_folder, no(AGY_NO_CWD));

        let mut no_log = conversation();
        no_log.agy.as_mut().unwrap().transcript_path = None;
        no_log.file_path = None;
        let a = available_agy(&no_log, true, true, None, &default_agy());
        assert_eq!((a.reveal.clone(), a.export.clone()), (no(&Unreadable::NoTranscript.reason_for(Provider::Agy)), no(&Unreadable::NoTranscript.reason_for(Provider::Agy))));
        assert!(a.copy_resume.is_ok(), "a conversation without a log still resumes");
        let a = available_agy(&conversation(), true, true, None, &default_agy());
        assert_eq!(a.reveal, no(&Unreadable::Gone.reason_for(Provider::Agy)));
        assert_eq!(a.export, no(&Unreadable::Gone.reason_for(Provider::Agy)), "a log gone since the scan exports nothing");

        // agy deleted the conversation but not its log (C8): it exports what is left
        let mut kept = agy_deleted_summary(CONV, Some(QUOTED), 5000);
        kept.agy.as_mut().unwrap().transcript_path = Some(LOG.into());
        let a = available_agy(&kept, true, false, Some(LOG.into()), &default_agy());
        assert_eq!((a.export.clone(), a.reveal.clone()), (Ok(()), Ok(())));
        assert_eq!(export_source(&builtin_row(&kept)), Some(ExportSource::Agy(LOG.into())));
        // only its follow-up prompts in history.jsonl: nothing to export, and why
        let mut prompts = no_log.clone();
        prompts.agy.as_mut().unwrap().input_history = true;
        assert_eq!(available_agy(&prompts, true, true, None, &default_agy()).export, no(&Unreadable::NoTranscript.reason_for(Provider::Agy)));
        assert_eq!(export_source(&builtin_row(&prompts)), None);
    }

    /// `check` looks at agy's files as they are now: the workspace, the conversation database,
    /// the transcript log (`transcript_full.jsonl`, else `transcript.jsonl`); never at the shared
    /// state database, which is there for every conversation.
    #[test]
    fn check_looks_at_an_agy_conversation_s_database_and_log_as_they_are_now() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let agy = AgyDir::new(home.join(".gemini/antigravity-cli")).with_home(&home);
        assert!(agy.is_default());
        let cwd = dir.path().join("My Code").join("O'Brien");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(agy.conversations_dir()).unwrap();
        std::fs::write(agy.conv_db(CONV), b"").unwrap();
        std::fs::write(agy.summary_db(), b"").unwrap();
        let logs = agy.brain_session_dir(CONV).join(".system_generated/logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("transcript.jsonl"), b"").unwrap();
        let row = builtin_row(&agy_summary(CONV, cwd.to_str(), 5000));
        let (claude, codex) = (ClaudeDir::new(dir.path().join("claude")), CodexDir::new(dir.path().join("codex")));

        let a = check(&row, &claude, &codex, &agy);
        assert_eq!(enabled(&a), [true, true, true, true, true, true]);
        assert_eq!(a.reveal_path, Some(logs.join("transcript.jsonl")));
        assert!(a.resume.unwrap().starts_with(&format!("cd '{}' && agy --resume ", cwd.display().to_string().replace('\'', r"'\''"))));
        std::fs::write(logs.join("transcript_full.jsonl"), b"").unwrap();
        assert_eq!(check(&row, &claude, &codex, &agy).reveal_path, Some(logs.join("transcript_full.jsonl")), "the full log first");

        std::fs::remove_file(agy.conv_db(CONV)).unwrap();
        std::fs::remove_dir_all(agy.brain_session_dir(CONV)).unwrap();
        std::fs::remove_dir(&cwd).unwrap();
        let a = check(&row, &claude, &codex, &agy);
        assert_eq!(a.copy_resume, agy_reason(ResumeBlocker::NoRecord));
        assert_eq!(a.reveal_path, None, "not the summary database, which is still there");
        assert_eq!(a.export, no(&Unreadable::Gone.reason_for(Provider::Agy)), "its log is gone now");
        assert_eq!(a.open_folder, no(NO_FOLDER));
        assert_eq!(a.favorite, a.export, "nothing to save it from now");
    }

    /// A favorite of an agy conversation (agy-p2-fav) exports its package's copy of the log and
    /// shows its package in Finder, also once agy has cleaned the conversation up; it can always
    /// be taken out of the favorites. A copy gone from the package exports nothing.
    #[test]
    fn an_agy_favorite_exports_its_own_copy_and_can_always_be_taken_out() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let agy = AgyDir::new(home.join(".gemini/antigravity-cli")).with_home(&home);
        let package = dir.path().join("favorites/agy").join(CONV);
        std::fs::create_dir_all(&package).unwrap();
        let copy = package.join("transcript_full.jsonl");
        std::fs::write(&copy, b"").unwrap();
        let mut s = agy_summary(CONV, None, 5000);
        s.favorite = true;
        s.file_path = Some(copy.clone());
        let facts = s.agy.as_mut().unwrap();
        facts.transcript_path = Some(copy.clone());
        facts.snapshot = Some(agent_session_core::model::SnapshotRef { path: package.clone(), generation: "g1".into() });
        facts.has_conv_db = false;
        facts.resume_blocker = Some(ResumeBlocker::Deleted);
        let row = builtin_row(&s);
        let (claude, codex) = (ClaudeDir::new(dir.path().join("claude")), CodexDir::new(dir.path().join("codex")));

        let a = check(&row, &claude, &codex, &agy);
        assert_eq!(enabled(&a), [true, false, true, true, false, true]);
        assert_eq!(a.reveal_path.as_deref(), Some(package.as_path()), "the package, not agy's (cleaned up) folder");
        assert_eq!(export_source(&row), Some(ExportSource::Agy(copy.clone())));
        assert_eq!(a.copy_resume, agy_reason(ResumeBlocker::Deleted));
        std::fs::remove_file(&copy).unwrap();
        let a = check(&row, &claude, &codex, &agy);
        assert_eq!((a.export, a.favorite), (no(&Unreadable::Gone.reason_for(Provider::Agy)), Ok(())));
    }

    #[test]
    fn a_history_session_can_copy_its_id_and_open_its_folder_only() {
        let a = available(&history_row("44444444-aaaa-4bbb-8ccc-000000000004", true), true, true);
        assert_eq!(enabled(&a), [false, false, true, false, true, false]);
        for reason in [a.favorite, a.copy_resume, a.reveal, a.export] {
            assert_eq!(reason, no(TRANSCRIPT_GONE));
        }
        assert_eq!(a.resume, None);
    }

    #[test]
    fn a_session_without_an_id_can_only_open_its_folder() {
        let a = available(&history_row("history:-Users-me-Code-alpha:1748736000000", false), true, true);
        assert_eq!(enabled(&a), [false, false, false, false, true, false]);
        assert_eq!(a.copy_id, no(NO_ID));
        assert_eq!(a.copy_resume, no(TRANSCRIPT_GONE));
        assert_eq!(a.resume, None);
    }

    #[test]
    fn a_favorite_whose_original_is_gone_cannot_be_resumed_but_can_be_exported() {
        let a = available(&favorite_row(), false, true);
        assert_eq!(enabled(&a), [true, false, true, true, true, true]);
        assert_eq!(a.copy_resume, no(FAVORITE_ONLY));
        assert_eq!(a.resume, None);
        let a = available(&favorite_row(), false, false);
        assert_eq!(a.copy_resume, no(FAVORITE_ONLY), "a missing folder does not make the copy resumable");
        assert_eq!(enabled(&available(&favorite_row(), true, true)), [true; 6], "with the original still there it is a session like any other");
    }

    #[test]
    fn a_missing_project_folder_disables_only_open_folder() {
        let a = available(&transcript_row(), true, false);
        assert_eq!(enabled(&a), [true, true, true, true, false, true]);
        assert_eq!(a.open_folder, no(NO_FOLDER));
        assert_eq!(a.resume, Some(format!("claude --resume {ID}")));
    }

    #[test]
    fn the_export_name_is_project_and_short_id() {
        assert_eq!(export_name(&transcript_row()), "alpha-11111111.txt");
        let odd = builtin_row(&summary(ID, "/Users/me/a:b\\c", 5000));
        assert_eq!(export_name(&odd), "a-b-c-11111111.txt", "no path separators in a file name");
    }

    #[test]
    fn check_looks_at_the_project_folder_and_at_the_original_of_a_favorite() {
        let dir = tempfile::tempdir().unwrap();
        let claude = ClaudeDir::new(dir.path().join("claude"));
        let project = dir.path().join("alpha");
        std::fs::create_dir_all(&project).unwrap();
        let mut s = summary(ID, project.to_str().unwrap(), 5000);
        let original = claude.projects_dir().join(s.encoded_dir.as_deref().unwrap()).join(format!("{ID}.jsonl"));
        std::fs::create_dir_all(original.parent().unwrap()).unwrap();
        std::fs::write(&original, "{}\n").unwrap();

        let codex = CodexDir::new(dir.path().join("codex"));
        let a = check(&builtin_row(&s), &claude, &codex, &no_agy());
        assert_eq!(enabled(&a), [true; 6]);
        assert_eq!(a.resume, resume_command(&SessionId::claude(ID), project.to_str().unwrap(), true));
        assert_eq!((a.reveal_path.as_deref(), a.folder.as_deref()), (Some(Path::new("/tmp/x.jsonl")), Some(project.as_path())));

        s.favorite = true;
        std::fs::remove_file(&original).unwrap();
        assert_eq!(check(&builtin_row(&s), &claude, &codex, &no_agy()).copy_resume, no(FAVORITE_ONLY));
        std::fs::remove_dir(&project).unwrap();
        assert_eq!(check(&builtin_row(&s), &claude, &codex, &no_agy()).open_folder, no(NO_FOLDER));
        s.project_path = Some("alpha".into());
        assert_eq!(check(&builtin_row(&s), &claude, &codex, &no_agy()).open_folder, no(NO_FOLDER), "a relative path is no folder");
    }
}
