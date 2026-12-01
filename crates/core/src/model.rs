//! Data types shared across the crate: one row per session, one row per searchable message.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The client that recorded a session. Claude Code is the only one indexed so far; Codex has no
/// producer yet (plan `2026-11-23-codex-integration`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
    Agy,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Agy => "agy",
        }
    }

    pub fn parse(s: &str) -> Option<Provider> {
        match s {
            "claude" => Some(Provider::Claude),
            "codex" => Some(Provider::Codex),
            "agy" => Some(Provider::Agy),
            _ => None,
        }
    }
}

/// Which session: its provider and the id that provider gave it. Two providers may use the same
/// native id; they are still two sessions.
///
/// The index, the usage ledger and the app's saved state key a session by its row key: Claude's
/// is the bare native id (so nothing stored before providers existed changes), another
/// provider's is `<provider>:<native id>`. Only commands for the client itself (resume) take
/// the native id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId {
    provider: Provider,
    /// The row key; the native id is its tail after the provider's prefix.
    key: String,
}

impl SessionId {
    /// Row keys of Codex threads start with this; no Claude session id does.
    pub const CODEX_PREFIX: &'static str = "codex:";
    /// Row keys of Antigravity CLI conversations start with this; no Claude session id does.
    pub const AGY_PREFIX: &'static str = "agy:";

    pub fn new(provider: Provider, native: impl Into<String>) -> SessionId {
        let native = native.into();
        let key = match provider {
            Provider::Claude => native,
            Provider::Codex => format!("{}{native}", Self::CODEX_PREFIX),
            Provider::Agy => format!("{}{native}", Self::AGY_PREFIX),
        };
        SessionId { provider, key }
    }

    pub fn claude(native: impl Into<String>) -> SessionId {
        Self::new(Provider::Claude, native)
    }

    pub fn codex(native: impl Into<String>) -> SessionId {
        Self::new(Provider::Codex, native)
    }

    pub fn agy(native: impl Into<String>) -> SessionId {
        Self::new(Provider::Agy, native)
    }

    /// The identity a row key stands for.
    pub fn from_row_key(key: &str) -> SessionId {
        let provider = if key.starts_with(Self::CODEX_PREFIX) {
            Provider::Codex
        } else if key.starts_with(Self::AGY_PREFIX) {
            Provider::Agy
        } else {
            Provider::Claude
        };
        SessionId { provider, key: key.to_string() }
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// The id the provider gave the session, for its own commands.
    pub fn native(&self) -> &str {
        match self.provider {
            Provider::Claude => &self.key,
            Provider::Codex => &self.key[Self::CODEX_PREFIX.len()..],
            Provider::Agy => &self.key[Self::AGY_PREFIX.len()..],
        }
    }

    /// What the index, the ledger and the saved state key the session by.
    pub fn row_key(&self) -> &str {
        &self.key
    }

    /// True for a native id Claude may use: one that does not read as another provider's row key.
    pub fn is_claude_native(native: &str) -> bool {
        !native.starts_with(Self::CODEX_PREFIX) && !native.starts_with(Self::AGY_PREFIX)
    }
}

impl std::fmt::Display for SessionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.key)
    }
}

impl Serialize for SessionId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.key)
    }
}

impl<'de> Deserialize<'de> for SessionId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<SessionId, D::Error> {
        Ok(SessionId::from_row_key(&String::deserialize(deserializer)?))
    }
}

/// Where a session row came from: a transcript file (it may be gone since, see
/// `SessionSummary::transcript_missing`), or only `history.jsonl`. Not the provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Origin {
    Transcript,
    History,
}

impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Transcript => "transcript",
            Origin::History => "history",
        }
    }

    pub fn parse(s: &str) -> Origin {
        if s == "history" { Origin::History } else { Origin::Transcript }
    }
}

/// What a session's content can be read from now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Carrier {
    /// The record file the client keeps.
    Transcript,
    /// The record file is the copy kept by favoriting (the original may or may not be there).
    Favorite,
    /// No record file: only the prompts in the input history (`history.jsonl`).
    History,
}

impl Carrier {
    pub fn as_str(self) -> &'static str {
        match self {
            Carrier::Transcript => "transcript",
            Carrier::Favorite => "favorite",
            Carrier::History => "history",
        }
    }
}

/// Whether a session can be resumed in its client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resumable {
    Yes,
    /// Only while the original record file is there: the favorite copy alone is not enough.
    IfOriginalExists,
    No,
}

/// What reads a session's conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reader {
    /// Claude's record file (`Locator::record_file`).
    Transcript,
    /// Claude's input history (`history.jsonl`).
    History,
    /// Codex's history items, from its history database or a favorite snapshot.
    CodexHistory,
    /// An agy conversation's log (`Locator::agy_log`, read by `agy::conversation`).
    AgyTranscript,
    /// Only the follow-up prompts agy's `history.jsonl` has of an agy conversation
    /// (`agy::conversation::conversation_from_history`); `Locator::unreadable` says why no more.
    AgyHistory,
    /// Nothing here can read it (`Locator::unreadable` says why, for a Codex thread or an agy
    /// conversation).
    Unsupported,
}

/// Why a Codex thread's conversation cannot be read. The first two are known from the row
/// (`Locator::unreadable`), the others when the history database is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// Codex deleted the thread: only its prompts in `history.jsonl` are left.
    Deleted,
    /// Codex's thread history database has no turns of the thread (as the last scan found it).
    NotInHistory,
    /// The Codex home has no thread history database.
    NoDatabase,
    /// The history database has no turns of the thread any more.
    Gone,
    /// The history database could not be opened or read now (why: locked, unreadable).
    Unavailable(String),
    /// The history database is not laid out as this version reads it (what is missing).
    Unrecognized(String),
    /// A favorite's published snapshot can no longer be read.
    Snapshot(String),
    /// The conversation has no transcript log file on disk (e.g. a 0-step or early agy session).
    NoTranscript,
    /// The source's input history (`history.jsonl`), read for the prompts of a conversation
    /// without a log, could not be read now (why).
    HistoryUnavailable(String),
}

impl Unreadable {
    /// What the UI says instead of the conversation (defaults to Codex wording for compatibility).
    pub fn reason(&self) -> String {
        self.reason_for(Provider::Codex)
    }

    /// Source-aware explanation of why a conversation cannot be read.
    pub fn reason_for(&self, provider: Provider) -> String {
        match (provider, self) {
            (Provider::Agy, Unreadable::Deleted) => "Antigravity deleted this conversation; its log is gone".into(),
            (Provider::Agy, Unreadable::NoTranscript) => "Antigravity has no transcript log for this conversation".into(),
            (Provider::Agy, Unreadable::Gone) => "Antigravity's transcript log for this conversation is no longer on disk".into(),
            (Provider::Agy, Unreadable::Unavailable(why)) => format!("Antigravity's transcript log cannot be read now: {why}"),
            (Provider::Agy, Unreadable::Snapshot(why)) => format!("The Antigravity favorite snapshot cannot be read: {why}"),
            (Provider::Agy, Unreadable::HistoryUnavailable(why)) => format!("Antigravity's input history (history.jsonl) cannot be read now: {why}"),
            (_, Unreadable::Deleted) => "Codex deleted this thread; only its prompts are left".into(),
            (_, Unreadable::NotInHistory) => "Codex's thread history database has no turns of this thread".into(),
            (_, Unreadable::NoDatabase) => "this Codex home has no thread history database".into(),
            (_, Unreadable::Gone) => "Codex's thread history database no longer has this thread".into(),
            (_, Unreadable::Unavailable(why)) => format!("Codex's thread history database cannot be read now: {why}"),
            (_, Unreadable::Unrecognized(what)) => format!("Codex's thread history database is of a layout this version does not read: {what}"),
            (_, Unreadable::Snapshot(why)) => format!("The Codex favorite snapshot cannot be read: {why}"),
            (_, Unreadable::NoTranscript) => "no transcript log is available for this session".into(),
            (_, Unreadable::HistoryUnavailable(why)) => format!("Codex's input history (history.jsonl) cannot be read now: {why}"),
        }
    }
}

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason())
    }
}

impl std::error::Error for Unreadable {}

/// A part of a fork's conversation that is another thread's: that thread's items (and turns)
/// before ordinal `below`, the point the fork was taken at (its `history_base`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HistorySegment {
    pub thread: String,
    pub below: i64,
}

/// Where a fork's history could not be followed further up: the conversation before it is
/// missing.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum HistoryGap {
    /// The thread it was forked from is not in the history database.
    Missing { thread: String },
    /// The chain of forks comes back to `thread`: followed once round.
    Cycle { thread: String },
}

/// Published package and creation identifier. A different copy at the same path invalidates
/// the marks of the previous copy.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SnapshotRef {
    pub path: PathBuf,
    pub generation: String,
}

/// A Codex thread's ancestors' parts, oldest first, then its own items. A favorite refers
/// to its published copy of those parts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HistoryView {
    pub thread: String,
    pub prefix: Vec<HistorySegment>,
    pub gap: Option<HistoryGap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SnapshotRef>,
}

/// Which source supplies a session's TXT export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportSource {
    Transcript(PathBuf),
    Codex(HistoryView),
    /// An agy conversation's log (`agy::conversation::read_transcript`).
    Agy(PathBuf),
}

/// What a session's content can be reached through, apart from which session it is. Readers,
/// exports, the Finder action and resume ask it instead of guessing from the row's fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Locator<'a> {
    pub provider: Provider,
    pub carrier: Carrier,
    id: &'a SessionId,
    file: Option<&'a Path>,
    codex: Option<&'a CodexThread>,
    agy: Option<&'a AgySession>,
}

/// What a Codex thread's content is kept in, as the last scan found it: the flags the UI shows
/// and enables actions by. The rollout is looked for again before it is used
/// (`codex::CodexDir::locate_rollout`): Codex compresses, decompresses and moves it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CodexHoldings {
    /// The rollout file and its form, `None` when it is nowhere.
    pub rollout: Option<RolloutForm>,
    /// Archived in Codex (`threads.archived`); its rollout, if any, is in `archived_sessions/`.
    pub archived: bool,
    /// Codex's thread history database has its turns (what P2 reads the conversation from).
    pub history_db: bool,
    /// A published favorite snapshot.
    pub favorite: bool,
    /// Prompts typed into it are in Codex's `history.jsonl`.
    pub input_history: bool,
}

impl CodexHoldings {
    /// Nothing of the conversation is left: the row is only what the index (or ASM's Codex
    /// ledger) knows about it.
    pub fn metadata_only(&self) -> bool {
        self.rollout.is_none() && !self.history_db && !self.favorite && !self.input_history
    }
}

impl<'a> Locator<'a> {
    /// What reads the conversation, from the source and the carrier together: Claude's record
    /// file, else Claude's input history; a Codex thread's turns in Codex's thread history
    /// database, whatever file its row names (a Claude reader would misread it); an agy
    /// conversation's log whenever the scan found one (also when agy deleted the conversation
    /// but not its log, C8) or its favorite snapshot, else its prompts in agy's `history.jsonl`.
    pub fn reader(&self) -> Reader {
        match (self.provider, self.carrier, self.file) {
            (Provider::Claude, Carrier::Transcript | Carrier::Favorite, Some(_)) => Reader::Transcript,
            (Provider::Claude, _, _) => Reader::History,
            (Provider::Codex, Carrier::Favorite, _) if self.snapshot().is_some() => Reader::CodexHistory,
            (Provider::Codex, Carrier::Transcript, _) if self.codex.is_some_and(|t| t.in_history_db) => Reader::CodexHistory,
            (Provider::Agy, carrier, _) => match self.agy {
                Some(a) if a.transcript_path.is_some() => Reader::AgyTranscript,
                Some(a) if carrier == Carrier::Favorite && a.snapshot.is_some() => Reader::AgyTranscript,
                Some(a) if a.input_history => Reader::AgyHistory,
                _ => Reader::Unsupported,
            },
            _ => Reader::Unsupported,
        }
    }

    /// Why a conversation cannot be read, as far as its row tells; `None` when it can. An agy
    /// conversation read from `history.jsonl` has one too: why only its prompts are shown.
    pub fn unreadable(&self) -> Option<Unreadable> {
        if self.agy.is_some() {
            return match (self.reader(), self.carrier) {
                (Reader::AgyTranscript, _) => None,
                (_, Carrier::History) => Some(Unreadable::Deleted),
                _ => Some(Unreadable::NoTranscript),
            };
        }
        self.codex?;
        match (self.reader(), self.carrier) {
            (Reader::CodexHistory, _) => None,
            (_, Carrier::History) => Some(Unreadable::Deleted),
            _ => Some(Unreadable::NotInHistory),
        }
    }

    /// Source-aware explanation of why this conversation cannot be read; `None` when it can.
    pub fn unreadable_reason(&self) -> Option<String> {
        self.unreadable().map(|why| why.reason_for(self.provider))
    }

    /// The Claude record file the conversation, an export and the Finder action read; `None`
    /// when only the input history is left, and for another source's session.
    pub fn record_file(&self) -> Option<&'a Path> {
        match self.reader() {
            Reader::Transcript => self.file,
            Reader::History | Reader::CodexHistory | Reader::AgyTranscript | Reader::AgyHistory | Reader::Unsupported => None,
        }
    }

    /// The agy conversation's log its conversation and export are read from: where the scan found
    /// it in agy's root (look again with `AgyDir::locate_transcript` before showing it in Finder),
    /// or a favorite's own copy in its package (`agy::snapshot`, also once agy has cleaned the
    /// conversation up); `None` for another reader.
    pub fn agy_log(&self) -> Option<&'a Path> {
        match self.reader() {
            Reader::AgyTranscript => self.agy?.transcript_path.as_deref(),
            _ => None,
        }
    }

    /// The conversation is the input history's prompts, not a record file.
    pub fn reads_history(&self) -> bool {
        self.reader() == Reader::History
    }

    pub fn can_export(&self) -> bool {
        self.export_source().is_some()
    }

    pub fn export_source(&self) -> Option<ExportSource> {
        self.record_file().map(|path| ExportSource::Transcript(path.to_path_buf()))
            .or_else(|| self.history_view().map(ExportSource::Codex))
            .or_else(|| self.agy_log().map(|path| ExportSource::Agy(path.to_path_buf())))
    }

    pub fn snapshot(&self) -> Option<&'a SnapshotRef> {
        self.codex
            .and_then(|t| t.snapshot.as_ref())
            .or_else(|| self.agy.and_then(|a| a.snapshot.as_ref()))
    }

    pub fn history_view(&self) -> Option<HistoryView> {
        if self.reader() != Reader::CodexHistory {
            return None;
        }
        let thread = self.codex?;
        Some(HistoryView {
            thread: self.id.native().to_string(),
            prefix: thread.history_prefix.clone(),
            gap: thread.history_gap.clone(),
            snapshot: thread.snapshot.clone(),
        })
    }

    pub fn can_reveal(&self) -> bool {
        self.reveal_path().is_some()
    }

    pub fn reveal_path(&self) -> Option<&'a Path> {
        self.snapshot().map(|snapshot| snapshot.path.as_path()).or_else(|| self.original_file())
    }

    /// Whether the client can resume it, as far as the record goes. A Codex thread also needs its
    /// working directory to exist, which is checked when the command is made
    /// (`session::codex_resume_command`).
    pub fn resumable(&self) -> Resumable {
        if let Some(thread) = self.codex {
            return match self.carrier != Carrier::History && thread.resume_blocker.is_none() {
                true => Resumable::Yes,
                false => Resumable::No,
            };
        }
        if let Some(agy) = self.agy {
            return match agy_resume_blocker_of(self.carrier, self.id, agy, None).is_none() {
                true => Resumable::Yes,
                false => Resumable::No,
            };
        }
        match (self.reader(), self.carrier) {
            (Reader::Transcript, Carrier::Transcript) => Resumable::Yes,
            (Reader::Transcript, Carrier::Favorite) => Resumable::IfOriginalExists,
            _ => Resumable::No,
        }
    }

    /// What a Codex thread's content is kept in; `None` for Claude's sessions.
    pub fn codex_holdings(&self) -> Option<CodexHoldings> {
        let thread = self.codex?;
        Some(CodexHoldings {
            rollout: thread.rollout_form,
            archived: thread.archived,
            history_db: thread.in_history_db,
            favorite: self.carrier == Carrier::Favorite,
            input_history: thread.input_history,
        })
    }

    /// The one file the Finder action shows: Claude's record file, a Codex thread's rollout as
    /// the scan found it (look for it again before showing it), or an agy conversation's
    /// transcript log. Never a database several sessions share.
    pub fn original_file(&self) -> Option<&'a Path> {
        if let Some(thread) = self.codex {
            return thread.rollout.as_deref();
        }
        if let Some(agy) = self.agy {
            return agy.transcript_path.as_deref();
        }
        self.record_file()
    }
}

/// Shared resume eligibility check for Antigravity CLI conversations, used by `Locator::resumable`,
/// `index::agy` (scan-time `resume_blocker`), and `session::agy_resume_command` so they never disagree.
pub(crate) fn agy_resume_blocker_of(
    carrier: Carrier,
    id: &SessionId,
    agy: &AgySession,
    dir: Option<&crate::agy::AgyDir>,
) -> Option<ResumeBlocker> {
    if carrier == Carrier::History {
        return Some(ResumeBlocker::Deleted);
    }
    if let Some(blocker) = &agy.resume_blocker {
        if dir.is_none() || *blocker != ResumeBlocker::NotDefaultRoot {
            return Some(blocker.clone());
        }
    }
    if !agy.has_conv_db {
        return Some(ResumeBlocker::NoRecord);
    }
    if !crate::agy::paths::is_uuid(id.native()) {
        return Some(ResumeBlocker::NotAThreadId);
    }
    if let Some(dir) = dir {
        if !dir.is_default() {
            return Some(ResumeBlocker::NotDefaultRoot);
        }
    }
    None
}

/// The form a Codex rollout file is kept in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RolloutForm {
    /// `rollout-….jsonl`
    Plain,
    /// `rollout-….jsonl.zst`: compressed by Codex (or a cleanup job); Codex decompresses it in
    /// place when the thread is resumed.
    Compressed,
}

/// Why a session cannot be resumed. The first three are known from the scan
/// (`CodexThread::resume_blocker`); the others when the command is made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum ResumeBlocker {
    /// Codex deleted the thread: only the prompts in its `history.jsonl` are left.
    Deleted,
    /// The thread's rollout file is nowhere: Codex has nothing to resume it from.
    NoRecord,
    /// A fork, and the rollout of a thread it was forked from (directly or further up) is gone:
    /// Codex rebuilds a fork's history from its ancestors' rollouts.
    ForkAncestorMissing { ancestor: String },
    /// No working directory is recorded.
    NoDirectory,
    /// The working directory no longer exists.
    DirectoryGone,
    /// The id is not a plain thread id, so it is never put on a command line.
    NotAThreadId,
    /// The session lives outside the client's default data directory, and the client has no
    /// option or environment variable to target another root (`agy --resume` would silently
    /// start a new session).
    NotDefaultRoot,
}

impl ResumeBlocker {
    /// What the UI says instead of a resume command (defaults to Codex wording for compatibility).
    pub fn reason(&self) -> String {
        self.reason_for(Provider::Codex)
    }

    /// Source-aware explanation of why a session cannot be resumed.
    pub fn reason_for(&self, provider: Provider) -> String {
        match (provider, self) {
            (Provider::Agy, ResumeBlocker::Deleted) => {
                "Antigravity deleted this conversation; it can no longer be resumed".into()
            }
            (Provider::Agy, ResumeBlocker::NoRecord) => {
                "Antigravity's conversation database (conversations/<id>.db) is missing; agy --resume would silently start a new session".into()
            }
            (Provider::Agy, ResumeBlocker::NotDefaultRoot) => {
                "This session is not in Antigravity's default data directory (~/.gemini/antigravity-cli); agy --resume cannot find it and would silently start a new session".into()
            }
            (Provider::Agy, ResumeBlocker::NotAThreadId) => "not a valid UUID conversation id".into(),
            (_, ResumeBlocker::Deleted) => "Codex deleted this thread; only its prompts are left".into(),
            (_, ResumeBlocker::NoRecord) => "Codex's record file of this thread is gone".into(),
            (_, ResumeBlocker::ForkAncestorMissing { ancestor }) => {
                format!("the record of the thread it was forked from ({ancestor}) is gone")
            }
            (_, ResumeBlocker::NoDirectory) => "no working directory is recorded".into(),
            (_, ResumeBlocker::DirectoryGone) => "its working directory no longer exists".into(),
            (_, ResumeBlocker::NotAThreadId) => "not a plain thread id".into(),
            (_, ResumeBlocker::NotDefaultRoot) => "this session is not in the client's default data directory".into(),
        }
    }
}

/// Where an Antigravity CLI row's facts came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgySource {
    /// `conversation_summaries.db` (table `conversation_summaries`).
    #[default]
    SummaryDb,
    /// Degraded scan of `brain/<id>/.system_generated/logs/transcript[_full].jsonl`.
    Transcript,
    /// What ASM kept in `usage-ledger-agy.sqlite` before the conversation left `conversation_summaries.db`.
    Ledger,
    /// Nothing but follow-up prompts in `history.jsonl`: ASM never saw the conversation in the DB.
    History,
}

/// Facts of an Antigravity CLI (`agy`) conversation beyond the shared session columns.
/// Stored as JSON in `agy_sessions.data`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgySession {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SnapshotRef>,
    /// `conversation_summaries.status` (`CASCADE_RUN_STATUS_IDLE`, `CASCADE_RUN_STATUS_RUNNING`, …).
    pub status: Option<String>,
    /// Custom agent name (`chat`, `chatonly`, `mcponly`, `self`, …).
    pub agent_name: Option<String>,
    /// Subagent role name from `raw_summary` field 17.8.2, if present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_role: Option<String>,
    pub project_id: Option<String>,
    /// Parent conversation ID (`parent_conversation_id`, else `conversation_parents` / `raw_summary` 17.5).
    pub parent_id: Option<String>,
    pub nesting_depth: u32,
    pub group_id: Option<String>,
    pub killed: bool,
    pub not_fully_idle: bool,
    /// `conversation_summaries.step_count` (not Prompts count; stored separately).
    pub step_count: u32,
    /// Whether `conversations/<id>.db` exists on disk (required for `agy --resume`).
    pub has_conv_db: bool,
    /// `brain/<id>/.system_generated/logs/transcript_full.jsonl` (or `transcript.jsonl`).
    pub transcript_path: Option<PathBuf>,
    /// Decoded workspace paths from `workspace_uris` (sorted alphabetically by agy when > 1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<String>,
    /// Follow-up prompts exist in `history.jsonl`.
    pub input_history: bool,
    /// Title came from `annotations/<id>.pbtxt` (so an unreadable annotations dir keeps it).
    #[serde(default)]
    pub annotated_title: bool,
    pub facts_from: AgySource,
    /// Why it cannot be resumed, as far as the scan knows (`Deleted` / `NoRecord`); root and UUID
    /// checks happen in `session::agy_resume_command`.
    pub resume_blocker: Option<ResumeBlocker>,
}

/// Where a Codex row's facts came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodexSource {
    /// Codex's state database (`state_<n>.sqlite`, table `threads`).
    #[default]
    State,
    /// The first line (`session_meta`) of its rollout: the state database could not be read.
    Rollout,
    /// What ASM kept in its Codex ledger while the thread existed: Codex deleted it since.
    Ledger,
    /// Nothing but its prompts in `history.jsonl`: ASM never saw the thread.
    History,
}

/// The facts of a Codex thread the Claude columns of a row have no place for: how it was started
/// (the three raw fields its Kind comes from, `session::codex_kind`), its relations, where its
/// content is, and what the Metadata tab shows. Stored with the row (`codex_threads`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexThread {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<SnapshotRef>,
    /// `threads.source` as stored: `cli`, `vscode`, `exec`, or JSON such as `{"subagent":…}`.
    pub source: Option<String>,
    /// `threads.originator`: the client, `codex-tui`, `codex_exec`, an app-server client's name.
    pub originator: Option<String>,
    /// `threads.thread_source`: `user`, `subagent`, or empty.
    pub thread_source: Option<String>,
    pub archived: bool,
    /// The thread that spawned this subagent (`thread_spawn_edges`, else its structured source).
    pub parent_id: Option<String>,
    /// The thread this one was forked from (its rollout's `session_meta.forked_from_id`). A
    /// thread can be a subagent and a fork at once.
    pub forked_from: Option<String>,
    /// The ordinal the fork was taken at (`history_base.end_ordinal_exclusive`, else
    /// `forked_from_ordinal_exclusive`): its conversation begins with the items of
    /// `forked_from` before it. `None` for a fork without one (a subagent spawned with a copy of
    /// its parent's context, which is in its own rollout).
    #[serde(default)]
    pub fork_base: Option<i64>,
    /// The parts of its ancestors its conversation begins with, oldest first, as the scan
    /// followed `forked_from` and `fork_base` up (`SessionSummary::history_view`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history_prefix: Vec<HistorySegment>,
    /// Where that could not be followed further up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history_gap: Option<HistoryGap>,
    /// The rollout file the scan found, `None` when it is nowhere.
    pub rollout: Option<PathBuf>,
    pub rollout_form: Option<RolloutForm>,
    /// Codex's thread history database has its turns.
    pub in_history_db: bool,
    /// Its prompts are in `history.jsonl`.
    pub input_history: bool,
    /// Its title is the name `session_index.jsonl` gives it (so a scan that finds that file gone
    /// knows it had names to lose).
    #[serde(default)]
    pub named_in_index: bool,
    /// Why it cannot be resumed, as far as the scan knows; `None` when it can (its working
    /// directory is checked when the command is made).
    pub resume_blocker: Option<ResumeBlocker>,
    pub facts_from: CodexSource,
    pub model_provider: Option<String>,
    pub reasoning_effort: Option<String>,
    pub agent_nickname: Option<String>,
    pub agent_role: Option<String>,
    pub agent_path: Option<String>,
    pub git_sha: Option<String>,
    pub git_origin_url: Option<String>,
    /// `threads.tokens_used`: one total Codex keeps; not split into input and output, not priced.
    pub tokens_used: Option<u64>,
    /// Unix ms of the state database's own `updated_at`, which archiving and resuming move too:
    /// for the Metadata tab only, the row's `updated_at` is the client's activity time.
    pub state_updated_at: Option<i64>,
}

/// The project of a Codex session whose working directory nobody knows (deleted before ASM saw it,
/// or none was recorded). No real path or Claude directory name looks like it.
pub const UNKNOWN_PROJECT: &str = "(unknown project)";

/// Role of an indexed message: whose side of the conversation its record is on. Tool inputs and
/// outputs are never indexed; what kind of text a row holds is its `TextKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }

    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "user" => Some(Role::User),
            "assistant" => Some(Role::Assistant),
            _ => None,
        }
    }
}

/// What an indexed text is. A user record is a `Prompt` exactly when it opens a numbered turn
/// (the detail panel's and the transcript export's rule); every other user-side text is `Other`.
/// An assistant record gives a `Reply` row for its text blocks and a `Thinking` row for the
/// thinking blocks that kept their text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextKind {
    Prompt,
    Reply,
    Thinking,
    Other,
}

impl TextKind {
    pub fn as_str(self) -> &'static str {
        match self {
            TextKind::Prompt => "prompt",
            TextKind::Reply => "reply",
            TextKind::Thinking => "thinking",
            TextKind::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<TextKind> {
        match s {
            "prompt" => Some(TextKind::Prompt),
            "reply" => Some(TextKind::Reply),
            "thinking" => Some(TextKind::Thinking),
            "other" => Some(TextKind::Other),
            _ => None,
        }
    }
}

/// Which record set a title: higher wins, so incremental updates keep the best one.
pub const TITLE_RANK_SUMMARY: u8 = 1;
pub const TITLE_RANK_AI: u8 = 2;
pub const TITLE_RANK_AGENT_NAME: u8 = 3;
pub const TITLE_RANK_CUSTOM: u8 = 4;

/// Everything the table shows for one session. Mirrors the `sessions` table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionSummary {
    /// Claude's session uuid, or a synthetic `history:<project>:<ts>` id when `id_known` is false.
    pub id: SessionId,
    pub id_known: bool,
    /// The project: its real path, else (no session of it ever told the path) the encoded
    /// directory name. Projects of any provider with one path are one project.
    pub project_key: String,
    /// Claude's encoded project directory name, e.g. `-Users-me-Code-alpha`: where its files and
    /// its `history.jsonl` group are, and an alias of the project. `None` for other providers.
    pub encoded_dir: Option<String>,
    /// Real project path (from `cwd` or history `project`).
    pub project_path: Option<String>,
    pub file_path: Option<PathBuf>,
    pub origin: Origin,
    pub transcript_missing: bool,
    pub favorite: bool,
    pub title: Option<String>,
    pub title_rank: u8,
    /// First human prompt (cleaned); empty when the session never got one.
    pub first_prompt: String,
    pub last_prompt: Option<String>,
    pub last_message: Option<String>,
    /// Timestamp of the first prompt, unix ms.
    pub started_at: Option<i64>,
    /// Transcript mtime, or the last history row, unix ms.
    pub updated_at: i64,
    pub git_branch: Option<String>,
    pub cwd: Option<String>,
    pub cc_version: Option<String>,
    pub entrypoint: Option<String>,
    pub permission_mode: Option<String>,
    pub is_background: bool,
    pub user_msg_count: u32,
    pub assistant_msg_count: u32,
    pub tool_use_count: u32,
    pub tool_counts: BTreeMap<String, u32>,
    pub subagent_count: u32,
    pub file_size: Option<u64>,
    pub total_cost_usd: Option<f64>,
    pub duration_ms: Option<i64>,
    pub lines_added: Option<i64>,
    pub lines_removed: Option<i64>,
    pub pr_url: Option<String>,
    pub files_touched: BTreeSet<String>,
    pub models: BTreeSet<String>,
    /// Priced from token usage (subagents included); `None` when no call could be priced.
    pub cost_usd: Option<f64>,
    /// Uncached input tokens, summed over every API response (subagents included).
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub tokens_cache_read: u64,
    pub tokens_cache_write: u64,
    /// Prompt tokens of the last main-thread API call: what the context held at the end.
    pub context_tokens: Option<u64>,
    pub context_peak: Option<u64>,
    /// Model of that last call, which decides the context window.
    pub context_model: Option<String>,
    /// Models that showed up in the usage but have no price, so `cost_usd` leaves them out.
    pub unpriced_models: BTreeSet<String>,
    /// The API responses grouped by what decides their price, subagents included; ordered by
    /// model, then fast, then long prompt. Read along with the row, not a column of it.
    #[serde(default)]
    pub model_usage: Vec<ModelUsage>,
    /// What a Codex thread has beyond these columns; `None` for Claude's sessions.
    #[serde(default)]
    pub codex: Option<CodexThread>,
    /// What an Antigravity CLI conversation has beyond these columns; `None` for other providers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agy: Option<AgySession>,
    /// The session this one's usage is counted under, when another one's: a Codex subagent's
    /// calls count under its parent, whose token columns hold them; this row's columns are its
    /// own, so a sum over the table leaves it out. `None`: counted under itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_owner: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_usage: Option<Box<CodexSessionCost>>,
    /// Effective Codex context window for the last call, including any catalog fallback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_context_window: Option<u64>,
    /// Whether the index contains a call executed by this thread itself.
    #[serde(skip, default)]
    pub codex_has_own_usage: bool,
}

impl SessionSummary {
    pub fn has_codex_client_total(&self) -> bool {
        !self.codex_has_own_usage && self.codex.as_ref().and_then(|t| t.tokens_used).is_some()
    }

    fn empty(id: &str, encoded_dir: &str) -> Self {
        SessionSummary {
            id: SessionId::claude(id),
            id_known: true,
            project_key: encoded_dir.to_string(),
            encoded_dir: Some(encoded_dir.to_string()),
            project_path: None,
            file_path: None,
            origin: Origin::Transcript,
            transcript_missing: false,
            favorite: false,
            title: None,
            title_rank: 0,
            first_prompt: String::new(),
            last_prompt: None,
            last_message: None,
            started_at: None,
            updated_at: 0,
            git_branch: None,
            cwd: None,
            cc_version: None,
            entrypoint: None,
            permission_mode: None,
            is_background: false,
            user_msg_count: 0,
            assistant_msg_count: 0,
            tool_use_count: 0,
            tool_counts: BTreeMap::new(),
            subagent_count: 0,
            file_size: None,
            total_cost_usd: None,
            duration_ms: None,
            lines_added: None,
            lines_removed: None,
            pr_url: None,
            files_touched: BTreeSet::new(),
            models: BTreeSet::new(),
            cost_usd: None,
            tokens_in: 0,
            tokens_out: 0,
            tokens_cache_read: 0,
            tokens_cache_write: 0,
            context_tokens: None,
            context_peak: None,
            context_model: None,
            unpriced_models: BTreeSet::new(),
            model_usage: Vec::new(),
            codex: None,
            agy: None,
            usage_owner: None,
            codex_usage: None,
            codex_context_window: None,
            codex_has_own_usage: false,
        }
    }

    /// A fresh row for Codex thread `native` in the project at `project_path` (`None`: not
    /// known), before anything else is set.
    pub fn codex(native: &str, project_path: Option<&str>, thread: CodexThread) -> Self {
        let mut s = Self::empty(native, "");
        s.id = SessionId::codex(native);
        s.encoded_dir = None;
        let path = project_path.filter(|p| !p.is_empty());
        s.project_key = path.unwrap_or(UNKNOWN_PROJECT).to_string();
        s.project_path = path.map(str::to_string);
        s.codex = Some(thread);
        s
    }

    /// A fresh row for Antigravity CLI conversation `native` in the project at `project_path`
    /// (`None`: not known), before anything else is set.
    pub fn agy(native: &str, project_path: Option<&str>, session: AgySession) -> Self {
        let mut s = Self::empty(native, "");
        s.id = SessionId::agy(native);
        s.encoded_dir = None;
        let path = project_path.filter(|p| !p.is_empty());
        s.project_key = path.unwrap_or(UNKNOWN_PROJECT).to_string();
        s.project_path = path.map(str::to_string);
        s.agy = Some(session);
        s
    }

    /// A fresh row for a Claude transcript file in the encoded project directory `encoded_dir`,
    /// before any record is applied. Its project is the directory until the index knows its path.
    pub fn transcript(id: &str, encoded_dir: &str, path: &Path) -> Self {
        let mut s = Self::empty(id, encoded_dir);
        s.file_path = Some(path.to_path_buf());
        s
    }

    /// A fresh row recovered from Claude's `history.jsonl`, in the group of `encoded_dir`, typed
    /// in `project_path`.
    pub fn history(id: &str, id_known: bool, encoded_dir: &str, project_path: &str) -> Self {
        let mut s = Self::empty(id, encoded_dir);
        s.id_known = id_known;
        s.origin = Origin::History;
        if !project_path.is_empty() {
            s.project_key = project_path.to_string();
        }
        s.project_path = Some(project_path.to_string());
        s
    }

    /// What the session's content can be read from now.
    pub fn locator(&self) -> Locator<'_> {
        let carrier = if self.history_only() {
            Carrier::History
        } else if self.favorite {
            Carrier::Favorite
        } else {
            Carrier::Transcript
        };
        Locator {
            provider: self.id.provider(),
            carrier,
            id: &self.id,
            file: self.file_path.as_deref(),
            codex: self.codex.as_ref(),
            agy: self.agy.as_ref(),
        }
    }

    /// What `codex::conversation` reads this thread's conversation from; `None` unless its
    /// reader is `Reader::CodexHistory`.
    pub fn history_view(&self) -> Option<HistoryView> {
        self.locator().history_view()
    }

    /// Title to display: explicit title, else the first line of the first prompt.
    pub fn display_title(&self) -> &str {
        match &self.title {
            Some(t) if !t.is_empty() => t,
            _ => self.first_prompt.lines().next().unwrap_or(""),
        }
    }

    /// True when the row should be shown as "history only" (no transcript on disk).
    pub fn history_only(&self) -> bool {
        self.origin == Origin::History || self.transcript_missing
    }

    /// How full the context window was at the end: last main-thread prompt / the model's window.
    pub fn context_ratio(&self, catalog: &crate::claude::model_catalog::ModelCatalog) -> Option<f64> {
        let window = match self.id.provider() {
            Provider::Claude => crate::pricing::context_window(catalog, self.context_model.as_deref()?)?,
            Provider::Codex => self.codex_context_window?,
            // agy's own windows, apart from prices and from Claude Code's catalog
            Provider::Agy => crate::pricing::agy_window(self.context_model.as_deref()?)?,
        };
        Some(self.context_tokens? as f64 / window as f64)
    }

    /// Set the cost and token totals from a session's API responses. Rows sharing a `msg_id`
    /// count once (the last one wins), like the index's `api_usage` table.
    pub fn set_usage(&mut self, usage: &[UsageRow]) {
        let mut by_id: BTreeMap<&str, &UsageRow> = BTreeMap::new();
        for u in usage {
            by_id.insert(&u.msg_id, u);
        }
        self.cost_usd = None;
        (self.tokens_in, self.tokens_out, self.tokens_cache_read, self.tokens_cache_write) = (0, 0, 0, 0);
        self.unpriced_models.clear();
        let mut groups: BTreeMap<(&str, bool, bool), ModelUsage> = BTreeMap::new();
        for u in by_id.values() {
            self.tokens_in += u.input;
            self.tokens_out += u.output;
            self.tokens_cache_read += u.cache_read;
            self.tokens_cache_write += u.cache_write_5m + u.cache_write_1h;
            match u.cost_usd {
                Some(c) => *self.cost_usd.get_or_insert(0.0) += c,
                None => drop(self.unpriced_models.insert(u.model.clone())),
            }
            let long_prompt = u.prompt_tokens() > crate::pricing::LONG_PROMPT;
            let group = groups.entry((&u.model, u.fast, long_prompt)).or_insert_with(|| ModelUsage {
                model: u.model.clone(),
                fast: u.fast,
                long_prompt,
                ..ModelUsage::default()
            });
            group.responses += 1;
            group.tokens.add(&u.tokens());
            if let Some(c) = u.cost_usd {
                *group.cost_usd.get_or_insert(0.0) += c;
            }
        }
        self.model_usage = groups.into_values().collect();
    }

    /// Every input token the session's calls sent: uncached, written to the cache, read from it.
    pub fn input_tokens_total(&self) -> u64 {
        self.tokens_in + self.tokens_cache_write + self.tokens_cache_read
    }

    /// Share of the input read from the prompt cache; `None` when the session sent no input.
    pub fn cache_hit_ratio(&self) -> Option<f64> {
        let total = self.input_tokens_total();
        (total > 0).then(|| self.tokens_cache_read as f64 / total as f64)
    }
}

/// Token counts of one or more API responses, by how they are billed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    /// Uncached input.
    pub input: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    pub cache_read: u64,
    pub output: u64,
    /// Web searches (billed per search, not per token).
    pub web_search: u64,
}

impl Tokens {
    /// Every input token: uncached, written to the cache, read from it.
    pub fn input_total(&self) -> u64 {
        self.input + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }

    pub fn add(&mut self, other: &Tokens) {
        self.input += other.input;
        self.cache_write_5m += other.cache_write_5m;
        self.cache_write_1h += other.cache_write_1h;
        self.cache_read += other.cache_read;
        self.output += other.output;
        self.web_search += other.web_search;
    }
}

/// A session's API responses that share what decides their price: the model, fast mode, and
/// whether the prompt was over `pricing::LONG_PROMPT` tokens. Grouping on the prompt size lets
/// the calls be re-priced exactly as a model with a long-prompt tier (`cost::compare`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelUsage {
    pub model: String,
    pub fast: bool,
    pub long_prompt: bool,
    pub responses: u64,
    pub tokens: Tokens,
    /// Sum of the responses' stored cost; `None` when the model has no price.
    pub cost_usd: Option<f64>,
}

/// One API response's token usage. Claude Code writes a response as one record per content
/// block, all carrying the same `message.id` and the same usage: they collapse into one row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageRow {
    /// `message.id`, else `requestId`, else the record's uuid.
    pub msg_id: String,
    pub model: String,
    /// Unix ms; 0 when the record has no timestamp.
    pub ts: i64,
    /// Uncached input tokens.
    pub input: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
    pub cache_read: u64,
    pub output: u64,
    pub web_search: u64,
    /// `usage.speed == "fast"`.
    pub fast: bool,
    /// `pricing::cost` of this response; `None` for a model without a known price.
    pub cost_usd: Option<f64>,
}

impl UsageRow {
    /// Every input token the request sent, cached or not: how full the context was.
    pub fn prompt_tokens(&self) -> u64 {
        self.input + self.cache_write_5m + self.cache_write_1h + self.cache_read
    }

    pub fn tokens(&self) -> Tokens {
        Tokens {
            input: self.input,
            cache_write_5m: self.cache_write_5m,
            cache_write_1h: self.cache_write_1h,
            cache_read: self.cache_read,
            output: self.output,
            web_search: self.web_search,
        }
    }
}

/// One searchable text of a user or assistant record. An assistant record with both thinking and
/// text gives two rows on the same line (`byte_offset`), thinking first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageRow {
    pub uuid: String,
    pub parent_uuid: Option<String>,
    pub role: Role,
    pub kind: TextKind,
    /// Unix ms; 0 when the record has no timestamp.
    pub ts: i64,
    pub text: String,
    /// Harness-injected user text (`isMeta`), excluded from full-text search.
    pub is_meta: bool,
    /// Claude: where the record is in its file. Codex (`MessageAt::Item`): the row's place in
    /// reading order (`codex::items::reading_key`), `byte_len` 0.
    pub byte_offset: u64,
    pub byte_len: u64,
    pub model: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    /// What the row's text is found at again (`messages.address`).
    pub at: MessageAt,
}

/// What a message row's text is found at again: Claude's record at `byte_offset`, or a Codex
/// item of the thread history database.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MessageAt {
    #[default]
    Offset,
    Item(ItemAddress),
}

/// The logical address of a Codex text: the turn and the item of the history database (of the
/// thread itself, or for a fork's prefix of the ancestor it is in; ids are unique across
/// threads), and which of the item's texts (`codex::items::Item::texts`; 0 for user input, an
/// agent message and a reasoning summary). A conversation's `CodexReading::anchors` give the
/// card and part that show it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ItemAddress {
    pub turn_id: String,
    pub item_id: String,
    pub part: u32,
}

/// A compact transcript handoff and diagnostics for its caller (CLI or GUI).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptExport {
    pub text: String,
    /// Malformed JSON records, including a partially written final line.
    pub skipped_lines: usize,
    /// With `grep` but not `tools`: turns in range whose only hits are in tool calls, which are
    /// not shown (see `transcript::TranscriptOptions`).
    pub tool_hits_hidden: u32,
}

/// A prompt recovered from history.jsonl, with its Unix millisecond timestamp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryPrompt {
    pub ts: i64,
    pub text: String,
}

/// A directly read transcript or history prompts, independent of the SQLite index.
#[derive(Debug)]
pub struct Conversation {
    /// History cards have no reply information; do not present NoReply as a failure.
    pub history_only: bool,
    pub items: Vec<ConvItem>,
    /// File size at read time, including any unfinished tail.
    pub bytes: u64,
    /// Invalid complete JSON lines; an unfinished final line is not counted. For a Codex
    /// thread: the items whose JSON could not be read (each shown by its type).
    pub skipped_lines: usize,
    /// What a Codex thread's reading adds; `None` for Claude's.
    pub codex: Option<CodexReading>,
    /// What an agy log's reading adds; `None` for the other sources' (and for an agy conversation
    /// of which only `history.jsonl` is left).
    pub agy: Option<AgyReading>,
}

/// An agy log's conversation beyond its cards.
#[derive(Debug, Default)]
pub struct AgyReading {
    /// The card (item index) of each `PLANNER_RESPONSE` with a `step_index`, by step: where a call
    /// (`AgyCall::step_index`) is shown. A call's `turn` is no card number: a response on an
    /// automatic card has the turn of the inputs before it.
    pub response_cards: BTreeMap<i64, usize>,
}

impl AgyReading {
    /// The card that shows the response of `step`; `None` when the log read has none (a
    /// favorite's copy read before the call, a step that is no response).
    pub fn card_for_step(&self, step: i64) -> Option<usize> {
        self.response_cards.get(&step).copied()
    }
}

/// A Codex thread's conversation beyond its cards.
#[derive(Debug, Default)]
pub struct CodexReading {
    /// Every item read, in reading order, with the card and part that show it: what an index
    /// row's `ItemAddress` resolves to.
    pub anchors: Vec<ItemAnchor>,
    /// `items[..own_from]` are its ancestors' (`HistoryView::prefix`), the thread's own begin
    /// there.
    pub own_from: usize,
    /// Start ordinals and item indices of this thread's cards, by native turn ID.
    pub turn_cards: BTreeMap<String, Vec<(i64, usize)>>,
    /// The history before the first card is missing (`HistoryView::gap`, or an ancestor the
    /// history database no longer has).
    pub gap: Option<HistoryGap>,
}

impl CodexReading {
    /// A turn can have several cards after interruptions in its content, such as compaction.
    pub fn card_for_call(&self, call: &CodexCall) -> Option<usize> {
        let cards = self.turn_cards.get(call.turn_id.as_deref()?)?;
        let card = match (call.ordinal, cards.as_slice()) {
            (Some(ordinal), _) => cards.iter().rev().find(|(start, _)| *start <= ordinal).or_else(|| cards.first()),
            (None, [only]) => Some(only),
            (None, _) => None,
        };
        card.map(|(_, item)| *item)
    }
}

/// Where an item of the history database is shown; `place` is `None` for one shown nowhere (a
/// reasoning item with no summary).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemAnchor {
    pub turn_id: String,
    pub item_id: String,
    pub place: Option<HitPlace>,
}
#[derive(Debug)]
pub enum ConvItem { Turn(Turn), Compact(Compaction) }
#[derive(Debug)]
pub struct Turn {
    /// Human turns count from one; automatic segments have no number.
    pub number: Option<u32>,
    pub origin: Option<String>,
    pub ts: Option<i64>,
    pub prompt: Marked,
    pub attachments: Vec<Attachment>,
    pub steps: Vec<Step>,
    pub reply: Option<Reply>,
    pub end: TurnEnd,
    pub duration_ms: Option<i64>,
    pub last_ts: Option<i64>,
    /// Calls of this turn that did not reuse the prompt cache, in file order.
    pub cache_breaks: Vec<CacheBreak>,
}
/// A main-thread API call that read less from the cache than the call before it sent: the cached
/// prefix was lost and had to be written again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CacheBreak {
    pub ts: Option<i64>,
    /// Tokens of the ancestor call's prompt that this call did not read from the cache.
    pub dropped: u64,
    /// Tokens this call wrote to the cache.
    pub written: u64,
    /// What those writes cost; `None` for a model without a price.
    pub cost_usd: Option<f64>,
    pub cause: CacheBreakCause,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CacheBreakCause {
    /// First actual rebuild after compaction, unless a later user turn cleared the marker.
    Compaction,
    /// The baseline ancestor ran on another model, which has a cache of its own.
    ModelSwitch { from: String },
    /// Both calls declare effort, and the values differ.
    EffortChange { from: String, to: String },
    /// Both calls declare speed, and exactly one is fast.
    FastMode { on: bool },
    /// Request beta sets differ; sign_in means oauth marker presence changed.
    RequestSettings { sign_in: bool },
    /// Request system/tool fingerprints differ.
    SystemOrTools,
    /// The request retained fewer messages than the preceding request of its source.
    EarlierMessages,
    /// Available request facts show no change explaining the miss.
    RequestUnchanged,
    /// Request-start gap (reply gap if either start is absent) exceeds the first lost segment's TTL.
    Idle { gap_ms: i64, ttl_ms: i64 },
    /// Nothing in the transcript explains it.
    Unknown,
}
#[derive(Debug)]
pub struct Attachment { pub kind: String, pub bytes: u64 }
#[derive(Debug)]
pub struct Step { pub ts: Option<i64>, pub kind: StepKind }
#[derive(Debug)]
pub enum StepKind { Text(Marked), Thinking(Marked), Tool(ToolCall) }
#[derive(Debug)]
pub struct ToolCall {
    pub name: String,
    /// Single-line argument preview, at most 300 characters; paths remain absolute.
    pub arg: String,
    pub input: Vec<crate::search::regex::ToolLine>,
    pub result: Option<ToolResult>,
    /// An agy record shown as a step (a system message, an API error, a result no call waited
    /// for, a record of a type this version does not know), which is no call: the export and the
    /// index do not count it. Always false for Claude and Codex.
    pub record: bool,
}
#[derive(Debug)]
pub struct ToolResult { pub output: Marked, pub bytes: usize, pub lines: usize, pub is_error: bool }
#[derive(Debug)]
pub struct Reply { pub ts: Option<i64>, pub text: Marked }
#[derive(Debug)]
pub enum TurnEnd {
    Completed,
    Interrupted { ts: Option<i64> },
    ApiError { ts: Option<i64>, text: String },
    NoReply,
    /// Still running when it was read (a Codex turn `inProgress`): what follows may be missing.
    InProgress,
}
#[derive(Debug)]
pub struct Compaction { pub ts: Option<i64>, pub summary: Option<Marked> }
#[derive(Debug, Default)]
pub struct Marked {
    pub text: String,
    /// UTF-8 byte ranges in `text`, after truncation and omission markers.
    pub hits: Vec<std::ops::Range<usize>>,
    /// Original character and source-line counts, before truncation.
    pub chars: usize,
    pub lines: usize,
    /// Characters of the original that `text` holds, omission marks not counted; less than
    /// `chars` when the text was cut.
    pub kept: usize,
    /// The retained window moved to the first match and begins with an ellipsis.
    pub moved: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part { Prompt, Step(usize), Reply, Summary }
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitPlace { pub item: usize, pub part: Part }

/// UTC-hour usage grouped by all price determinants.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HourlyUsage {
    pub hour: i64,
    pub model: String,
    pub fast: bool,
    pub long_prompt: bool,
    pub sub: bool,
    pub responses: u64,
    pub tokens: Tokens,
}

/// Durable metadata: survives transcript deletion and index rebuilds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LedgerSession {
    pub id: String,
    pub project_key: String,
    pub project_path: Option<String>,
    pub title: String,
    pub entrypoint: Option<String>,
    pub is_background: bool,
    pub started_at: Option<i64>,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionUsage {
    pub session: LedgerSession,
    pub hours: Vec<HourlyUsage>,
}

// ---- agy usage (plan 2026-11-24-agy-integration, P3) -------------------------------------------

/// One model response of an agy conversation: a `PLANNER_RESPONSE` of its log with usage
/// (`agy::usage`), keyed by the conversation and its `step_index`. agy's `input_tokens` is the
/// input not read from the cache, as Claude's; agy writes no cache write.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgyCall {
    /// The conversation whose log has it (native id).
    pub conversation_id: String,
    pub step_index: i64,
    /// The numbered turn it follows: how many `USER_INPUT`s come before it in the log; `None`
    /// before the first (a subagent's log begins with a system message).
    pub turn: Option<u32>,
    /// `created_at`, unix ms; 0 when the record has none.
    pub ts: i64,
    /// `None`: `"model": null` or no `model` key (the tokens count all the same).
    pub model: Option<String>,
    /// Uncached input, cache read, output; a field the record lacks is 0.
    pub input: u64,
    pub cache_read: u64,
    pub output: u64,
}

impl AgyCall {
    /// The whole input of the call: uncached and read from the cache.
    pub fn input_total(&self) -> u64 {
        self.input + self.cache_read
    }
}

// ---- Codex usage (plan 2026-11-23-codex-integration, P3) --------------------------------------

/// A Codex response's tokens as its `token_usage_record` wrote them (`usage`). `None`: the field
/// was not in the record, which is not the same as a written 0. The input includes what was read
/// from and written to the cache; the output includes the reasoning.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexTokens {
    pub input: Option<u64>,
    pub cached: Option<u64>,
    pub cache_write: Option<u64>,
    pub output: Option<u64>,
    pub reasoning: Option<u64>,
    pub total: Option<u64>,
}

impl CodexTokens {
    /// Whether the input splits into what was read from the cache, what was written to it and
    /// the rest: all three written, the cached parts no more than the input.
    pub fn input_splits(&self) -> bool {
        matches!((self.input, self.cached, self.cache_write), (Some(i), Some(c), Some(w)) if c.checked_add(w).is_some_and(|cw| cw <= i))
    }

    /// Whether every part is written and they agree: the input splits, and the output is there
    /// with no more reasoning than it. The others are kept as written and not split.
    pub fn splits(&self) -> bool {
        self.input_splits() && matches!((self.output, self.reasoning), (Some(o), Some(r)) if r <= o)
    }

    /// The input neither read from nor written to the cache: input − cached − cache write, when
    /// the input splits.
    pub fn normal_input(&self) -> Option<u64> {
        match self.input_splits() {
            true => Some(self.input? - self.cached? - self.cache_write?),
            false => None,
        }
    }

    pub fn cache_read_tokens(&self) -> Option<u64> {
        let (input, cached) = (self.input?, self.cached?);
        cached.checked_add(self.cache_write.unwrap_or(0)).filter(|&sum| sum <= input)?;
        Some(cached)
    }

    pub fn cache_hit_ratio(&self) -> Option<f64> {
        let input = self.input.filter(|&n| n > 0)?;
        Some(self.cache_read_tokens()? as f64 / input as f64)
    }

    /// Add `other` field by field; a field either side has is there in the sum.
    pub fn add(&mut self, other: &CodexTokens) {
        let sum = |a: Option<u64>, b: Option<u64>| match (a, b) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0).saturating_add(b.unwrap_or(0))),
        };
        self.input = sum(self.input, other.input);
        self.cached = sum(self.cached, other.cached);
        self.cache_write = sum(self.cache_write, other.cache_write);
        self.output = sum(self.output, other.output);
        self.reasoning = sum(self.reasoning, other.reasoning);
        self.total = sum(self.total, other.total);
    }

    /// `self − other` field by field, where both have the field (saturating at 0).
    pub fn minus(&self, other: &CodexTokens) -> CodexTokens {
        let diff = |a: Option<u64>, b: Option<u64>| Some(a?.saturating_sub(b?));
        CodexTokens {
            input: diff(self.input, other.input),
            cached: diff(self.cached, other.cached),
            cache_write: diff(self.cache_write, other.cache_write),
            output: diff(self.output, other.output),
            reasoning: diff(self.reasoning, other.reasoning),
            total: diff(self.total, other.total),
        }
    }
}

/// Where a Codex call's model came from: its records carry none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModelSource {
    /// The latest `turn_context` of its turn before it.
    Turn,
    /// It came before its turn's `turn_context`: the latest one before it, of another turn.
    Previous,
    /// No `turn_context` before it: the state database's model of the thread.
    State,
    /// None of those.
    #[default]
    Unknown,
}

impl ModelSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ModelSource::Turn => "turn",
            ModelSource::Previous => "previous",
            ModelSource::State => "state",
            ModelSource::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> ModelSource {
        match s {
            "turn" => ModelSource::Turn,
            "previous" => ModelSource::Previous,
            "state" => ModelSource::State,
            _ => ModelSource::Unknown,
        }
    }
}

/// One Codex response, as its rollout's `token_usage_record` tells it, with what the records
/// around it say: a call is (`thread_id`, `response_id`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodexCall {
    /// The thread that made the call: the rollout's.
    pub thread_id: String,
    pub response_id: String,
    /// The record's `session_id`: a subagent's names its parent session.
    pub session_id: Option<String>,
    pub turn_id: Option<String>,
    /// Crosses threads; no key.
    pub root_turn_id: Option<String>,
    /// Its place among the thread's calls, from 0.
    pub seq: u32,
    /// Its place among its turn's calls, from 0; `None` without a turn.
    pub turn_seq: Option<u32>,
    /// The record's ordinal in the rollout.
    pub ordinal: Option<i64>,
    /// Unix ms of the record (of the latest record before it when it has none).
    pub ts: i64,
    pub model: Option<String>,
    /// Executing thread's model provider, attached by the index when returning calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_provider: Option<String>,
    pub model_from: ModelSource,
    pub tokens: CodexTokens,
    /// The context window reported by the `token_count` after the call.
    pub window: Option<u64>,
    /// Whether that `token_count` told the same usage (`info.last_token_usage`); `None`: none came
    /// after the call before the next one.
    pub matched: Option<bool>,
}

/// Known API-equivalent amount and counts by response pricing coverage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CostCoverage {
    pub estimated_usd: Option<f64>,
    pub complete: u64,
    pub partial: u64,
    pub unknown: u64,
}

impl CostCoverage {
    pub fn complete_usd(&self) -> Option<f64> {
        (self.partial == 0 && self.unknown == 0).then_some(self.estimated_usd).flatten()
    }

    pub fn record(&mut self, lines: crate::pricing::CodexCostLines) {
        let estimated_usd = lines.total();
        self.add(Self {
            estimated_usd,
            complete: u64::from(lines.complete()),
            partial: u64::from(!lines.complete() && estimated_usd.is_some()),
            unknown: u64::from(estimated_usd.is_none()),
        });
    }

    pub fn add(&mut self, other: Self) {
        if let Some(usd) = other.estimated_usd {
            *self.estimated_usd.get_or_insert(0.0) += usd;
        }
        self.complete += other.complete;
        self.partial += other.partial;
        self.unknown += other.unknown;
    }
}

/// Codex token totals. Input includes the whole prompt when its split is unknown. Cache reads
/// and writes sum only over split inputs. Estimated costs track each response's known buckets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CodexTotals {
    pub responses: u64,
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
    pub reasoning: u64,
    pub unsplit: u64,
    pub cost: CostCoverage,
}

impl CodexTotals {
    pub(crate) fn record(&mut self, tokens: &CodexTokens, lines: crate::pricing::CodexCostLines) {
        self.responses += 1;
        if let Some(input) = tokens.normal_input() {
            self.input += input;
            self.cache_read += tokens.cached.unwrap_or_default();
            self.cache_write += tokens.cache_write.unwrap_or_default();
        } else {
            self.input += tokens.input.unwrap_or_default();
        }
        self.output += tokens.output.unwrap_or_default();
        self.reasoning += tokens.reasoning.unwrap_or_default();
        self.unsplit += u64::from(!tokens.splits());
        self.cost.record(lines);
    }

    pub fn add(&mut self, other: Self) {
        self.responses += other.responses;
        self.input += other.input;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.output += other.output;
        self.reasoning += other.reasoning;
        self.unsplit += other.unsplit;
        self.cost.add(other.cost);
    }
}

/// UTC-hour Codex usage of one owner, grouped by executing provider, exact model, tier and
/// whether the calls came from a subagent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodexHourly {
    pub hour: i64,
    pub model: String,
    pub model_provider: Option<String>,
    pub tier: crate::pricing::PromptTier,
    pub sub: bool,
    pub totals: CodexTotals,
    /// Amount and pricing gaps by token bucket, from the same calls as `totals.cost`.
    pub cost_breakdown: crate::pricing::CodexCostBreakdown,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CodexModelUsage {
    pub model: Option<String>,
    pub model_provider: Option<String>,
    pub totals: CodexTotals,
    pub tiers: BTreeMap<crate::pricing::PromptTier, CodexTotals>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CodexSessionCost {
    pub cost: CostCoverage,
    pub models: Vec<CodexModelUsage>,
}

/// A text-free projection of a transcript record. Retained before filtering so replay can
/// restore both UUID sets, including UUIDs consumed by sidechain records.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CacheEvent {
    pub byte_offset: u64,
    pub uuid: Option<String>,
    pub parent_uuid: Option<String>,
    pub user_input: bool,
    pub sidechain: bool,
    pub kind: CacheEventKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CacheEventKind {
    Node,
    Request(CacheRequest),
    Call(CacheCallFacts),
    Compact { boundary: bool },
    Turn,
    Auto,
}

/// Original request facts, not process/version-specific hashes. None and empty stay distinct.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CacheRequest {
    pub id: Option<String>,
    pub ts: Option<i64>,
    pub query_source: Option<String>,
    pub shape: Option<String>,
    pub betas: Option<Vec<String>>,
    pub keep: Option<u32>,
    pub len: u32,
}

/// The first eligible response block, independent of last-block billing in api_usage.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CacheCallFacts {
    pub msg_id: String,
    pub ts: Option<i64>,
    pub model: String,
    pub effort: Option<String>,
    pub speed: Option<String>,
    pub request_id: Option<String>,
    pub tokens: Tokens,
    pub prompt: u64,
    pub read: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IndexedCacheCall {
    pub byte_offset: u64,
    pub turn: Option<u32>,
    pub parent_msg_id: Option<String>,
    pub facts: CacheCallFacts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IndexedCacheBreak {
    pub msg_id: String,
    pub byte_offset: u64,
    pub turn: Option<u32>,
    pub model: String,
    pub rebuilt: CacheBreak,
}

/// Call-level cache query. Session selection (project/current-session/ID) is resolved by caller.
#[derive(Clone, Debug, Default)]
pub struct CacheQuery {
    pub since_ms: Option<i64>,
    pub until_ms: Option<i64>,
    pub model: Option<String>,
    pub group: Option<CacheGroup>,
}

#[derive(Clone, Copy, Debug)]
pub enum CacheGroup { Day, Project, Model }

#[derive(Clone, Debug, Default, Serialize)]
pub struct CacheRebuildStats {
    pub rebuilds: u64,
    pub written: u64,
    pub cost_usd: Option<f64>,
    pub unpriced_rebuilds: u64,
    pub median_gap_ms: Option<f64>,
    #[serde(skip)]
    pub(crate) gaps: Vec<i64>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CacheStats {
    pub calls: u64,
    pub main_thread_calls: u64,
    pub tokens: Tokens,
    pub input_tokens: u64,
    pub hit_rate: Option<f64>,
    pub write_rate: Option<f64>,
    pub uncached_rate: Option<f64>,
    pub write_1h_share: Option<f64>,
    pub rebuilds: u64,
    pub written: u64,
    pub cost_usd: Option<f64>,
    pub unpriced_rebuilds: u64,
    pub causes: std::collections::BTreeMap<String, CacheRebuildStats>,
}

/// `Db::query_cache`: Claude's calls and rebuilds (`totals`, `sessions`, `groups`), and agy's
/// cache reads and read drops apart (`agy`): agy's log tells no rebuild, its writes or causes.
/// Codex's are read by `asm cache` itself (`bin/asm/cache_codex.rs`).
#[derive(Clone, Debug, Default)]
pub struct CacheReport {
    pub totals: CacheStats,
    pub sessions: std::collections::BTreeMap<String, CacheStats>,
    pub groups: std::collections::BTreeMap<Option<String>, CacheStats>,
    /// The agy rows' own calls (`Db::agy_cache`).
    pub agy: ReadDropReport,
    /// What each session's calls in the range cost at API prices, by row key (`asm cache --sort
    /// cost`): the billing responses counted in `sessions`, subagents' included.
    pub costs: std::collections::BTreeMap<String, CostCoverage>,
}

/// Cache reads and read drops of calls (agy's), as `CacheReport` holds Claude's rebuilds: in all,
/// by row key, by group (a day, a project, a base model; `None`: a call without a time or model).
/// Not `Serialize`: JSON has no `None` key (as `CacheReport`, the CLI writes its own JSON).
#[derive(Clone, Debug, Default)]
pub struct ReadDropReport {
    pub totals: ReadDropStats,
    pub sessions: std::collections::BTreeMap<String, ReadDropStats>,
    pub groups: std::collections::BTreeMap<Option<String>, ReadDropStats>,
    /// What each row's calls counted here cost at API prices, by row key.
    pub costs: std::collections::BTreeMap<String, CostCoverage>,
}

/// What some calls read from the cache, and the drops between them (`agy::cache`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ReadDropStats {
    pub calls: u64,
    /// Their whole input: uncached and read from the cache.
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    /// `cache_read_tokens / input_tokens`; `None` without input.
    pub hit_rate: Option<f64>,
    /// Calls compared with the call before them (a pair counts at its later call).
    pub comparable_pairs: u64,
    /// Drops among them; `None` when no pair was compared: no data, which is not zero drops.
    pub read_drops: Option<u64>,
    /// Drops after a model change (`DropCause::ModelSwitch`); the others' cause is unknown.
    pub model_switch_drops: u64,
}
