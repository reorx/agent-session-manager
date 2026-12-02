//! View-model types for the UI. Everything the table renders is pre-formatted into
//! `SharedString`s so `render_td` never allocates.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use agent_session_core::format::{fmt_datetime, fmt_time, fmt_tokens, fmt_usd};
use agent_session_core::claude::model_catalog::ModelCatalog;
use agent_session_core::cost::primary_model;
use agent_session_core::model::{AgySource, Carrier, CodexSource, HistoryView, ModelUsage, Provider, Reader, RolloutForm, SessionId, SessionSummary, UNKNOWN_PROJECT};
use agent_session_core::pricing::{context_window, display_name, normalize};
use agent_session_core::session::{SessionKind, project_name};
use agent_session_core::usage::{day_start_ms, usage_day};
use chrono::{Datelike, Days, Local, Months, NaiveDate};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

/// How a session was started, or what is left of it. Claude's four come first (their order is
/// the Kind column's sort); Codex's interactive threads are `Cli` and its deleted ones `History`
/// too, the other four are Codex's own (`session::codex_kind`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Cli,
    Sdk,
    Background,
    History,
    /// A Codex thread another thread spawned, or an Antigravity subagent conversation.
    Subagent,
    /// `codex exec`.
    Exec,
    /// A Codex thread another client of Codex's app server started (`originator` says which).
    AppServer,
    /// A Codex thread nothing above fits.
    Other,
}

impl Kind {
    pub const ALL: [Kind; 8] = [Kind::Cli, Kind::Sdk, Kind::Background, Kind::History, Kind::Subagent, Kind::Exec, Kind::AppServer, Kind::Other];
    /// The kinds the Kind dropdown always lists: Claude's.
    pub const CLAUDE: [Kind; 4] = [Kind::Cli, Kind::Sdk, Kind::Background, Kind::History];

    /// Short name for the Kind filter (button value and menu rows).
    pub fn short(self) -> &'static str {
        match self {
            Kind::Cli => "CLI",
            Kind::Sdk => "SDK",
            Kind::Background => "BG",
            Kind::History => "History",
            Kind::Subagent => "Subagent",
            Kind::Exec => "Exec",
            Kind::AppServer => "App server",
            Kind::Other => "Other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Cli => "CLI",
            Kind::Sdk => "SDK (Agent SDK)",
            Kind::Background => "BG (background)",
            Kind::History => "History (record cleaned up)",
            Kind::Subagent => "Subagent (spawned by another thread)",
            Kind::Exec => "Exec (codex exec)",
            Kind::AppServer => "App server (started by another client)",
            Kind::Other => "Other",
        }
    }
}

/// Which client's sessions the table and Usage show: all, or one (the Source filter). Saved in
/// `state.json` by variant name (`"Agy"` for Antigravity).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Source {
    #[default]
    All,
    Claude,
    Codex,
    /// The Antigravity CLI (`agy`).
    Agy,
}

impl Source {
    pub const ALL: [Source; 4] = [Source::All, Source::Claude, Source::Codex, Source::Agy];

    pub fn label(self) -> &'static str {
        match self {
            Source::All => "All",
            Source::Claude => "Claude",
            Source::Codex => "Codex",
            Source::Agy => "Antigravity",
        }
    }

    pub fn matches(self, provider: Provider) -> bool {
        self.provider().is_none_or(|picked| picked == provider)
    }

    pub fn provider(self) -> Option<Provider> {
        match self {
            Self::All => None,
            Self::Claude => Some(Provider::Claude),
            Self::Codex => Some(Provider::Codex),
            Self::Agy => Some(Provider::Agy),
        }
    }

    /// The pick that shows only `provider`'s sessions.
    pub fn of(provider: Provider) -> Source {
        match provider {
            Provider::Claude => Source::Claude,
            Provider::Codex => Source::Codex,
            Provider::Agy => Source::Agy,
        }
    }
}

/// What the Project column and dropdown call the project of Codex threads whose working
/// directory nobody knows (`model::UNKNOWN_PROJECT`).
pub const UNKNOWN_PROJECT_NAME: &str = "Unknown project";

/// Preview strings are flattened to one line and cut here (the reference script's `PROMPT_LINE_LEN`).
const PREVIEW_CHARS: usize = 240;
/// Multi-line texts shown in the Metadata tab are cut here.
const DETAIL_CHARS: usize = 2000;
const NONE: &str = "—";

/// One session row, built once from a core `SessionSummary`. Display strings are pre-formatted
/// so `render_td` does no work.
pub struct SessionRow {
    pub favorite: bool,
    pub favorite_path: SharedString,
    /// The session's row key (`SessionId::row_key`): what the table, the selection and the saved
    /// state go by. Claude's is its session id.
    pub id: SharedString,
    /// Which session this is; readers, favorites and resume go by it, not by `id`.
    pub session_id: SessionId,
    /// False for a history session from before Claude Code recorded session ids: `id` is made up.
    pub id_known: bool,
    pub short_id: SharedString,
    /// The project: its real path, else Claude's encoded directory name (`SessionSummary::project_key`).
    pub project_key: SharedString,
    /// Claude's encoded project directory: where its files and its `history.jsonl` group are, and
    /// what the saved state names projects by. `None` for other providers.
    pub encoded_dir: Option<SharedString>,
    /// The directory name the saved state names this row's project by: `encoded_dir`, else (a
    /// Codex thread) its path encoded the way Claude encodes one. A project picked or hidden by
    /// name before a restart covers the Codex threads of its path(s) too, and a project of Codex
    /// threads only comes back by the name it was saved by (`saved_project_name`).
    pub dir_name: Option<SharedString>,
    /// Last segment of the project path.
    pub project: SharedString,
    pub project_path: SharedString,
    /// The transcript a regex search scans; `None` once Claude Code cleaned it up, and for a
    /// session of another source (`reader`).
    pub transcript_path: Option<PathBuf>,
    /// What reads the conversation: a transcript, input history, or Codex's history database.
    pub reader: Reader,
    pub title: SharedString,
    pub first_prompt: SharedString,
    pub last_prompt: SharedString,
    pub last_message: SharedString,
    /// `i64::MIN` when the session never got a prompt, so it sorts before everything.
    pub started_at: i64,
    pub updated_at: i64,
    pub started_fmt: SharedString,
    pub updated_fmt: SharedString,
    pub started_full: SharedString,
    pub updated_full: SharedString,
    pub prompts: u32,
    pub prompts_fmt: SharedString,
    pub size: u64,
    pub size_fmt: SharedString,
    /// Priced from token usage, subagents included.
    pub cost: Option<f64>,
    pub cost_fmt: SharedString,
    /// What Claude Code recorded itself (`cost-state`), for comparison.
    pub cc_cost_fmt: SharedString,
    /// Last main-thread prompt as a share of the model's context window.
    pub context_pct: Option<f32>,
    /// `41%`, `<1%` or a dash.
    pub context_fmt: SharedString,
    /// `412k / 1M · peak 655k`.
    pub context_detail: SharedString,
    pub tokens_fmt: SharedString,
    /// Every input token the calls sent (uncached + cache writes + cache reads): the In column.
    pub input_tokens: u64,
    pub input_fmt: SharedString,
    pub output_tokens: u64,
    pub output_fmt: SharedString,
    /// Input tokens read from the prompt cache: the Hit column.
    pub cache_read_tokens: u64,
    pub cache_read_fmt: SharedString,
    /// Their share of `input_tokens`: the Hit% column; `None` without any input.
    pub cache_hit: Option<f32>,
    pub cache_hit_fmt: SharedString,
    /// The model that cost the most (`cost::primary_model`), without its date or `[1m]`
    /// (`pricing::normalize`, as the usage ledger names models); `None` without any API call.
    /// Codex's and agy's: core's `cost::session_model` facts (agy: a base name, the first model
    /// the log named when no call was counted).
    pub primary_model: Option<SharedString>,
    /// API calls grouped by what decides their price, for the Cost tab and the projected total.
    pub model_usage: Vec<ModelUsage>,
    /// Models whose calls are left out of `cost` (no known price); empty when there are none.
    pub unpriced: SharedString,
    pub branch: SharedString,
    pub tools: u32,
    pub tools_fmt: SharedString,
    pub kind: Kind,
    // Metadata tab only.
    pub messages_fmt: SharedString,
    pub duration_fmt: SharedString,
    pub models: SharedString,
    pub permission_mode: SharedString,
    pub version: SharedString,
    pub top_tools: SharedString,
    /// Files the session changed: the project's relative to it (sorted), then the others.
    pub files_touched: Vec<SharedString>,
    /// `12 files`, or a dash.
    pub files_fmt: SharedString,
    pub subagents_fmt: SharedString,
    pub pr_url: SharedString,
    pub first_prompt_full: SharedString,
    pub last_prompt_full: SharedString,
    pub last_message_full: SharedString,
    /// Codex only: the thread's summary, what its actions work from (`actions::check`: the
    /// resume command, the rollout found again). `None` for Claude's sessions.
    pub codex: Option<Arc<SessionSummary>>,
    /// Antigravity only: the conversation's summary, what its actions work from
    /// (`actions::check`: the resume command, the transcript log found again).
    pub agy: Option<Arc<SessionSummary>>,
    /// Codex archived the thread: marked on its own, apart from Kind and source.
    pub archived: bool,
    /// Not an empty session (the Empty sessions toggle): Claude recorded a prompt; for Codex and
    /// Antigravity, a counted prompt or a first prompt (threads of `codex exec`, app-server
    /// clients and subagents have theirs only in the state database; an agy conversation
    /// without a transcript log may have only its summary's preview, C4).
    pub has_input: bool,
    /// Codex only: the Metadata tab's rows beyond the shared ones, label and value.
    pub codex_meta: Vec<(&'static str, SharedString)>,
    /// Antigravity only: the Metadata tab's rows beyond the shared ones, label and value.
    pub agy_meta: Vec<(&'static str, SharedString)>,
}

fn cut(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((byte_ix, _)) => format!("{}…", &text[..byte_ix]),
        None => text.to_string(),
    }
}

/// Flatten to one line (`⏎` marks line breaks) and cut to the preview length.
fn single_line(text: &str) -> SharedString {
    let flat = text.trim().replace("\r\n", "⏎").replace('\n', "⏎");
    if flat.is_empty() { NONE.into() } else { cut(&flat, PREVIEW_CHARS).into() }
}

fn detail_text(text: Option<&str>) -> SharedString {
    match text.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => cut(t, DETAIL_CHARS).into(),
        None => NONE.into(),
    }
}

fn or_none(text: Option<&str>) -> SharedString {
    text.filter(|t| !t.is_empty()).unwrap_or(NONE).to_string().into()
}

fn format_size(bytes: Option<u64>) -> SharedString {
    let Some(bytes) = bytes else { return NONE.into() };
    let kb = bytes as f64 / 1024.0;
    if kb < 1024.0 { format!("{kb:.0} KB").into() } else { format!("{:.1} MB", kb / 1024.0).into() }
}

fn format_duration(ms: Option<i64>) -> SharedString {
    let Some(ms) = ms.filter(|ms| *ms > 0) else { return NONE.into() };
    let minutes = ms / 60_000;
    match (minutes / 60, minutes % 60) {
        (0, 0) => format!("{}s", ms / 1000).into(),
        (0, m) => format!("{m}m").into(),
        (h, m) => format!("{h}h {m}m").into(),
    }
}

fn format_cost(usd: Option<f64>) -> SharedString {
    usd.map_or(NONE.into(), |c| fmt_usd(c).into())
}

fn format_context(pct: Option<f32>) -> SharedString {
    match pct {
        Some(p) if p < 0.01 => "<1%".into(),
        Some(p) => format!("{:.0}%", p * 100.0).into(),
        None => NONE.into(),
    }
}

fn context_detail(s: &SessionSummary, catalog: &ModelCatalog) -> SharedString {
    let codex = s.id.provider() == Provider::Codex;
    if !codex && s.context_tokens.is_none() {
        return NONE.into();
    }
    let mut text = s.context_tokens.map_or_else(|| NONE.into(), fmt_tokens);
    let window = match s.id.provider() {
        Provider::Codex => s.codex_context_window,
        // agy's window by its model's base name (`SessionSummary::context_ratio`)
        Provider::Agy => s.context_model.as_deref().and_then(agent_session_core::pricing::agy_window),
        Provider::Claude => s.context_model.as_deref().and_then(|model| context_window(catalog, model)),
    };
    if let Some(window) = window {
        text.push_str(&format!(" / {}", fmt_tokens(window)));
    }
    if let Some(peak) = s.context_peak {
        text.push_str(&format!(" · peak {}", fmt_tokens(peak)));
    }
    text.into()
}

/// An agy row's cost: the whole amount when every call it counts is priced, a positive
/// estimate of the priced ones marked `*`, otherwise unknown (`—`), never $0 for an unpriced call.
fn agy_cost(s: &SessionSummary) -> SharedString {
    let coverage = agent_session_core::cost::agy_coverage(&s.model_usage);
    match coverage.complete_usd() {
        Some(usd) => fmt_usd(usd).into(),
        None if coverage.partial + coverage.unknown > 0 => crate::usage_data::partial_cost(coverage.estimated_usd.unwrap_or_default(), 0.01, fmt_usd).into(),
        None => NONE.into(),
    }
}

/// An agy row's tokens, as Claude's (`in` is the uncached input) without a cache write.
fn agy_tokens(s: &SessionSummary) -> SharedString {
    let total = s.input_tokens_total();
    if total == 0 && s.tokens_out == 0 {
        return NONE.into();
    }
    let mut text = format!("in {} · out {} · cache read {}", fmt_tokens(s.tokens_in), fmt_tokens(s.tokens_out), fmt_tokens(s.tokens_cache_read));
    if total > 0 {
        // per mille, rounded down like the Hit% column
        let pm = s.tokens_cache_read * 1000 / total;
        text.push_str(&format!(" · hit {}.{}%", pm / 10, pm % 10));
    }
    text.into()
}

/// The models of a row without a price, an unknown one (agy's `""`) named so.
fn unpriced_names(s: &SessionSummary) -> SharedString {
    s.unpriced_models.iter().map(|m| if m.is_empty() { "unknown model" } else { m.as_str() }).collect::<Vec<_>>().join(", ").into()
}

/// The Hit% column, rounded down so that `100%` means every input token was a cache hit.
/// Integer math: `0.29 * 100.0` is 28.999….
fn format_hit(s: &SessionSummary) -> SharedString {
    let (read, total) = (s.tokens_cache_read, s.input_tokens_total());
    match total {
        0 => NONE.into(),
        _ if read > 0 && read * 100 < total => "<1%".into(),
        _ => format!("{}%", read * 100 / total).into(),
    }
}

/// A token count of the In / Hit / Out columns: a dash for a session that sent nothing.
fn format_tokens(n: u64, s: &SessionSummary) -> SharedString {
    if s.input_tokens_total() == 0 { NONE.into() } else { fmt_tokens(n).into() }
}

fn tokens_summary(s: &SessionSummary) -> SharedString {
    let t = fmt_tokens;
    let mut text = format!("in {} · out {} · cache read {} · write {}", t(s.tokens_in), t(s.tokens_out), t(s.tokens_cache_read), t(s.tokens_cache_write));
    let total = s.input_tokens_total();
    if total > 0 {
        // per mille, rounded down like the Hit% column
        let pm = s.tokens_cache_read * 1000 / total;
        text.push_str(&format!(" · hit {}.{}%", pm / 10, pm % 10));
    }
    text.into()
}

/// `files_touched` with the project's files relative to it, listed first.
fn files_touched(s: &SessionSummary) -> Vec<SharedString> {
    agent_session_core::session::files_touched(s).into_iter().map(SharedString::from).collect()
}

fn files_fmt(n: usize) -> SharedString {
    match n {
        0 => NONE.into(),
        1 => "1 file".into(),
        n => format!("{n} files").into(),
    }
}

fn top_tools(s: &SessionSummary) -> SharedString {
    let mut tools: Vec<(&String, &u32)> = s.tool_counts.iter().collect();
    tools.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let top: Vec<String> = tools.iter().take(5).map(|(name, n)| format!("{name} {n}")).collect();
    if top.is_empty() { NONE.into() } else { top.join(" · ").into() }
}

impl Kind {
    pub fn of(s: &SessionSummary) -> Kind {
        Self::from(SessionKind::of(s))
    }
}

impl From<SessionKind> for Kind {
    fn from(kind: SessionKind) -> Kind {
        match kind {
            SessionKind::History => Kind::History,
            SessionKind::Background => Kind::Background,
            SessionKind::Sdk => Kind::Sdk,
            SessionKind::Cli => Kind::Cli,
            SessionKind::Subagent => Kind::Subagent,
            SessionKind::Exec => Kind::Exec,
            SessionKind::AppServer => Kind::AppServer,
            SessionKind::Other => Kind::Other,
        }
    }
}

fn yes_no(on: bool) -> SharedString {
    if on { "yes".into() } else { "no".into() }
}

/// Where a Codex row's facts came from (`CodexThread::facts_from`), said for the Metadata tab.
fn facts_from(from: CodexSource) -> &'static str {
    match from {
        CodexSource::State => "Codex's state database",
        CodexSource::Rollout => "its rollout file (the state database could not be read)",
        CodexSource::Ledger => "ASM's Codex ledger (Codex deleted the thread)",
        CodexSource::History => "history.jsonl only (ASM never saw the thread)",
    }
}

/// The Metadata rows only a Codex thread has: where its facts came from, the raw values its
/// Kind was worked out from, the client, git, agent and fork links, where its content is, and
/// Codex's own token total, which no cost column shows (it is neither split nor priced).
fn codex_meta(s: &SessionSummary) -> Vec<(&'static str, SharedString)> {
    let Some(t) = &s.codex else { return Vec::new() };
    let raw = |v: &Option<String>| or_none(v.as_deref());
    let holdings = s.locator().codex_holdings();
    let rollout = match (&t.rollout, holdings.and_then(|h| h.rollout)) {
        (Some(path), Some(RolloutForm::Compressed)) => format!("{} (compressed)", path.display()).into(),
        (Some(path), _) => path.display().to_string().into(),
        (None, _) => NONE.into(),
    };
    let mut meta = vec![
        ("Source", "Codex".into()),
        ("Facts from", if s.favorite { "Favorite snapshot" } else { facts_from(t.facts_from) }.into()),
        ("Kind", SessionKind::of(s).as_str().into()),
        ("source", raw(&t.source)),
        ("originator", raw(&t.originator)),
        ("thread_source", raw(&t.thread_source)),
        ("Archived", yes_no(t.archived)),
        ("Thread provider", raw(&t.model_provider)),
        ("Effort", raw(&t.reasoning_effort)),
        ("Git SHA", raw(&t.git_sha)),
        ("Origin", raw(&t.git_origin_url)),
        ("Agent", raw(&t.agent_nickname)),
        ("Agent role", raw(&t.agent_role)),
        ("Agent path", raw(&t.agent_path)),
        ("Parent", raw(&t.parent_id)),
        ("Forked from", raw(&t.forked_from)),
        ("Rollout", rollout),
        ("History DB", yes_no(t.in_history_db)),
        ("Input history", yes_no(t.input_history)),
        ("State updated", t.state_updated_at.map_or(NONE.into(), |ms| fmt_datetime(Some(ms)).into())),
    ];
    if !s.codex_has_own_usage && let Some(n) = t.tokens_used {
        let source = if s.codex_usage.is_some() { "this thread’s client total from state database" } else { "client total from state database" };
        meta.push(("Codex tokens", format!("{} · {source}", fmt_tokens(n)).into()));
    }
    if let Some(snapshot) = s.locator().snapshot() {
        meta.push(("Favorite", snapshot.path.display().to_string().into()));
    }
    meta
}

/// Where an Antigravity row's facts came from (`AgySession::facts_from`), said for the Metadata tab.
fn agy_facts_from(from: AgySource) -> &'static str {
    match from {
        AgySource::SummaryDb => "Antigravity's conversation_summaries.db",
        AgySource::Transcript => "its transcript log (conversation_summaries.db could not be read)",
        AgySource::Ledger => "ASM's Antigravity ledger (Antigravity deleted the conversation)",
        AgySource::History => "history.jsonl only (ASM never saw the conversation)",
    }
}

/// `conversation_summaries.status` without agy's `CASCADE_RUN_STATUS_` prefix, lower case
/// (`idle`, `running`), with whether it was killed or is not fully idle; a dash when unknown.
fn agy_status(a: &agent_session_core::model::AgySession) -> SharedString {
    let mut parts: Vec<String> = Vec::new();
    if let Some(status) = a.status.as_deref().filter(|v| !v.is_empty()) {
        parts.push(status.strip_prefix("CASCADE_RUN_STATUS_").map_or_else(|| status.to_string(), str::to_lowercase));
    }
    if a.killed {
        parts.push("killed".into());
    }
    if a.not_fully_idle {
        parts.push("not fully idle".into());
    }
    if parts.is_empty() { NONE.into() } else { parts.join(" · ").into() }
}

/// The Metadata rows only an Antigravity conversation has: where its facts came from, its Kind,
/// run status, custom agent and subagent role, parent, steps (not the Prompts count), its
/// workspaces, and what its actions go by: the transcript log Finder shows and whether agy's
/// own conversation database is there (`agy --resume` needs it).
fn agy_meta(s: &SessionSummary) -> Vec<(&'static str, SharedString)> {
    let Some(a) = &s.agy else { return Vec::new() };
    let raw = |v: &Option<String>| or_none(v.as_deref());
    let mut meta = vec![
        ("Source", "Antigravity".into()),
        ("Facts from", if s.favorite { "Favorite snapshot" } else { agy_facts_from(a.facts_from) }.into()),
        ("Kind", SessionKind::of(s).as_str().into()),
        ("Status", agy_status(a)),
        ("Agent", raw(&a.agent_name)),
        ("Subagent role", raw(&a.agent_role)),
        ("Parent", raw(&a.parent_id)),
        ("Depth", a.nesting_depth.to_string().into()),
        ("Steps", a.step_count.to_string().into()),
        ("Workspaces", if a.workspaces.is_empty() { NONE.into() } else { a.workspaces.join(" · ").into() }),
        ("Transcript", a.transcript_path.as_ref().map_or(NONE.into(), |p| p.display().to_string().into())),
        ("Conversation DB", yes_no(a.has_conv_db)),
        ("Input history", yes_no(a.input_history)),
    ];
    if let Some(snapshot) = s.locator().snapshot() {
        meta.push(("Favorite", snapshot.path.display().to_string().into()));
    }
    meta
}

impl SessionRow {
    pub fn provider(&self) -> Provider {
        self.session_id.provider()
    }

    /// A Codex thread (`codex` holds its summary).
    pub fn is_codex(&self) -> bool {
        self.provider() == Provider::Codex
    }

    /// An Antigravity conversation (`agy` holds its summary).
    pub fn is_agy(&self) -> bool {
        self.provider() == Provider::Agy
    }

    /// A Claude session: the only source with a directory of its own for its project (A9).
    pub fn is_claude(&self) -> bool {
        self.provider() == Provider::Claude
    }

    pub(crate) fn codex_history_view(&self) -> Option<HistoryView> {
        self.codex.as_deref().and_then(SessionSummary::history_view)
    }

    /// The log an agy row's conversation and export are read from, as the scan found it
    /// (`Locator::agy_log`); `None` for another source's row and an agy row without one.
    pub(crate) fn agy_log(&self) -> Option<&Path> {
        self.agy.as_deref().and_then(|s| s.locator().agy_log())
    }

    /// Its conversation is read with the search's scope and labels (`CodexScope`), so that its
    /// cards mark as many hits as the search counted: a Codex thread's, an agy conversation's log.
    pub(crate) fn reads_scoped(&self) -> bool {
        matches!(self.reader, Reader::CodexHistory | Reader::AgyTranscript)
    }

    /// A Codex or agy row that a scan moved to another reader or another carrier than `old` (a
    /// log that turned up or went, a fork's history): its conversation is read again. Claude's
    /// rows are not.
    pub(crate) fn reads_elsewhere_than(&self, old: &SessionRow) -> bool {
        (self.is_codex() || self.is_agy())
            && (self.reader != old.reader || self.codex_history_view() != old.codex_history_view() || self.agy_log() != old.agy_log())
    }

    /// Why the Conversation tab has nothing (or only prompts) to show, in the words of the row's
    /// source: an agy row's from `Locator::unreadable_reason` (C6).
    pub(crate) fn unreadable_reason(&self) -> String {
        if let Some(s) = &self.agy {
            return s.locator().unreadable_reason().unwrap_or_else(|| crate::actions::UNSUPPORTED.to_string());
        }
        self.codex.as_ref().and_then(|s| s.locator().unreadable()).map_or_else(|| crate::actions::UNSUPPORTED.to_string(), |why| why.reason())
    }

    /// The row belongs to `project` as a filter names it: by project key, or by the directory
    /// name the saved state keeps (`dir_name`), every source's rows alike. A directory name
    /// behind two paths covers both.
    pub fn in_project(&self, project: &str) -> bool {
        self.project_key.as_ref() == project || self.dir_name.as_deref() == Some(project)
    }

    pub fn from_summary(s: &SessionSummary, catalog: &ModelCatalog) -> SessionRow {
        let short_id = if s.id_known { s.id.native().chars().take(8).collect() } else { "(unknown)".to_string() };
        let files = files_touched(s);
        let codex = s.codex.is_some();
        let agy = s.agy.is_some();
        // a source whose counts, activity and first prompt come from its own records
        let other = codex || agy;
        let u = s;
        let usage = s.codex_usage.as_deref();
        let context_pct = u.context_ratio(catalog).map(|r| r as f32);
        let unsplit: u64 = usage.into_iter().flat_map(|u| &u.models).map(|m| m.totals.unsplit).sum();
        let token_fmt = |n| if usage.is_some() { fmt_tokens(n).into() } else { format_tokens(n, u) };
        let hit_fmt = if unsplit == 0 { format_hit(u) } else { NONE.into() };
        let read_fmt = if unsplit == 0 { token_fmt(u.tokens_cache_read) }
            else { crate::usage_data::cache_bucket_tokens(u.tokens_cache_read, unsplit).into() };
        let tokens_fmt = if codex {
            usage.map_or(NONE.into(), |_| {
                let hit = if unsplit == 0 && u.input_tokens_total() > 0 { format!(" · hit {hit_fmt}") } else { String::new() };
                let missing = if unsplit > 0 { format!(" · {unsplit} calls missing input split") } else { String::new() };
                format!("in {} · out {} · cache read {read_fmt}{hit}{missing}", fmt_tokens(u.input_tokens_total()), fmt_tokens(u.tokens_out)).into()
            })
        } else if agy {
            agy_tokens(u)
        } else {
            tokens_summary(u)
        };
        let cost_fmt = match usage.map(|usage| usage.cost) {
            _ if agy => agy_cost(s),
            Some(c) if (c.partial + c.unknown > 0) || s.has_codex_client_total() => {
                crate::usage_data::partial_cost(c.estimated_usd.unwrap_or_default(), 0.01, fmt_usd).into()
            }
            _ => format_cost(u.cost_usd),
        };
        let primary = if codex {
            usage.and_then(|u| u.display_model()).and_then(|m| m.model.as_deref())
                .or_else(|| s.models.iter().next().map(String::as_str))
        } else if agy {
            // core's, as `asm` has it: without usage, the base name of the first model its log named
            agent_session_core::cost::session_model(s)
        } else {
            primary_model(&s.model_usage).map(normalize)
        };
        // Codex's and agy's conversation counts are independent of rollout usage and not read yet.
        let unread = |known: SharedString| if other { SharedString::from(NONE) } else { known };
        // 0 is core's word for a Codex thread's or agy conversation's activity not known (no 1970
        // date); it still sorts as the oldest
        let no_activity = other && s.updated_at == 0;
        let project = match s.project_key.as_str() {
            UNKNOWN_PROJECT => UNKNOWN_PROJECT_NAME.to_string(),
            _ => project_name(s),
        };
        SessionRow {
            favorite: s.favorite,
            favorite_path: if s.favorite { s.locator().snapshot().map(|snapshot| &snapshot.path).or(s.file_path.as_ref()).map(|p| p.display().to_string()).unwrap_or_default().into() } else { NONE.into() },
            id: s.id.row_key().to_string().into(),
            session_id: s.id.clone(),
            id_known: s.id_known,
            short_id: short_id.into(),
            project_key: s.project_key.clone().into(),
            encoded_dir: s.encoded_dir.clone().map(Into::into),
            dir_name: s
                .encoded_dir
                .clone()
                .or_else(|| s.project_key.starts_with('/').then(|| agent_session_core::claude::paths::encode_project_path(&s.project_key)))
                .map(Into::into),
            project: project.into(),
            project_path: or_none(s.project_path.as_deref().or(s.cwd.as_deref())),
            transcript_path: s.locator().record_file().map(Path::to_path_buf),
            reader: match (s.locator().reader(), s.locator().carrier, s.locator().codex_holdings()) {
                (Reader::Unsupported, Carrier::History, Some(facts)) if facts.input_history => Reader::History,
                (reader, _, _) => reader,
            },
            title: single_line(s.display_title()),
            first_prompt: single_line(&s.first_prompt),
            last_prompt: single_line(s.last_prompt.as_deref().unwrap_or("")),
            last_message: single_line(s.last_message.as_deref().unwrap_or("")),
            started_at: s.started_at.unwrap_or(i64::MIN),
            updated_at: s.updated_at,
            started_fmt: s.started_at.map_or(NONE.into(), |ms| fmt_time(Some(ms)).into()),
            updated_fmt: if no_activity { NONE.into() } else { fmt_time(Some(s.updated_at)).into() },
            started_full: s.started_at.map_or(NONE.into(), |ms| fmt_datetime(Some(ms)).into()),
            updated_full: if no_activity { NONE.into() } else { fmt_datetime(Some(s.updated_at)).into() },
            prompts: s.user_msg_count,
            // a Codex count is of history.jsonl's prompts only, which may have none of them
            prompts_fmt: if codex && s.user_msg_count == 0 { NONE.into() } else { s.user_msg_count.to_string().into() },
            size: s.file_size.unwrap_or(0),
            size_fmt: format_size(s.file_size),
            cost: u.cost_usd,
            cost_fmt,
            cc_cost_fmt: if agy { NONE.into() } else { format_cost(s.total_cost_usd) },
            context_pct,
            context_fmt: format_context(context_pct),
            context_detail: context_detail(u, catalog),
            tokens_fmt,
            input_tokens: u.input_tokens_total(),
            input_fmt: token_fmt(u.input_tokens_total()),
            output_tokens: u.tokens_out,
            output_fmt: token_fmt(u.tokens_out),
            cache_read_tokens: u.tokens_cache_read,
            cache_read_fmt: read_fmt,
            cache_hit: (unsplit == 0).then(|| u.cache_hit_ratio().map(|r| r as f32)).flatten(),
            cache_hit_fmt: hit_fmt,
            primary_model: primary.map(|m| SharedString::from(m.to_string())),
            model_usage: u.model_usage.clone(),
            unpriced: unpriced_names(u),
            branch: or_none(s.git_branch.as_deref()),
            tools: s.tool_use_count,
            tools_fmt: unread(s.tool_use_count.to_string().into()),
            kind: Kind::of(s),
            messages_fmt: unread((s.user_msg_count + s.assistant_msg_count).to_string().into()),
            duration_fmt: format_duration(s.duration_ms),
            models: if s.models.is_empty() { NONE.into() } else { s.models.iter().cloned().collect::<Vec<_>>().join(", ").into() },
            permission_mode: or_none(s.permission_mode.as_deref()),
            version: or_none(s.cc_version.as_deref()),
            top_tools: top_tools(s),
            files_fmt: files_fmt(files.len()),
            files_touched: files,
            subagents_fmt: s.subagent_count.to_string().into(),
            pr_url: or_none(s.pr_url.as_deref()),
            first_prompt_full: detail_text(Some(&s.first_prompt)),
            last_prompt_full: detail_text(s.last_prompt.as_deref()),
            last_message_full: detail_text(s.last_message.as_deref()),
            codex: codex.then(|| Arc::new(s.clone())),
            agy: agy.then(|| Arc::new(s.clone())),
            archived: s.codex.as_ref().is_some_and(|t| t.archived),
            has_input: s.user_msg_count > 0 || (other && !s.first_prompt.trim().is_empty()),
            codex_meta: codex_meta(s),
            agy_meta: agy_meta(s),
        }
    }
}

/// What fills the window between the toolbar and the status bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum MainView {
    /// The session table and the detail panel.
    #[default]
    Sessions,
    /// What the calls cost and how many tokens they took, by hour or day.
    Usage,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum DisplayMode {
    Title,
    #[default]
    FirstPrompt,
    LastPrompt,
    LastMessage,
}

impl DisplayMode {
    pub const ALL: [DisplayMode; 4] = [
        DisplayMode::Title,
        DisplayMode::FirstPrompt,
        DisplayMode::LastPrompt,
        DisplayMode::LastMessage,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DisplayMode::Title => "Title",
            DisplayMode::FirstPrompt => "First prompt",
            DisplayMode::LastPrompt => "Last prompt",
            DisplayMode::LastMessage => "Last message",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            DisplayMode::Title => "⌘1",
            DisplayMode::FirstPrompt => "⌘2",
            DisplayMode::LastPrompt => "⌘3",
            DisplayMode::LastMessage => "⌘4",
        }
    }

    pub fn preview(self, row: &SessionRow) -> SharedString {
        match self {
            DisplayMode::Title => row.title.clone(),
            DisplayMode::FirstPrompt => row.first_prompt.clone(),
            DisplayMode::LastPrompt => row.last_prompt.clone(),
            DisplayMode::LastMessage => row.last_message.clone(),
        }
    }
}

/// Search scope: which message roles a query runs against.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ScopeSet {
    pub user: bool,
    pub assistant: bool,
    pub tools: bool,
}

impl Default for ScopeSet {
    fn default() -> Self {
        Self { user: true, assistant: true, tools: false }
    }
}

impl ScopeSet {
    pub const ITEMS: [(&'static str, &'static str); 3] =
        [("User", "prompts"), ("Assistant", "replies"), ("Tools", "regex only")];

    pub fn get(&self, ix: usize) -> bool {
        match ix {
            0 => self.user,
            1 => self.assistant,
            _ => self.tools,
        }
    }

    pub fn toggle(&mut self, ix: usize) {
        match ix {
            0 => self.user = !self.user,
            1 => self.assistant = !self.assistant,
            _ => self.tools = !self.tools,
        }
    }

    pub fn label(&self) -> String {
        match (self.user, self.assistant, self.tools) {
            (true, true, true) => "All".into(),
            (true, true, false) => "Both".into(),
            (false, false, false) => "None".into(),
            _ => {
                let mut on = Vec::new();
                if self.user {
                    on.push("User");
                }
                if self.assistant {
                    on.push("Assistant");
                }
                if self.tools {
                    on.push("Tools");
                }
                on.join(", ")
            }
        }
    }
}

/// Which session kinds the table shows. Every kind is on by default, and a kind a saved file
/// does not mention stays on.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct KindSet {
    pub cli: bool,
    pub sdk: bool,
    pub bg: bool,
    pub history: bool,
    pub subagent: bool,
    pub exec: bool,
    pub app_server: bool,
    pub other: bool,
}

impl Default for KindSet {
    fn default() -> Self {
        Self { cli: true, sdk: true, bg: true, history: true, subagent: true, exec: true, app_server: true, other: true }
    }
}

impl KindSet {
    pub fn select(&mut self, kind: Kind) {
        *self.flag_mut(kind) = true;
    }

    pub fn contains(&self, kind: Kind) -> bool {
        *self.flag(kind)
    }

    pub fn toggle(&mut self, kind: Kind) {
        let on = self.flag_mut(kind);
        *on = !*on;
    }

    fn flag(&self, kind: Kind) -> &bool {
        match kind {
            Kind::Cli => &self.cli,
            Kind::Sdk => &self.sdk,
            Kind::Background => &self.bg,
            Kind::History => &self.history,
            Kind::Subagent => &self.subagent,
            Kind::Exec => &self.exec,
            Kind::AppServer => &self.app_server,
            Kind::Other => &self.other,
        }
    }

    fn flag_mut(&mut self, kind: Kind) -> &mut bool {
        match kind {
            Kind::Cli => &mut self.cli,
            Kind::Sdk => &mut self.sdk,
            Kind::Background => &mut self.bg,
            Kind::History => &mut self.history,
            Kind::Subagent => &mut self.subagent,
            Kind::Exec => &mut self.exec,
            Kind::AppServer => &mut self.app_server,
            Kind::Other => &mut self.other,
        }
    }

    /// The Kind button's value over the kinds the dropdown offers (`offered_kinds`): `All`,
    /// `None`, or the short names of those on.
    pub fn label(&self, offered: &[Kind]) -> String {
        let on: Vec<&str> = offered.iter().filter(|k| self.contains(**k)).map(|k| k.short()).collect();
        match on.len() {
            0 => "None".into(),
            n if n == offered.len() => "All".into(),
            _ => on.join(", "),
        }
    }
}

/// The kinds the Kind dropdown lists: Claude's four always, a Codex kind when some listed
/// session has it or it is off (so it can be turned on again). With Claude's sessions only the
/// dropdown is what it was before Codex.
pub fn offered_kinds(kinds: &KindSet, counts: &[usize; Kind::ALL.len()]) -> Vec<Kind> {
    Kind::ALL.into_iter().filter(|k| Kind::CLAUDE.contains(k) || counts[*k as usize] > 0 || !kinds.contains(*k)).collect()
}

/// Sessions per source as the Source dropdown counts them, indexed like `Source::ALL`.
pub fn source_counts<'a>(rows: impl Iterator<Item = &'a Arc<SessionRow>>) -> [usize; Source::ALL.len()] {
    let mut counts = [0; Source::ALL.len()];
    let ix = |source: Source| Source::ALL.iter().position(|s| *s == source).unwrap_or(0);
    for row in rows {
        counts[0] += 1;
        counts[ix(Source::of(row.provider()))] += 1;
    }
    counts
}

/// The picks the Source dropdown lists, with their place in `Source::ALL` (and `counts`): All,
/// Claude and Codex always; Antigravity when some session is agy's or it is the pick (so it can
/// be undone). With Claude's and Codex's sessions only the dropdown is what it was before agy.
pub fn offered_sources(current: Source, counts: &[usize; Source::ALL.len()]) -> Vec<(usize, Source)> {
    Source::ALL.into_iter().enumerate().filter(|(ix, source)| *source != Source::Agy || counts[*ix] > 0 || current == *source).collect()
}

/// Sessions per kind, indexed by `Kind as usize`.
pub fn kind_counts<'a>(rows: impl Iterator<Item = &'a Arc<SessionRow>>) -> [usize; Kind::ALL.len()] {
    let mut counts = [0; Kind::ALL.len()];
    for row in rows {
        counts[row.kind as usize] += 1;
    }
    counts
}

/// Updated-time filter presets.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum RangePreset {
    Today,
    Days3,
    Days7,
    Days30,
    #[default]
    Any,
    ThisMonth,
    LastMonth,
    /// A picked start and end day, both included.
    Custom,
}

impl RangePreset {
    /// Menu order; a separator goes before `Custom`.
    pub const ALL: [RangePreset; 8] = [
        RangePreset::Today,
        RangePreset::Days3,
        RangePreset::Days7,
        RangePreset::Days30,
        RangePreset::Any,
        RangePreset::ThisMonth,
        RangePreset::LastMonth,
        RangePreset::Custom,
    ];

    /// Button value.
    pub fn label(self) -> &'static str {
        match self {
            RangePreset::Today => "Today",
            RangePreset::Days3 => "3 days",
            RangePreset::Days7 => "7 days",
            RangePreset::Days30 => "30 days",
            RangePreset::Any => "Any time",
            RangePreset::ThisMonth => "This month",
            RangePreset::LastMonth => "Last month",
            RangePreset::Custom => "Custom",
        }
    }

    pub fn menu_label(self) -> &'static str {
        match self {
            RangePreset::Custom => "Custom range…",
            other => other.label(),
        }
    }

    /// The range Custom starts with: this month up to today.
    pub fn default_custom(today: NaiveDate) -> (NaiveDate, NaiveDate) {
        (today.with_day(1).unwrap_or(today), today)
    }

    /// `[since, until)` for `updated_at` (ms since epoch), `None` for an open end. `today` is a
    /// usage day (`today_at`): every day here starts at 4:00 local.
    pub fn bounds_on(self, today: NaiveDate, custom: Option<(NaiveDate, NaiveDate)>) -> (Option<i64>, Option<i64>) {
        let start = |day: NaiveDate| Some(day_start_ms(day, &Local));
        let days_back = |days: u64| (start(today.checked_sub_days(Days::new(days)).unwrap_or(today)), None);
        let month = today.with_day(1).unwrap_or(today);
        match self {
            RangePreset::Today => days_back(0),
            RangePreset::Days3 => days_back(2),
            RangePreset::Days7 => days_back(6),
            RangePreset::Days30 => days_back(29),
            RangePreset::Any => (None, None),
            RangePreset::ThisMonth => (start(month), None),
            RangePreset::LastMonth => (month.checked_sub_months(Months::new(1)).and_then(start), start(month)),
            RangePreset::Custom => {
                let (first, last) = custom.unwrap_or_else(|| Self::default_custom(today));
                (start(first), last.succ_opt().and_then(start))
            }
        }
    }
}

/// The usage day `now_ms` (ms since epoch) falls in: days start at 4:00 local, so at 3:00 it is
/// still the calendar day before. The one rule for Today in the range presets, the date picker
/// and the status bar.
pub fn today_at(now_ms: i64) -> NaiveDate {
    usage_day(now_ms, &Local)
}

/// The usage days a jump from the Usage view brought along (`Filter::active`): only sessions
/// with a call in them show. Fixed days, both included, not a preset: a jump from Today shows
/// that day's sessions even after 4:00 has moved Today on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ActiveRange {
    pub first: NaiveDate,
    pub last: NaiveDate,
}

impl ActiveRange {
    /// `11-12` or `11-01 – 11-12`; a range across a new year or outside `year` (this year) says
    /// its year, as the Usage view's range titles do.
    pub fn label(&self, year: i32) -> String {
        let (first, last) = (self.first, self.last);
        let first_fmt = if first.year() == year && last.year() == year { first.format("%m-%d") } else { first.format("%Y-%m-%d") };
        if first == last {
            return first_fmt.to_string();
        }
        let last_fmt = if last.year() == first.year() { last.format("%m-%d") } else { last.format("%Y-%m-%d") };
        format!("{first_fmt} – {last_fmt}")
    }
}

/// What the usage data says of a session's calls in the Active filter's days.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CallsInRange {
    /// None at all.
    None,
    /// Some, none of them of the Model filter's model.
    OtherModels,
    /// Some of the Model filter's model, or some at all when no model is picked.
    Picked,
}

/// Which projects each directory name stands for, from every row of the table, Claude's and
/// Codex's alike (`SessionRow::dir_name`: a Claude session's `encoded_dir`, a Codex thread's path
/// encoded). Codex threads find their project by it: a Codex thread, which has no directory of
/// its own, answers to every name its project is known by, Claude's truncated-and-hashed
/// directory of a long path too, which its own encoded path is not (A7). A Claude session answers
/// to its own directory only, as before (A9, `Filter::in_project`). Built from all rows, never
/// from filtered or hidden ones; a project of Codex threads only is known by its encoded path
/// alone.
#[derive(Default)]
pub struct ProjectAliases {
    keys_of: HashMap<SharedString, BTreeSet<SharedString>>,
    names_of: HashMap<SharedString, BTreeSet<SharedString>>,
}

impl ProjectAliases {
    pub fn of_rows<'a>(rows: impl Iterator<Item = &'a Arc<SessionRow>>) -> ProjectAliases {
        let mut out = ProjectAliases::default();
        for row in rows {
            let Some(name) = &row.dir_name else { continue };
            out.keys_of.entry(name.clone()).or_default().insert(row.project_key.clone());
            out.names_of.entry(row.project_key.clone()).or_default().insert(name.clone());
        }
        out
    }

    /// Project `key` is (one of) what `name`, a project key or a directory name, stands for.
    pub fn covers(&self, name: &str, key: &str) -> bool {
        key == name || self.keys_of.get(name).is_some_and(|keys| keys.contains(key))
    }

    /// The projects directory name `name` stands for.
    pub fn keys_of(&self, name: &str) -> impl Iterator<Item = &SharedString> {
        self.keys_of.get(name).into_iter().flatten()
    }

    /// The directory names project `key` is known by.
    pub fn names_of(&self, key: &str) -> impl Iterator<Item = &SharedString> {
        self.names_of.get(key).into_iter().flatten()
    }

    /// Give each Project dropdown entry with Codex threads or Antigravity conversations among
    /// `rows` (those it was counted from) every name of its project, as those answer to all of
    /// them, not only the names of `rows` (which leave out empty sessions while those are not
    /// shown). An entry of Claude sessions only keeps the names of its rows, as before (A9).
    pub fn fill<'a>(&self, entries: &mut [ProjectEntry], rows: impl Iterator<Item = &'a Arc<SessionRow>>) {
        let with_codex: HashSet<&SharedString> = rows.filter(|r| !r.is_claude()).map(|r| &r.project_key).collect();
        for entry in entries.iter_mut().filter(|e| with_codex.contains(&e.key)) {
            entry.aliases.extend(self.names_of(&entry.key).cloned());
        }
    }
}

/// The table's `ProjectAliases` riding in a `Filter`: `SessionTableDelegate` puts its own in
/// whenever its rows change and on every `set_filter`, so each copy of the table's filter matches
/// names as the table does. Not a pick: two filters that differ only in it are equal, and it is
/// never saved.
#[derive(Clone, Default)]
pub struct TableAliases(pub Arc<ProjectAliases>);

impl PartialEq for TableAliases {
    fn eq(&self, _: &TableAliases) -> bool {
        true
    }
}

impl std::fmt::Debug for TableAliases {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TableAliases({} names)", self.0.keys_of.len())
    }
}

/// Filter applied to the table rows before sorting.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Filter {
    pub favorites_only: bool,
    /// `project_key` of the only project to show.
    pub project: Option<SharedString>,
    pub since_ms: Option<i64>,
    /// Exclusive upper bound for `updated_at`.
    pub until_ms: Option<i64>,
    /// Sessions that never got a human prompt are hidden unless this is set.
    pub show_empty: bool,
    pub kinds: KindSet,
    /// Only sessions whose main model is this one; under `active`, only sessions that called
    /// it in those days (the Active set is worked out with it, as Usage counts).
    pub model: Option<SharedString>,
    /// The source of a menu pick. Older saved picks carry only a model key.
    pub model_source: Option<Provider>,
    /// `project_key`s whose sessions never show (noise such as a probe tool's directory).
    pub hidden_projects: BTreeSet<SharedString>,
    /// Only sessions with a call in these days (a jump from Usage), of `model` when one is
    /// picked. `matches` does not look at it: the table holds the sessions that had one
    /// (`SessionTableDelegate::set_active_ids`). Never saved.
    pub active: Option<ActiveRange>,
    /// Which client's sessions show.
    pub source: Source,
    /// What the names in `project` and `hidden_projects` stand for (`TableAliases`).
    pub aliases: TableAliases,
}

impl Filter {
    pub fn matches(&self, row: &SessionRow) -> bool {
        self.favorite_ok(row)
            && self.project_ok(row)
            && self.updated_ok(row)
            && self.prompts_ok(row)
            && !self.hides(row)
            && self.model_ok(row)
            && self.kinds.contains(row.kind)
            && self.source.matches(row.provider())
    }

    fn favorite_ok(&self, row: &SessionRow) -> bool {
        !self.favorites_only || row.favorite
    }

    fn project_ok(&self, row: &SessionRow) -> bool {
        self.project.as_ref().is_none_or(|p| self.in_project(row, p))
    }

    /// `row` belongs to `project` as a filter names it: by its own key or directory name
    /// (`SessionRow::in_project`); a Codex thread or an Antigravity conversation also by any
    /// name its project is known by (`aliases`). A Claude session answers to its own directory
    /// only, as in 1.0 (A9: a path in two Claude directories is two names, each of its own
    /// sessions).
    pub fn in_project(&self, row: &SessionRow, project: &str) -> bool {
        row.in_project(project) || (!row.is_claude() && self.aliases.0.covers(project, &row.project_key))
    }

    /// `row`'s project is hidden: by its key, or by its directory name as the saved state keeps
    /// it; a Codex thread or an Antigravity conversation also by any other name of its project
    /// (the Claude directory of its path), a Claude session by its own directory only, as in 1.0
    /// (A9).
    pub fn hides(&self, row: &SessionRow) -> bool {
        self.hidden_projects.contains(&row.project_key)
            || row.dir_name.as_ref().is_some_and(|dir| self.hidden_projects.contains(dir))
            || (!row.is_claude() && self.aliases.0.names_of(&row.project_key).any(|name| self.hidden_projects.contains(name)))
    }

    fn updated_ok(&self, row: &SessionRow) -> bool {
        self.since_ms.is_none_or(|since| row.updated_at >= since) && self.until_ms.is_none_or(|until| row.updated_at < until)
    }

    fn prompts_ok(&self, row: &SessionRow) -> bool {
        self.show_empty || row.has_input
    }

    /// The Model pick lets `row` through. Under Active the pick is the calls' model and the
    /// Active set has already decided.
    fn model_ok(&self, row: &SessionRow) -> bool {
        self.active.is_some() || self.main_model_ok(row)
    }

    fn main_model_ok(&self, row: &SessionRow) -> bool {
        self.model.is_none() || row.primary_model.as_deref().is_some_and(|m| self.model_is_picked(row.provider(), m))
    }

    pub fn model_is_picked(&self, source: Provider, key: &str) -> bool {
        self.model_source.is_none_or(|picked| picked == source)
            && self.model.as_deref().is_some_and(|picked| key == model_key(source, picked))
    }

    /// The filter that lets `row` through with as little changed as possible, and the names of
    /// what changed, in toolbar order: Updated → any time, Project → all, Kind → the row's kind
    /// on, Model → all, Source → all, Favorites only → off, Empty sessions → shown, Active → off. `calls`
    /// says what the row called in the Active days: nothing takes Active off (and the main
    /// model decides the Model pick again), other models than the pick take the pick off.
    /// Hidden projects stay hidden: the caller checks them first.
    pub fn relaxed_for(&self, row: &SessionRow, calls: CallsInRange) -> (Filter, Vec<&'static str>) {
        let active_off = self.active.is_some() && calls == CallsInRange::None;
        let model_off = match self.active {
            Some(_) if !active_off => self.model.is_some() && calls == CallsInRange::OtherModels,
            _ => !self.main_model_ok(row),
        };
        let mut out = self.clone();
        let mut names = Vec::new();
        if !self.updated_ok(row) {
            (out.since_ms, out.until_ms) = (None, None);
            names.push("Updated");
        }
        if !self.project_ok(row) {
            out.project = None;
            names.push("Project");
        }
        if !self.kinds.contains(row.kind) {
            out.kinds.toggle(row.kind);
            names.push("Kind");
        }
        if model_off {
            out.model = None;
            out.model_source = None;
            names.push("Model");
        }
        if !self.source.matches(row.provider()) {
            out.source = Source::All;
            names.push("Source");
        }
        if !self.favorite_ok(row) {
            out.favorites_only = false;
            names.push("Favorites");
        }
        if !self.prompts_ok(row) {
            out.show_empty = true;
            names.push("Empty sessions");
        }
        if active_off {
            out.active = None;
            names.push("Active");
        }
        (out, names)
    }

    /// Hide a project; when that hides the picked one (it, or the last listed project of the
    /// directory name an older saved state picked) the filter goes back to all projects.
    pub fn hide_project<'a>(&mut self, key: SharedString, rows: impl Iterator<Item = &'a Arc<SessionRow>>) {
        self.hidden_projects.insert(key.clone());
        let Some(picked) = self.project.clone() else { return };
        let mut of_picked = rows.filter(|r| self.in_project(r, &picked)).peekable();
        if picked == key || (of_picked.peek().is_some() && of_picked.all(|r| self.hides(r))) {
            self.project = None;
        }
    }

    /// Show project `key` again. A directory name hidden by an older saved state that covers it
    /// (a name of a row of it, or of the project in `aliases`) stops hiding; the other projects
    /// of that directory stay hidden, now by their own keys.
    pub fn show_project<'a>(&mut self, key: &str, rows: impl Iterator<Item = &'a Arc<SessionRow>> + Clone) {
        self.hidden_projects.remove(key);
        let aliases = self.aliases.0.clone();
        let covering: Vec<SharedString> = self
            .hidden_projects
            .iter()
            .filter(|name| aliases.covers(name, key) || rows.clone().any(|r| r.project_key.as_ref() == key && r.dir_name.as_ref() == Some(*name)))
            .cloned()
            .collect();
        for name in covering {
            self.hidden_projects.remove(&name);
            let of_rows = rows.clone().filter(|r| r.dir_name.as_ref() == Some(&name)).map(|r| r.project_key.clone());
            let others: BTreeSet<SharedString> = aliases.keys_of(&name).cloned().chain(of_rows).filter(|k| k.as_ref() != key).collect();
            self.hidden_projects.extend(others);
        }
    }
}

/// How the saved state names project `key`: by Claude's encoded directory, as it always has (an
/// older version reading the same `state.json` finds it), from a Claude row of the project, else
/// encoded from the path, which is what its Codex rows answer to (`SessionRow::dir_name`). A key
/// that is a directory name already stays as it is.
pub fn saved_project_name<'a>(key: &str, mut rows: impl Iterator<Item = &'a Arc<SessionRow>>) -> String {
    match rows.find_map(|r| (r.project_key.as_ref() == key).then(|| r.encoded_dir.clone()).flatten()) {
        Some(name) => name.to_string(),
        None if key.starts_with('/') => agent_session_core::claude::paths::encode_project_path(key),
        None => key.to_string(),
    }
}

/// One entry of the Project dropdown.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectEntry {
    pub key: SharedString,
    pub name: SharedString,
    pub count: usize,
    pub last_updated: i64,
    /// Directory names of the project's sessions (`SessionRow::dir_name`): what the saved state
    /// names it by.
    pub aliases: BTreeSet<SharedString>,
}

impl ProjectEntry {
    /// The project is (one of) what a filter's `project` names (`SessionRow::in_project`).
    pub fn covers(&self, project: &str) -> bool {
        self.key.as_ref() == project || self.aliases.iter().any(|a| a.as_ref() == project)
    }
}

/// The entry that names what a filter's `project` picks: the project with that key, else the most
/// recently active one in the directory of that name.
pub fn entry_for<'a>(entries: &'a [ProjectEntry], project: &str) -> Option<&'a ProjectEntry> {
    entries.iter().find(|e| e.key.as_ref() == project).or_else(|| entries.iter().find(|e| e.covers(project)))
}

/// Distinct projects of `rows`, most recently active first.
pub fn project_entries<'a>(rows: impl Iterator<Item = &'a Arc<SessionRow>>) -> Vec<ProjectEntry> {
    let mut by_key: HashMap<SharedString, ProjectEntry> = HashMap::new();
    for row in rows {
        let entry = by_key.entry(row.project_key.clone()).or_insert_with(|| ProjectEntry {
            key: row.project_key.clone(),
            name: row.project.clone(),
            count: 0,
            last_updated: i64::MIN,
            aliases: BTreeSet::new(),
        });
        entry.count += 1;
        entry.last_updated = entry.last_updated.max(row.updated_at);
        if entry.name == entry.key || entry.aliases.contains(&entry.name) {
            // a row without a path is named by its directory (or its key); any sibling with a real
            // path names the project
            entry.name = row.project.clone();
        }
        entry.aliases.extend(row.dir_name.clone());
    }
    let mut out: Vec<ProjectEntry> = by_key.into_values().collect();
    out.sort_by(|a, b| b.last_updated.cmp(&a.last_updated).then_with(|| a.name.cmp(&b.name)));
    out
}

pub fn model_key(source: Provider, model: &str) -> &str {
    match source {
        Provider::Claude => normalize(model),
        Provider::Codex => model,
        // agy's effort levels as one model, as the Usage view groups them
        Provider::Agy => agent_session_core::pricing::agy_base_model(model),
    }
}

pub fn model_name(source: Provider, model: &str) -> SharedString {
    match source {
        // agy's Claude models as Claude's (`Opus 5.5`), its Gemini ones as they are
        Provider::Claude | Provider::Agy => display_name(model).into(),
        Provider::Codex => model.to_owned().into(),
    }
}

/// One Model dropdown entry, with its session or call count.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelEntry {
    pub source: Provider,
    pub model: SharedString,
    pub name: SharedString,
    pub count: usize,
}

impl ModelEntry {
    pub fn new(source: Provider, model: &str, count: usize) -> Self {
        let model = model_key(source, model);
        Self { source, model: model.to_owned().into(), name: model_name(source, model), count }
    }

    pub fn sort(entries: &mut [Self]) {
        entries.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.model.cmp(&b.model)).then_with(|| a.source.cmp(&b.source)));
    }
}

/// Distinct main models of `rows`, most sessions first.
pub fn model_entries<'a>(rows: impl Iterator<Item = &'a Arc<SessionRow>>) -> Vec<ModelEntry> {
    let mut counts: HashMap<(Provider, SharedString), usize> = HashMap::new();
    for row in rows {
        if let Some(model) = &row.primary_model {
            *counts.entry((row.provider(), model.clone())).or_default() += 1;
        }
    }
    let mut out: Vec<ModelEntry> =
        counts.into_iter().map(|((source, model), count)| ModelEntry::new(source, &model, count)).collect();
    ModelEntry::sort(&mut out);
    out
}

/// Split the project list into the projects the dropdown offers and the hidden ones. A hidden
/// key without any session left is still listed (by its key), so it can be shown again.
pub fn split_hidden(entries: Vec<ProjectEntry>, hidden: &BTreeSet<SharedString>) -> (Vec<ProjectEntry>, Vec<ProjectEntry>) {
    let (mut hidden_entries, listed): (Vec<_>, Vec<_>) = entries.into_iter().partition(|e| hidden.iter().any(|h| e.covers(h)));
    for key in hidden {
        if !hidden_entries.iter().any(|e| e.covers(key)) {
            hidden_entries.push(ProjectEntry { key: key.clone(), name: key.clone(), count: 0, last_updated: i64::MIN, aliases: BTreeSet::new() });
        }
    }
    (listed, hidden_entries)
}

#[cfg(test)]
pub mod tests {
    // `gpui_kit::*` exports gpui's own `test` attribute; name the standard one explicitly.
    use core::prelude::v1::test;

    use super::*;
    use agent_session_core::model::Tokens;

    pub fn builtin_row(s: &SessionSummary) -> SessionRow {
        SessionRow::from_summary(s, &ModelCatalog::default())
    }

    pub fn summary(id: &str, project_path: &str, updated_at: i64) -> SessionSummary {
        let key = agent_session_core::claude::paths::encode_project_path(project_path);
        let mut s = SessionSummary::transcript(id, &key, Path::new("/tmp/x.jsonl"));
        s.project_path = Some(project_path.to_string());
        // as the index reads it back: the project is the path
        s.project_key = project_path.to_string();
        s.first_prompt = format!("prompt of {id}");
        s.user_msg_count = 1;
        s.started_at = Some(updated_at - 1000);
        s.updated_at = updated_at;
        s
    }

    /// A Codex thread of the terminal client, working in `cwd` (`None`: not known), with one
    /// prompt in `history.jsonl`, as the index reads it back.
    pub fn codex_summary(native: &str, cwd: Option<&str>, updated_at: i64) -> SessionSummary {
        let thread = agent_session_core::model::CodexThread {
            source: Some("cli".into()),
            originator: Some("codex-tui".into()),
            thread_source: Some("user".into()),
            input_history: true,
            in_history_db: true,
            ..Default::default()
        };
        let mut s = SessionSummary::codex(native, cwd, thread);
        s.cwd = cwd.map(str::to_string);
        s.first_prompt = format!("prompt of {native}");
        s.user_msg_count = 1;
        s.started_at = Some(updated_at - 1000);
        s.updated_at = updated_at;
        s
    }

    /// A thread Codex deleted, only its prompts left (`index/codex.rs::history_row`), never seen
    /// by ASM: its project is not known.
    pub fn codex_history_summary(native: &str, updated_at: i64) -> SessionSummary {
        let mut s = codex_summary(native, None, updated_at);
        let thread = s.codex.as_mut().unwrap();
        thread.facts_from = CodexSource::History;
        thread.resume_blocker = Some(agent_session_core::model::ResumeBlocker::Deleted);
        thread.in_history_db = false;
        s.origin = agent_session_core::model::Origin::History;
        s
    }

    pub fn row(id: &str, project_path: &str, updated_at: i64) -> Arc<SessionRow> {
        Arc::new(builtin_row(&summary(id, project_path, updated_at)))
    }

    /// An Antigravity conversation working in `cwd` (`None`: not known), idle, with its
    /// conversation database and a transcript log under `/agy/brain`, one prompt counted, as the
    /// index reads it back (`index/agy.rs::summary_row`).
    pub fn agy_summary(native: &str, cwd: Option<&str>, updated_at: i64) -> SessionSummary {
        let transcript = PathBuf::from(format!("/agy/brain/{native}/.system_generated/logs/transcript_full.jsonl"));
        let session = agent_session_core::model::AgySession {
            status: Some("CASCADE_RUN_STATUS_IDLE".into()),
            agent_name: Some("chat".into()),
            step_count: 4,
            has_conv_db: true,
            transcript_path: Some(transcript.clone()),
            workspaces: cwd.map(str::to_string).into_iter().collect(),
            ..Default::default()
        };
        let mut s = SessionSummary::agy(native, cwd, session);
        s.cwd = cwd.map(str::to_string);
        s.title = Some(format!("title of {native}"));
        s.first_prompt = format!("prompt of {native}");
        s.user_msg_count = 1;
        s.started_at = Some(updated_at - 1000);
        s.updated_at = updated_at;
        s.file_path = Some(transcript);
        s.file_size = Some(2048);
        s
    }

    /// An agy conversation Antigravity deleted since ASM saw it (`index/agy.rs::deleted_row`):
    /// its project, title and first prompt kept from ASM's ledger, no log, no database.
    pub fn agy_deleted_summary(native: &str, cwd: Option<&str>, updated_at: i64) -> SessionSummary {
        let mut s = agy_summary(native, cwd, updated_at);
        let a = s.agy.as_mut().unwrap();
        a.facts_from = AgySource::Ledger;
        a.resume_blocker = Some(agent_session_core::model::ResumeBlocker::Deleted);
        a.has_conv_db = false;
        a.transcript_path = None;
        s.file_path = None;
        s.file_size = None;
        s.origin = agent_session_core::model::Origin::History;
        s
    }

    pub fn agy_row(native: &str, cwd: Option<&str>, updated_at: i64) -> Arc<SessionRow> {
        Arc::new(builtin_row(&agy_summary(native, cwd, updated_at)))
    }

    #[test]
    fn a_row_shows_the_project_folder_name_and_a_short_id() {
        let r = builtin_row(&summary("11111111-aaaa-4bbb-8ccc-000000000001", "/Users/me/Code/alpha", 5000));
        assert_eq!(r.project, "alpha");
        assert_eq!(r.project_path, "/Users/me/Code/alpha");
        assert_eq!(r.project_key, "/Users/me/Code/alpha", "the project is its path");
        assert_eq!(r.encoded_dir.as_deref(), Some("-Users-me-Code-alpha"));
        assert_eq!(r.short_id, "11111111");
    }

    /// R7: the root directory has no last component; the row is named by Claude's directory name,
    /// as before projects were keyed by path. The project key stays the path.
    #[test]
    fn a_row_in_the_root_directory_is_named_by_its_directory_name() {
        let mut s = summary("rooted", "/", 5000);
        s.cwd = Some("/".into());
        assert_eq!(s.encoded_dir.as_deref(), Some("-"));
        let r = builtin_row(&s);
        assert_eq!((r.project.as_ref(), r.project_key.as_ref()), ("-", "/"));
    }

    #[test]
    fn a_row_without_any_path_falls_back_to_the_encoded_key() {
        let mut s = summary("s", "/Users/me/Code/alpha", 5000);
        // no session of the project told its path: the index keys it by the directory name
        s.project_path = None;
        s.project_key = "-Users-me-Code-alpha".into();
        assert_eq!(builtin_row(&s).project, "-Users-me-Code-alpha");
        s.cwd = Some("/Users/me/Code/alpha/".into());
        assert_eq!(builtin_row(&s).project, "alpha", "cwd is as good as the project path");
    }

    #[test]
    fn previews_are_one_line_and_capped_while_the_detail_text_keeps_line_breaks() {
        let mut s = summary("s", "/p/a", 5000);
        s.first_prompt = format!("line one\nline two\r\n{}", "x".repeat(400));
        s.last_message = Some("  done  \n".into());
        let r = builtin_row(&s);
        assert!(r.first_prompt.starts_with("line one⏎line two⏎xxx"));
        assert_eq!(r.first_prompt.chars().count(), 241, "240 chars + ellipsis");
        assert!(r.first_prompt.ends_with('…'));
        assert!(r.first_prompt_full.contains("line one\nline two"));
        assert_eq!(r.title, "line one", "without an explicit title the first prompt line is the title");
        assert_eq!(r.last_message, "done");
        assert_eq!(r.last_prompt, "—", "missing texts render as a dash");
    }

    #[test]
    fn an_explicit_title_wins_over_the_first_prompt() {
        let mut s = summary("s", "/p/a", 5000);
        s.title = Some("Refactor the parser".into());
        assert_eq!(builtin_row(&s).title, "Refactor the parser");
    }

    #[test]
    fn kind_is_history_then_background_then_sdk_then_cli() {
        let mut s = summary("s", "/p/a", 5000);
        assert_eq!(Kind::of(&s), Kind::Cli);
        s.entrypoint = Some("sdk-cli".into());
        assert_eq!(Kind::of(&s), Kind::Sdk);
        s.is_background = true;
        assert_eq!(Kind::of(&s), Kind::Background);
        s.transcript_missing = true;
        assert_eq!(Kind::of(&s), Kind::History);
        assert_eq!(Kind::of(&SessionSummary::history("h", true, "-p-a", "/p/a")), Kind::History);
    }

    #[test]
    fn missing_numbers_render_as_dashes_and_sort_low() {
        let s = SessionSummary::history("history:-p-a:1", false, "-p-a", "/p/a");
        let r = builtin_row(&s);
        assert_eq!((r.size_fmt.as_ref(), r.size), ("—", 0));
        assert_eq!((r.started_fmt.as_ref(), r.started_at), ("—", i64::MIN));
        assert_eq!((r.cost_fmt.as_ref(), r.cost), ("—", None));
        assert_eq!((r.cc_cost_fmt.as_ref(), r.context_fmt.as_ref(), r.context_pct), ("—", "—", None));
        assert_eq!(r.context_detail, "—");
        assert_eq!((r.short_id.as_ref(), r.id_known), ("(unknown)", false));
    }

    #[test]
    fn sizes_durations_and_tools_are_human_readable() {
        let mut s = summary("s", "/p/a", 5000);
        s.file_size = Some(3 * 1024 * 1024 + 512 * 1024);
        s.duration_ms = Some(3_900_000);
        s.cost_usd = Some(1.966);
        s.tool_counts = [("Bash".to_string(), 7), ("Read".to_string(), 12), ("Edit".to_string(), 7)].into();
        let r = builtin_row(&s);
        assert_eq!(r.size_fmt, "3.5 MB");
        assert_eq!(r.duration_fmt, "1h 5m");
        assert_eq!(r.cost_fmt, "$1.97");
        assert_eq!(r.top_tools, "Read 12 · Bash 7 · Edit 7");
        s.file_size = Some(2048);
        assert_eq!(builtin_row(&s).size_fmt, "2 KB");
    }

    #[test]
    fn the_filter_matches_project_key_time_and_hides_empty_sessions() {
        let a = row("a", "/p/alpha", 10_000);
        let b = row("b", "/p/beta", 20_000);
        let mut empty = summary("e", "/p/alpha", 30_000);
        empty.user_msg_count = 0;
        let empty = builtin_row(&empty);

        let all = Filter::default();
        assert!(all.matches(&a) && all.matches(&b));
        assert!(!all.matches(&empty), "sessions without a prompt are hidden by default");
        assert!(Filter { show_empty: true, ..Default::default() }.matches(&empty));

        let alpha = Filter { project: Some("/p/alpha".into()), ..Default::default() };
        assert!(alpha.matches(&a) && !alpha.matches(&b));
        let recent = Filter { since_ms: Some(15_000), ..Default::default() };
        assert!(!recent.matches(&a) && recent.matches(&b));
    }

    fn no_kinds() -> KindSet {
        KindSet { cli: false, sdk: false, bg: false, history: false, subagent: false, exec: false, app_server: false, other: false }
    }

    /// A Codex thread whose raw fields give `kind`.
    fn codex_kind_row(id: &str, kind: Kind) -> SessionSummary {
        let mut s = codex_summary(id, Some("/p/alpha"), 10_000);
        let t = s.codex.as_mut().unwrap();
        match kind {
            Kind::Subagent => t.thread_source = Some("subagent".into()),
            Kind::Exec => t.originator = Some("codex_exec".into()),
            Kind::AppServer => t.originator = Some("vibench_dispatcher".into()),
            Kind::Other => t.originator = None,
            _ => unreachable!(),
        }
        s
    }

    fn kind_row(id: &str, kind: Kind) -> Arc<SessionRow> {
        let mut s = summary(id, "/p/alpha", 10_000);
        match kind {
            Kind::Cli => {}
            Kind::Sdk => s.entrypoint = Some("sdk-cli".into()),
            Kind::Background => s.is_background = true,
            Kind::History => s.transcript_missing = true,
            Kind::Subagent | Kind::Exec | Kind::AppServer | Kind::Other => s = codex_kind_row(id, kind),
        }
        let row = builtin_row(&s);
        assert_eq!(row.kind, kind);
        Arc::new(row)
    }

    #[test]
    fn the_filter_shows_every_kind_by_default_and_only_the_picked_ones_after_that() {
        let rows: Vec<Arc<SessionRow>> = Kind::ALL.iter().map(|k| kind_row(k.short(), *k)).collect();
        let all = Filter::default();
        assert!(rows.iter().all(|r| all.matches(r)), "no source is hidden by default");

        let mut kinds = KindSet::default();
        kinds.toggle(Kind::History);
        kinds.toggle(Kind::Exec);
        let no_history = Filter { kinds, ..Default::default() };
        let shown: Vec<&str> = rows.iter().filter(|r| no_history.matches(r)).map(|r| r.id.as_ref()).collect();
        assert_eq!(shown, ["CLI", "SDK", "BG", "codex:Subagent", "codex:App server", "codex:Other"]);

        let none = Filter { kinds: no_kinds(), ..Default::default() };
        assert!(!rows.iter().any(|r| none.matches(r)), "nothing picked, nothing shown");
    }

    #[test]
    fn the_kind_filter_stacks_with_project_time_and_empty_sessions() {
        let mut kinds = no_kinds();
        kinds.toggle(Kind::Cli);
        let cli_alpha = Filter { kinds, project: Some("/p/alpha".into()), since_ms: Some(5_000), ..Default::default() };
        assert!(cli_alpha.matches(&kind_row("a", Kind::Cli)));
        assert!(!cli_alpha.matches(&kind_row("s", Kind::Sdk)), "wrong kind");
        assert!(!cli_alpha.matches(&row("b", "/p/beta", 10_000)), "right kind, wrong project");
        assert!(!cli_alpha.matches(&row("old", "/p/alpha", 1_000)), "right kind, too old");
        let mut empty = summary("e", "/p/alpha", 10_000);
        empty.user_msg_count = 0;
        assert!(!cli_alpha.matches(&builtin_row(&empty)), "right kind, no prompt");
    }

    #[test]
    fn the_kind_button_reads_all_none_or_the_short_names() {
        let claude = &Kind::CLAUDE;
        let mut kinds = KindSet::default();
        assert_eq!(kinds.label(claude), "All");
        kinds.toggle(Kind::Background);
        kinds.toggle(Kind::History);
        assert_eq!(kinds.label(claude), "CLI, SDK");
        assert!(kinds.contains(Kind::Sdk) && !kinds.contains(Kind::History));
        kinds.toggle(Kind::History);
        assert_eq!(kinds.label(claude), "CLI, SDK, History");
        assert_eq!(no_kinds().label(claude), "None");
        // over Codex's kinds too, once the dropdown offers them
        let mut kinds = KindSet::default();
        kinds.toggle(Kind::Exec);
        assert_eq!(kinds.label(&Kind::ALL), "CLI, SDK, BG, History, Subagent, App server, Other");
        assert_eq!(kinds.label(claude), "All", "a Codex kind off is not said where it is not offered");
    }

    #[test]
    fn the_kind_dropdown_offers_codex_kinds_only_when_listed_or_turned_off() {
        let claude_only = kind_counts([kind_row("a", Kind::Cli), kind_row("b", Kind::Sdk)].iter());
        assert_eq!(offered_kinds(&KindSet::default(), &claude_only), Kind::CLAUDE, "Claude's data only: the dropdown is as before");
        let mixed = kind_counts([kind_row("a", Kind::Cli), kind_row("x", Kind::Exec), kind_row("s", Kind::Subagent)].iter());
        assert_eq!(offered_kinds(&KindSet::default(), &mixed), [Kind::Cli, Kind::Sdk, Kind::Background, Kind::History, Kind::Subagent, Kind::Exec]);
        let mut off = KindSet::default();
        off.toggle(Kind::Other);
        assert_eq!(offered_kinds(&off, &claude_only), [Kind::Cli, Kind::Sdk, Kind::Background, Kind::History, Kind::Other], "a kind turned off stays to be turned on");
    }

    #[test]
    fn kinds_are_counted_per_kind() {
        let rows = vec![kind_row("a", Kind::Cli), kind_row("b", Kind::History), kind_row("c", Kind::History), kind_row("d", Kind::Sdk), kind_row("e", Kind::AppServer)];
        let counts = kind_counts(rows.iter());
        let got: Vec<(&str, usize)> = Kind::ALL.iter().map(|k| (k.short(), counts[*k as usize])).collect();
        assert_eq!(got, [("CLI", 1), ("SDK", 1), ("BG", 0), ("History", 2), ("Subagent", 0), ("Exec", 0), ("App server", 1), ("Other", 0)]);
    }

    #[test]
    fn a_codex_thread_has_its_own_kind_and_a_deleted_one_is_history() {
        for kind in [Kind::Subagent, Kind::Exec, Kind::AppServer, Kind::Other] {
            assert_eq!(Kind::of(&codex_kind_row("t", kind)), kind);
        }
        assert_eq!(Kind::of(&codex_summary("t", Some("/p/a"), 1)), Kind::Cli, "the terminal client is CLI, as Claude's");
        assert_eq!(Kind::of(&codex_history_summary("h", 1)), Kind::History);
    }

    #[test]
    fn the_source_filter_shows_both_by_default_and_one_when_picked() {
        let claude = row("c", "/p/alpha", 10_000);
        let codex = Arc::new(builtin_row(&codex_summary("x", Some("/p/alpha"), 10_000)));
        assert_eq!(codex.id, "codex:x");
        assert!(Filter::default().matches(&claude) && Filter::default().matches(&codex));
        let only = |source| Filter { source, ..Default::default() };
        assert!(only(Source::Claude).matches(&claude) && !only(Source::Claude).matches(&codex));
        assert!(!only(Source::Codex).matches(&claude) && only(Source::Codex).matches(&codex));
        // the same project, by path, for both
        let alpha = Filter { project: Some("/p/alpha".into()), ..Default::default() };
        assert!(alpha.matches(&claude) && alpha.matches(&codex));
        let counts = source_counts([&claude, &codex, &row("d", "/p/beta", 1)].into_iter());
        assert_eq!(counts, [3, 2, 1, 0], "All, Claude, Codex, Antigravity");
    }

    /// S1: Antigravity is a fourth pick; it shows agy rows only, and the other picks show none
    /// of them. A project by path holds all three sources' rows; the dropdown counts each source.
    #[test]
    fn the_source_filter_offers_antigravity_and_one_project_mixes_three_sources() {
        let claude = row("c", "/p/alpha", 10_000);
        let codex = Arc::new(builtin_row(&codex_summary("x", Some("/p/alpha"), 10_000)));
        let agy = agy_row("a", Some("/p/alpha"), 10_000);
        assert_eq!((agy.id.as_ref(), agy.is_agy(), agy.is_claude(), agy.is_codex()), ("agy:a", true, false, false));
        assert_eq!(Source::ALL.map(Source::label), ["All", "Claude", "Codex", "Antigravity"]);
        let only = |source| Filter { source, ..Default::default() };
        for (source, shown) in [(Source::All, [true, true, true]), (Source::Claude, [true, false, false]), (Source::Codex, [false, true, false]), (Source::Agy, [false, false, true])] {
            assert_eq!([&claude, &codex, &agy].map(|r| only(source).matches(r)), shown, "{source:?}");
        }
        let alpha = Filter { project: Some("/p/alpha".into()), ..Default::default() };
        assert!([&claude, &codex, &agy].iter().all(|r| alpha.matches(r)), "one project, by path, for all three");
        let entries = project_entries([&claude, &codex, &agy].into_iter());
        assert_eq!(entries.iter().map(|e| (e.key.as_ref(), e.name.as_ref(), e.count)).collect::<Vec<_>>(), [("/p/alpha", "alpha", 3)]);
        let counts = source_counts([&claude, &codex, &agy, &row("d", "/p/beta", 1)].into_iter());
        assert_eq!(counts, [4, 2, 1, 1], "All, Claude, Codex, Antigravity");
        let labels = |current, counts: &[usize; 4]| offered_sources(current, counts).into_iter().map(|(_, s)| s.label()).collect::<Vec<_>>();
        assert_eq!(labels(Source::All, &counts), ["All", "Claude", "Codex", "Antigravity"]);
        let without = source_counts([&claude, &codex].into_iter());
        assert_eq!(labels(Source::All, &without), ["All", "Claude", "Codex"], "no agy session: the dropdown of before");
        assert_eq!(labels(Source::Agy, &without), ["All", "Claude", "Codex", "Antigravity"], "the pick stays listed, to be undone");
        // from Usage, an agy row hidden by another pick relaxes the pick
        let (relaxed, names) = only(Source::Codex).relaxed_for(&agy, CallsInRange::Picked);
        assert_eq!((relaxed.source, names), (Source::All, vec!["Source"]));
    }

    /// S1: a hidden project hides its rows of all three sources, by path or by the directory
    /// name the saved state keeps, Claude's long-path directory too (A7, the table's aliases);
    /// under Source = Antigravity the project's agy rows stay hidden and another project's show.
    #[test]
    fn a_hidden_project_hides_all_three_sources() {
        let path = "/Users/me/Code/a-very-long-project";
        let dir = "-Users-me-Code-a-very-lo-1a2b3c";
        let claude = claude_in("c", path, dir);
        let codex = Arc::new(builtin_row(&codex_summary("x", Some(path), 10_000)));
        let agy = agy_row("a", Some(path), 10_000);
        let other = agy_row("o", Some("/Users/me/Code/other"), 10_000);
        let rows = [&claude, &codex, &agy, &other];
        for hidden in [path, dir] {
            let hide = with_aliases(Filter { hidden_projects: [SharedString::from(hidden)].into(), ..Default::default() }, rows.into_iter());
            for r in rows {
                let inside = !Arc::ptr_eq(r, &other);
                assert_eq!((hide.hides(r), hide.matches(r)), (inside, !inside), "{hidden}: {}", r.id);
            }
            let agy_only = Filter { source: Source::Agy, ..hide.clone() };
            assert!(!agy_only.matches(&agy) && agy_only.matches(&other), "{hidden}");
            let pick = with_aliases(Filter { project: Some(hidden.into()), ..Default::default() }, rows.into_iter());
            assert_eq!(rows.map(|r| pick.matches(r)), [true, true, true, false], "picked by {hidden}");
        }
        // hidden through the Project menu (`hide_project`), by the row's key
        let mut filter = Filter::default();
        filter.hide_project(path.into(), rows.into_iter());
        assert_eq!(rows.map(|r| filter.matches(r)), [false, false, false, true]);
        let mut entries = project_entries([&agy, &other].into_iter());
        filter.aliases.0.fill(&mut entries, [&agy, &other].into_iter());
        assert!(entries.iter().any(|e| e.key.as_ref() == path), "an entry of agy rows only");
    }

    /// The usage columns of an agy row are dashes until P3 reads its usage; its counts are the
    /// prompts core counted, its other columns as for Codex: tools and messages not read.
    #[test]
    fn an_agy_row_s_main_model_of_a_tied_cost_is_the_one_with_more_calls() {
        // M2 (agy-p3-app r1): two base names of the same known cost, whichever comes first; a base
        // name's effort levels count together
        let usage = |model: &str, responses: u64, usd: f64| ModelUsage { model: model.into(), responses, cost_usd: Some(usd), ..Default::default() };
        let main = |groups: Vec<ModelUsage>| {
            let mut s = agy_summary("a1000002-a999-4000-8000-000000000002", Some("/Users/me/Code/alpha"), 10_000);
            s.model_usage = groups;
            builtin_row(&s).primary_model.map(|m| m.to_string())
        };
        let (carbon, argon) = (usage("gemini-4-carbon-medium", 2, 0.08), usage("gemini-4-argon-high", 1, 0.08));
        assert_eq!(main(vec![carbon.clone(), argon.clone()]).as_deref(), Some("gemini-4-carbon"));
        assert_eq!(main(vec![argon, carbon]).as_deref(), Some("gemini-4-carbon"));
        let one_carbon = usage("gemini-4-carbon-medium", 1, 0.08);
        let argon_levels = [usage("gemini-4-argon-high", 1, 0.04), usage("gemini-4-argon-low", 1, 0.04)];
        assert_eq!(main(vec![argon_levels[0].clone(), one_carbon.clone(), argon_levels[1].clone()]).as_deref(), Some("gemini-4-argon"));
        assert_eq!(main(vec![one_carbon, argon_levels[0].clone(), argon_levels[1].clone()]).as_deref(), Some("gemini-4-argon"));
    }

    /// D4 (agy-p4-review): the main model is core's `cost::session_model`, as `asm` has it: a row
    /// without usage whose log named a model shows that model's base name, not `—`; a row whose
    /// log named none, none.
    #[test]
    fn an_agy_row_without_usage_shows_the_base_name_of_the_model_its_log_named() {
        let mut s = agy_summary("a1000003-a999-4000-8000-000000000003", Some("/Users/me/Code/alpha"), 10_000);
        s.models = ["gemini-4-neon-high".to_string()].into();
        let r = builtin_row(&s);
        assert_eq!((r.cost, r.cost_fmt.as_ref(), r.primary_model.as_deref()), (None, NONE, Some("gemini-4-neon")));
        assert_eq!(r.primary_model.as_deref(), agent_session_core::cost::session_model(&s));
        s.models.clear();
        assert_eq!(builtin_row(&s).primary_model, None);
    }

    #[test]
    fn an_agy_row_shows_its_usage_and_its_own_metadata() {
        let mut s = agy_summary("a1000001-a999-4000-8000-000000000001", Some("/Users/me/Code/alpha"), 10_000);
        s.user_msg_count = 3;
        s.git_branch = Some("main".into());
        // as `refresh_agy_usage` writes it (agy-p3-ingest): 2 Neon-high calls of 10,000 + 90,000
        // read + 2,000 out each at $3 / $0.15 / $15 a million, $0.147; 1 GPT-OSS call, no price
        let neon = ModelUsage { model: "gemini-4-neon-high".into(), fast: false, long_prompt: false, responses: 2, tokens: Tokens { input: 20_000, cache_read: 180_000, output: 4_000, ..Default::default() }, cost_usd: Some(0.147) };
        let oss = ModelUsage { model: "gpt-oss-120b-medium".into(), fast: false, long_prompt: false, responses: 1, tokens: Tokens { input: 2_000, output: 500, ..Default::default() }, cost_usd: None };
        s.model_usage = vec![neon.clone(), oss.clone()];
        (s.cost_usd, s.tokens_in, s.tokens_cache_read, s.tokens_out) = (Some(0.147), 22_000, 180_000, 4_500);
        (s.context_tokens, s.context_peak, s.context_model) = (Some(100_000), Some(150_000), Some("gemini-4-neon-high".into()));
        s.unpriced_models = ["gpt-oss-120b-medium".to_string()].into();
        let r = builtin_row(&s);
        assert_eq!(r.kind, Kind::Cli);
        assert_eq!((r.title.as_ref(), r.prompts_fmt.as_ref(), r.size_fmt.as_ref(), r.branch.as_ref()), ("title of a1000001-a999-4000-8000-000000000001", "3", "2 KB", "main"));
        // an estimated subtotal: the priced calls' $0.147, marked
        assert_eq!((r.cost, r.cost_fmt.as_ref()), (Some(0.147), "$0.15*"));
        // Neon's window, 512k (decision 29)
        assert_eq!((r.context_pct, r.context_fmt.as_ref(), r.context_detail.as_ref()), (Some(100_000.0 / 512_000.0), "20%", "100k / 512k · peak 150k"));
        // In is uncached + cache read: agy writes no cache; Hit% rounds down
        assert_eq!((r.input_tokens, r.input_fmt.as_ref(), r.output_fmt.as_ref(), r.cache_read_fmt.as_ref(), r.cache_hit_fmt.as_ref()), (202_000, "202k", "5k", "180k", "89%"));
        assert_eq!(r.tokens_fmt.as_ref(), "in 22k · out 5k · cache read 180k · hit 89.1%");
        assert_eq!(r.primary_model.as_deref(), Some("gemini-4-neon"), "the base name with the largest known cost");
        assert_eq!((r.model_usage.len(), r.unpriced.as_ref()), (2, "gpt-oss-120b-medium"));
        for (name, value) in [("CC cost", &r.cc_cost_fmt), ("tools", &r.tools_fmt), ("messages", &r.messages_fmt), ("duration", &r.duration_fmt)] {
            assert_eq!(value.as_ref(), NONE, "{name}");
        }

        // every call priced: the whole amount, plain
        let mut priced = s.clone();
        priced.model_usage = vec![neon.clone()];
        priced.unpriced_models.clear();
        assert_eq!(builtin_row(&priced).cost_fmt.as_ref(), "$0.15");
        // nothing priced: unknown, not $0; an unknown model named so
        let mut unpriced = s.clone();
        unpriced.model_usage = vec![oss.clone(), ModelUsage { model: String::new(), responses: 1, cost_usd: None, ..oss.clone() }];
        (unpriced.cost_usd, unpriced.unpriced_models) = (None, ["gpt-oss-120b-medium".to_string(), String::new()].into());
        let u = builtin_row(&unpriced);
        assert_eq!((u.cost, u.cost_fmt.as_ref(), u.unpriced.as_ref()), (None, NONE, "unknown model, gpt-oss-120b-medium"));
        assert_eq!(u.primary_model.as_deref(), Some("gpt-oss-120b"), "no known cost: the one with the most calls");
        // a model without a window (Flash-Lite): the context without a share
        let mut lite = s.clone();
        lite.context_model = Some("gemini-3.5-flash-lite".into());
        let lite = builtin_row(&lite);
        assert_eq!((lite.context_pct, lite.context_fmt.as_ref(), lite.context_detail.as_ref()), (None, NONE, "100k · peak 150k"));
        // no call read (no log): dashes, not zeros
        let none = builtin_row(&agy_summary("n", Some("/p/a"), 10_000));
        for (name, value) in [("cost", &none.cost_fmt), ("context", &none.context_fmt), ("tokens", &none.tokens_fmt), ("in", &none.input_fmt), ("hit%", &none.cache_hit_fmt)] {
            assert_eq!(value.as_ref(), NONE, "{name}");
        }
        assert_eq!((none.cost, none.primary_model.clone()), (None, None));

        assert!(r.agy.is_some() && r.codex.is_none() && r.codex_meta.is_empty());
        assert_eq!(r.transcript_path, None, "a regex search does not scan agy's log as Claude's (P2)");
        assert_eq!(r.reader, Reader::AgyTranscript, "the detail panel reads its log");
        assert_eq!(r.agy_log(), Some(Path::new("/agy/brain/a1000001-a999-4000-8000-000000000001/.system_generated/logs/transcript_full.jsonl")));
        let meta: HashMap<&str, &str> = r.agy_meta.iter().map(|(k, v)| (*k, v.as_ref())).collect();
        assert_eq!(meta["Source"], "Antigravity");
        assert_eq!(meta["Facts from"], "Antigravity's conversation_summaries.db");
        // the kind as core names it, as a Codex thread's Metadata shows it
        assert_eq!((meta["Kind"], meta["Status"], meta["Agent"], meta["Steps"]), ("cli", "idle", "chat", "4"));
        assert_eq!((meta["Parent"], meta["Subagent role"], meta["Workspaces"]), (NONE, NONE, "/Users/me/Code/alpha"));
        assert!(meta["Transcript"].ends_with("/logs/transcript_full.jsonl"));
        assert_eq!(meta["Conversation DB"], "yes");
        assert!(builtin_row(&summary("c", "/p/a", 1)).agy_meta.is_empty());

        // a subagent: its parent, role and depth; running and killed
        let mut sub = s.clone();
        let a = sub.agy.as_mut().unwrap();
        a.parent_id = Some("a1000009-a999-4000-8000-000000000009".into());
        a.agent_role = Some("Shell Command Runner".into());
        a.nesting_depth = 1;
        a.status = Some("CASCADE_RUN_STATUS_RUNNING".into());
        a.killed = true;
        a.workspaces = vec!["/w/one".into(), "/w/two".into()];
        let sub = builtin_row(&sub);
        let meta: HashMap<&str, &str> = sub.agy_meta.iter().map(|(k, v)| (*k, v.as_ref())).collect();
        assert_eq!(sub.kind, Kind::Subagent);
        assert_eq!((meta["Kind"], meta["Status"], meta["Subagent role"], meta["Depth"]), ("subagent", "running · killed", "Shell Command Runner", "1"));
        assert_eq!((meta["Parent"], meta["Workspaces"]), ("a1000009-a999-4000-8000-000000000009", "/w/one · /w/two"));

        // deleted since ASM saw it: History, its facts from the ledger
        let gone = builtin_row(&agy_deleted_summary("g", Some("/Users/me/Code/alpha"), 10_000));
        let meta: HashMap<&str, &str> = gone.agy_meta.iter().map(|(k, v)| (*k, v.as_ref())).collect();
        assert_eq!((gone.kind, meta["Facts from"], meta["Conversation DB"], meta["Transcript"]), (Kind::History, "ASM's Antigravity ledger (Antigravity deleted the conversation)", "no", NONE));
    }

    /// C4: an agy conversation without a transcript log may know only its first prompt (its
    /// summary's preview); it is not an empty session. A 0-step one without any is.
    #[test]
    fn an_agy_conversation_with_only_a_first_prompt_is_not_empty() {
        let mut s = agy_summary("a", Some("/p/a"), 10_000);
        s.user_msg_count = 0;
        assert!(builtin_row(&s).has_input);
        assert!(Filter::default().matches(&builtin_row(&s)));
        s.first_prompt = "  ".into();
        assert!(!builtin_row(&s).has_input);
        assert!(!Filter::default().matches(&builtin_row(&s)) && Filter { show_empty: true, ..Default::default() }.matches(&builtin_row(&s)));
        assert_eq!(builtin_row(&s).prompts_fmt.as_ref(), "0", "core counts agy's prompts itself: 0 is a count");
    }

    /// C6: an agy row is read from its log whenever the scan found one, also when agy deleted the
    /// conversation but not its log (C8); without one, from its prompts in agy's `history.jsonl`
    /// if it has any; what the panel says of a row without its log is Antigravity's reason,
    /// never Codex's.
    #[test]
    fn an_agy_row_says_why_it_cannot_be_read_in_antigravity_s_words() {
        use agent_session_core::model::Unreadable;
        let logged = builtin_row(&agy_summary("a", Some("/p/a"), 10_000));
        assert_eq!((logged.reader, logged.agy_log().is_some()), (Reader::AgyTranscript, true));
        let mut no_log = agy_summary("n", Some("/p/a"), 10_000);
        no_log.agy.as_mut().unwrap().transcript_path = None;
        no_log.file_path = None;
        assert_eq!((builtin_row(&no_log).reader, builtin_row(&no_log).agy_log()), (Reader::Unsupported, None));
        assert_eq!(builtin_row(&no_log).unreadable_reason(), Unreadable::NoTranscript.reason_for(Provider::Agy));
        no_log.agy.as_mut().unwrap().input_history = true;
        assert_eq!(builtin_row(&no_log).reader, Reader::AgyHistory, "its follow-up prompts");
        assert_eq!(builtin_row(&no_log).unreadable_reason(), Unreadable::NoTranscript.reason_for(Provider::Agy), "why only they are shown");
        let mut gone = agy_deleted_summary("g", None, 10_000);
        assert_eq!(builtin_row(&gone).reader, Reader::Unsupported);
        assert_eq!(builtin_row(&gone).unreadable_reason(), Unreadable::Deleted.reason_for(Provider::Agy));
        gone.agy.as_mut().unwrap().input_history = true;
        assert_eq!((builtin_row(&gone).reader, builtin_row(&gone).unreadable_reason()), (Reader::AgyHistory, Unreadable::Deleted.reason_for(Provider::Agy)));
        // P1 verify ②: agy deleted the conversation but its log is there (C8): read from it
        let mut deleted_logged = agy_deleted_summary("d", None, 10_000);
        deleted_logged.agy.as_mut().unwrap().transcript_path = Some("/x/brain/d/.system_generated/logs/transcript_full.jsonl".into());
        assert_eq!(builtin_row(&deleted_logged).reader, Reader::AgyTranscript);
        assert_eq!(builtin_row(&deleted_logged).agy_log(), Some(Path::new("/x/brain/d/.system_generated/logs/transcript_full.jsonl")));
        for r in [builtin_row(&no_log), builtin_row(&gone)] {
            assert!(r.unreadable_reason().contains("Antigravity") && !r.unreadable_reason().contains("Codex"), "{}", r.unreadable_reason());
        }
    }

    #[test]
    fn an_agy_conversation_with_no_known_activity_shows_a_dash_not_1970() {
        let r = builtin_row(&agy_summary("a", None, 0));
        assert_eq!((r.updated_fmt.as_ref(), r.updated_full.as_ref()), (NONE, NONE));
        assert_eq!((r.project.as_ref(), r.project_key.as_ref()), (UNKNOWN_PROJECT_NAME, UNKNOWN_PROJECT));
    }

    #[test]
    fn a_hidden_project_hides_both_sources() {
        let claude = row("c", "/p/alpha", 10_000);
        let codex = Arc::new(builtin_row(&codex_summary("x", Some("/p/alpha"), 10_000)));
        let mut filter = Filter::default();
        filter.hide_project("/p/alpha".into(), [&claude, &codex].into_iter());
        assert!(!filter.matches(&claude) && !filter.matches(&codex));
        assert!(!Filter { source: Source::Codex, ..filter.clone() }.matches(&codex));
    }

    /// A1: a project picked or hidden by the directory name `state.json` keeps (as 1.0 reads it)
    /// covers every row whose path encodes to that name, Codex threads too, which have no Claude
    /// directory of their own: a mixed project, a project of Codex threads only, and the second
    /// path of a name two paths share. The dropdown's entry of each is covered by the name.
    #[test]
    fn a_project_saved_by_directory_name_covers_its_codex_threads() {
        let claude = row("c", "/Users/me/Code/alpha", 10_000);
        let codex = Arc::new(builtin_row(&codex_summary("x", Some("/Users/me/Code/alpha"), 10_000)));
        let codex_only = Arc::new(builtin_row(&codex_summary("d", Some("/Users/me/Code/delta"), 10_000)));
        let second_path = Arc::new(builtin_row(&codex_summary("s", Some("/Users/me/Code.alpha"), 10_000)));
        let rows = [&claude, &codex, &codex_only, &second_path];
        for (picked, covered) in [("-Users-me-Code-alpha", vec![&claude, &codex, &second_path]), ("-Users-me-Code-delta", vec![&codex_only])] {
            let pick = Filter { project: Some(picked.into()), ..Default::default() };
            let hide = Filter { hidden_projects: [SharedString::from(picked)].into(), ..Default::default() };
            for r in rows {
                let inside = covered.iter().any(|c| Arc::ptr_eq(c, r));
                assert_eq!((pick.matches(r), hide.hides(r)), (inside, inside), "{picked}: {}", r.id);
                assert_eq!(Filter { source: Source::Codex, ..hide.clone() }.matches(r), !inside && r.is_codex(), "{picked} under Codex: {}", r.id);
            }
            let entries = project_entries(rows.into_iter());
            let covering: Vec<&str> = entries.iter().filter(|e| e.covers(picked)).map(|e| e.key.as_ref()).collect();
            assert_eq!(covering.len(), if picked.ends_with("alpha") { 2 } else { 1 }, "{covering:?}");
        }
        // a project of Codex threads only is saved by the name its rows answer to
        assert_eq!(saved_project_name("/Users/me/Code/delta", rows.into_iter()), "-Users-me-Code-delta");
        // showing the second path again keeps the others of the name hidden, Codex's included
        let mut hide = Filter { hidden_projects: [SharedString::from("-Users-me-Code-alpha")].into(), ..Default::default() };
        hide.show_project("/Users/me/Code.alpha", rows.into_iter());
        assert!(!hide.hides(&second_path) && hide.hides(&codex) && hide.hides(&claude));
    }

    /// A Claude session of `project_path` in Claude's directory `dir`, which need not be the
    /// path encoded (Claude truncates a long path and adds a hash).
    pub fn claude_in(id: &str, project_path: &str, dir: &str) -> Arc<SessionRow> {
        let mut s = SessionSummary::transcript(id, dir, Path::new("/tmp/x.jsonl"));
        s.project_path = Some(project_path.to_string());
        s.project_key = project_path.to_string();
        s.user_msg_count = 1;
        s.updated_at = 10_000;
        Arc::new(builtin_row(&s))
    }

    /// The filter as the table holds it: its aliases from all of `rows`.
    fn with_aliases<'a>(filter: Filter, rows: impl Iterator<Item = &'a Arc<SessionRow>>) -> Filter {
        Filter { aliases: TableAliases(Arc::new(ProjectAliases::of_rows(rows))), ..filter }
    }

    /// A7: Claude keeps a long path's sessions in a directory whose name is not the path
    /// encoded (`-…-1a2b3c`). Picked or hidden by that name, as the saved state names the project,
    /// the project's Codex threads go with its Claude sessions: they answer to every name their
    /// project is known by in the table, not to their own encoded path only. The Project
    /// dropdown's entry covers the name; showing the project again drops the name.
    #[test]
    fn a_name_of_the_project_its_path_does_not_encode_to_covers_its_codex_threads() {
        let path = "/Users/me/Code/a-very-long-project";
        let dir = "-Users-me-Code-a-very-lo-1a2b3c";
        let claude = claude_in("c", path, dir);
        let codex = Arc::new(builtin_row(&codex_summary("x", Some(path), 10_000)));
        let other = Arc::new(builtin_row(&codex_summary("o", Some("/Users/me/Code/other"), 10_000)));
        assert_ne!(codex.dir_name.as_deref(), Some(dir), "the case: its own name is another");
        let rows = [&claude, &codex, &other];
        let pick = with_aliases(Filter { project: Some(dir.into()), ..Default::default() }, rows.into_iter());
        let hide = with_aliases(Filter { hidden_projects: [SharedString::from(dir)].into(), ..Default::default() }, rows.into_iter());
        for r in rows {
            let inside = !Arc::ptr_eq(r, &other);
            assert_eq!((pick.matches(r), hide.hides(r), hide.matches(r)), (inside, inside, !inside), "{}", r.id);
        }
        assert!(Filter { source: Source::Codex, ..hide.clone() }.matches(&other) && !Filter { source: Source::Codex, ..hide.clone() }.matches(&codex));
        let mut entries = project_entries([&codex, &other].into_iter());
        hide.aliases.0.fill(&mut entries, [&codex, &other].into_iter());
        let (listed, hidden) = split_hidden(entries, &hide.hidden_projects);
        assert_eq!((listed.len(), hidden.iter().map(|e| e.key.as_ref()).collect::<Vec<_>>()), (1, vec![path]), "the dropdown lists it as hidden");
        assert!(entry_for(&hidden, dir).is_some_and(|e| e.key.as_ref() == path));
        assert_eq!(saved_project_name(path, rows.into_iter()), dir, "saved by Claude's name, as before");
        let mut shown = hide.clone();
        shown.show_project(path, rows.into_iter());
        assert!(shown.hidden_projects.is_empty() && !shown.hides(&codex) && !shown.hides(&claude), "{:?}", shown.hidden_projects);
        // without the table's aliases a Codex row knows its own name only
        assert!(!Filter { hidden_projects: [SharedString::from(dir)].into(), ..Default::default() }.hides(&codex));
    }

    /// A7: one directory name behind two paths (`/a/b_c`, `/a/b.c`), each with Claude and Codex
    /// rows, covers all four; showing one path again keeps the other hidden by its own key, its
    /// Codex threads too.
    #[test]
    fn a_name_behind_two_paths_covers_the_codex_threads_of_both() {
        let dir = "-Users-me-x-1a2b3c";
        let (p1, p2) = ("/Users/me/long_one", "/Users/me/long.one");
        let rows = [
            claude_in("c1", p1, dir),
            claude_in("c2", p2, dir),
            Arc::new(builtin_row(&codex_summary("x1", Some(p1), 10_000))),
            Arc::new(builtin_row(&codex_summary("x2", Some(p2), 10_000))),
        ];
        let hide = with_aliases(Filter { hidden_projects: [SharedString::from(dir)].into(), ..Default::default() }, rows.iter());
        assert!(rows.iter().all(|r| hide.hides(r)));
        let pick = with_aliases(Filter { project: Some(dir.into()), ..Default::default() }, rows.iter());
        assert!(rows.iter().all(|r| pick.matches(r)));
        let mut shown = hide.clone();
        shown.show_project(p1, rows.iter());
        assert_eq!(shown.hidden_projects, [SharedString::from(p2)].into());
        let hidden: Vec<(&str, bool)> = rows.iter().map(|r| (r.id.as_ref(), shown.hides(r))).collect();
        assert_eq!(hidden, [("c1", false), ("c2", true), ("codex:x1", false), ("codex:x2", true)]);
    }

    /// A9: one path in two Claude directories, and a Codex thread of it. Picked or hidden, each
    /// directory name covers its own Claude sessions alone, as in 1.0, not the other
    /// directory's; the Codex thread, which has no directory, answers to both (A7). With Claude
    /// sessions only, the table's aliases change nothing: a row answers to its own key and
    /// directory, as `SessionRow::in_project` says.
    #[test]
    fn a_name_of_one_of_two_claude_directories_of_a_path_covers_its_own_sessions_and_the_codex_threads() {
        let path = "/Users/me/Code/alpha";
        let (old, new) = ("-Users-me-Code-alph-1a2b3c", "-Users-me-Code-alpha");
        let in_old = claude_in("c-old", path, old);
        let in_new = claude_in("c-new", path, new);
        let codex = Arc::new(builtin_row(&codex_summary("x", Some(path), 10_000)));
        let mixed = [&in_old, &in_new, &codex];
        for (name, other) in [(old, &in_new), (new, &in_old)] {
            let hide = with_aliases(Filter { hidden_projects: [SharedString::from(name)].into(), ..Default::default() }, mixed.into_iter());
            let pick = with_aliases(Filter { project: Some(name.into()), ..Default::default() }, mixed.into_iter());
            for r in mixed {
                let of_name = !Arc::ptr_eq(r, other);
                assert_eq!((hide.hides(r), hide.matches(r), pick.matches(r)), (of_name, !of_name, of_name), "{name}: {}", r.id);
            }
            let claude = [&in_old, &in_new];
            let hide = with_aliases(Filter { hidden_projects: [SharedString::from(name)].into(), ..Default::default() }, claude.into_iter());
            let pick = with_aliases(Filter { project: Some(name.into()), ..Default::default() }, claude.into_iter());
            for r in claude {
                assert_eq!((hide.hides(r), pick.matches(r)), (r.in_project(name), r.in_project(name)), "Claude only, {name}: {}", r.id);
            }
        }
    }

    /// A9, the Project dropdown: an entry of Claude sessions only answers to the names of the
    /// rows it was counted from, as in 1.0. Hidden by the directory of an empty session alone,
    /// while empty sessions are not listed, the project stays listed (its listed session is not
    /// hidden) and the name is listed as hidden by itself. With a Codex thread among its rows,
    /// the entry answers to every name of its project, as the thread does, and goes to hidden.
    #[test]
    fn a_dropdown_entry_of_claude_sessions_only_answers_to_the_names_of_its_rows() {
        let path = "/Users/me/Code/alpha";
        let (old, new) = ("-Users-me-Code-alph-1a2b3c", "-Users-me-Code-alpha");
        let listed = claude_in("c", path, new);
        let mut s = SessionSummary::transcript("e", old, Path::new("/tmp/x.jsonl"));
        (s.project_path, s.project_key) = (Some(path.to_string()), path.to_string());
        let empty = Arc::new(builtin_row(&s));
        assert!(!empty.has_input && empty.dir_name.as_deref() == Some(old));
        let codex = Arc::new(builtin_row(&codex_summary("x", Some(path), 10_000)));
        let dropdown = |rows: &[&Arc<SessionRow>]| {
            let hide = with_aliases(Filter { hidden_projects: [SharedString::from(old)].into(), ..Default::default() }, rows.iter().copied());
            let shown = || rows.iter().copied().filter(|r| r.has_input);
            let mut entries = project_entries(shown());
            hide.aliases.0.fill(&mut entries, shown());
            let (listed, hidden) = split_hidden(entries, &hide.hidden_projects);
            let keys = |entries: Vec<ProjectEntry>| entries.into_iter().map(|e| e.key.to_string()).collect::<Vec<_>>();
            (keys(listed), keys(hidden), shown().filter(|r| hide.hides(r)).count())
        };
        assert_eq!(dropdown(&[&listed, &empty]), (vec![path.to_string()], vec![old.to_string()], 0), "Claude only, as 1.0");
        assert_eq!(dropdown(&[&listed, &empty, &codex]), (vec![], vec![path.to_string()], 1), "its Codex thread hidden by the name");
    }

    /// A2: a Codex thread has no usage to rank its models by; its main model is the one Codex
    /// recorded for it, so the Model dropdown counts it and the Model pick finds it. A Claude
    /// session's main model is still the costliest one: none without usage.
    #[test]
    fn a_codex_thread_s_main_model_is_the_one_codex_recorded() {
        let mut s = codex_summary("x", Some("/p"), 5000);
        s.models.insert("gpt-5.5".into());
        let r = Arc::new(builtin_row(&s));
        assert_eq!(r.primary_model.as_deref(), Some("gpt-5.5"));
        assert_eq!(model_entries(std::iter::once(&r)).iter().map(|e| (e.model.as_ref(), e.count)).collect::<Vec<_>>(), [("gpt-5.5", 1)]);
        assert!(Filter { model: Some("gpt-5.5".into()), ..Default::default() }.matches(&r));
        assert!(!Filter { model: Some("claude-opus-5-5".into()), ..Default::default() }.matches(&r));
        assert_eq!(builtin_row(&codex_summary("y", Some("/p"), 5000)).primary_model, None, "none recorded");
        let mut c = summary("c", "/p", 5000);
        c.models.insert("claude-opus-5-5".into());
        assert_eq!(builtin_row(&c).primary_model, None, "Claude's: by cost only");
    }

    /// A5: a Codex thread whose last activity is not known (`updated_at` 0, core's word for it)
    /// shows `—` in the table and the detail, not 1970; it still sorts as the oldest.
    #[test]
    fn a_codex_thread_with_no_known_activity_shows_a_dash_not_1970() {
        let r = builtin_row(&codex_history_summary("x", 0));
        assert_eq!((r.updated_fmt.as_ref(), r.updated_full.as_ref()), ("—", "—"));
        assert_eq!(r.updated_at, 0);
        let known = builtin_row(&codex_summary("y", Some("/p"), 1_789_898_400_000));
        assert_ne!(known.updated_fmt.as_ref(), "—");
    }

    #[test]
    fn revealing_a_codex_row_from_usage_relaxes_the_source_pick() {
        let codex = builtin_row(&codex_summary("x", Some("/p/alpha"), 10_000));
        let filter = Filter { source: Source::Claude, ..Default::default() };
        let (relaxed, names) = filter.relaxed_for(&codex, CallsInRange::Picked);
        assert_eq!(names, ["Source"]);
        assert_eq!(relaxed.source, Source::All);
        assert!(relaxed.matches(&codex));
    }

    /// Codex's usage and text are not read yet (P1): what they would give is not known, so no
    /// cell says `$0.00` or `0`, and the sort puts them with the other missing values.
    #[test]
    fn a_codex_row_shows_missing_usage_as_dashes_not_zeros() {
        let mut s = codex_summary("x", Some("/p/alpha"), 10_000);
        s.codex.as_mut().unwrap().tokens_used = Some(1_234_567);
        let r = builtin_row(&s);
        let cells = [&r.cost_fmt, &r.cc_cost_fmt, &r.context_fmt, &r.input_fmt, &r.cache_read_fmt, &r.cache_hit_fmt, &r.output_fmt, &r.tokens_fmt, &r.tools_fmt, &r.messages_fmt];
        assert!(cells.iter().all(|c| c.as_ref() == "—"), "{cells:?}");
        assert_eq!((r.cost, r.context_pct, r.cache_hit), (None, None, None), "sorted where missing values are");
        // An observed response without a price still has tokens and a context window.
        (s.tokens_in, s.tokens_out, s.tokens_cache_read, s.tokens_cache_write) = (300, 940, 7_600, 200);
        (s.context_tokens, s.context_peak, s.context_model) = (Some(100), Some(3_100), Some("gpt-6.2-sol".into()));
        s.codex_context_window = Some(200);
        s.unpriced_models.insert("gpt-6-astra".into());
        use agent_session_core::model::{CodexModelUsage, CodexSessionCost, CodexTotals, CostCoverage};
        let mut totals = CodexTotals {
            responses: 1, input: 300, cache_read: 7_600, cache_write: 200, output: 940,
            cost: CostCoverage { unknown: 1, ..Default::default() }, ..Default::default()
        };
        let usage = |totals: CodexTotals| Box::new(CodexSessionCost {
            cost: totals.cost,
            models: vec![CodexModelUsage { model: Some("gpt-6-astra".into()), model_provider: Some("openai".into()), totals, ..Default::default() }],
        });
        s.codex_usage = Some(usage(totals));
        let with_usage = builtin_row(&s);
        assert_eq!((with_usage.input_tokens, with_usage.output_tokens, with_usage.cache_read_tokens), (8_100, 940, 7_600));
        assert_eq!(with_usage.context_fmt, "50%");
        assert_eq!(with_usage.context_detail, "100 / 200 · peak 3k");
        assert_eq!(with_usage.cache_hit_fmt, "93%");
        assert_eq!(with_usage.cost_fmt, "—");
        assert_eq!(with_usage.primary_model.as_deref(), Some("gpt-6-astra"));
        totals.cost = CostCoverage { estimated_usd: Some(1.25), partial: 1, ..Default::default() };
        s.cost_usd = totals.cost.estimated_usd;
        s.codex_has_own_usage = true;
        s.codex_usage = Some(usage(totals));
        let partial = builtin_row(&s);
        assert_eq!(partial.cost_fmt, "$1.25*");
        assert!(partial.codex_meta.iter().all(|(label, _)| *label != "Codex tokens"));
        // Codex's own token total is in Metadata only
        let tokens: Vec<&SharedString> = r.codex_meta.iter().filter(|(label, _)| *label == "Codex tokens").map(|(_, v)| v).collect();
        assert_eq!(tokens.len(), 1);
        assert!(tokens[0].starts_with("1.2M"), "{tokens:?}");
        // a Claude row keeps its zeros
        assert_eq!(builtin_row(&summary("c", "/p/a", 1)).tools_fmt, "0");
    }

    #[test]
    fn codex_app_r1_context_keeps_peak_and_window_without_latest_input() {
        let mut s = codex_summary("x", Some("/p/alpha"), 10_000);
        s.context_peak = Some(20_000);
        s.codex_context_window = Some(258_400);
        let row = builtin_row(&s);
        assert_eq!((row.context_fmt.as_ref(), row.context_detail.as_ref()), ("—", "— / 258k · peak 20k"));
        s.codex_context_window = None;
        assert_eq!(builtin_row(&s).context_detail, "— · peak 20k");
    }

    #[test]
    fn a_codex_prompt_count_history_jsonl_lacks_is_a_dash_and_the_thread_is_not_empty() {
        let mut s = codex_summary("x", Some("/p/alpha"), 10_000);
        s.user_msg_count = 0;
        s.codex.as_mut().unwrap().originator = Some("codex_exec".into());
        let r = Arc::new(builtin_row(&s));
        assert_eq!(r.prompts_fmt, "—");
        assert!(Filter::default().matches(&r), "its first prompt is in the state database: not an empty session");
        s.first_prompt.clear();
        let none = Arc::new(builtin_row(&s));
        assert!(!Filter::default().matches(&none) && Filter { show_empty: true, ..Default::default() }.matches(&none));
    }

    #[test]
    fn a_codex_row_carries_its_metadata_with_the_raw_kind_fields_and_where_its_facts_came_from() {
        let mut s = codex_summary("019a0001-c0de-7000-8000-000000000001", Some("/p/alpha"), 10_000);
        let t = s.codex.as_mut().unwrap();
        t.source = Some(r#"{"subagent":{"thread_spawn":{}}}"#.into());
        t.thread_source = Some("subagent".into());
        t.archived = true;
        t.parent_id = Some("019a0002".into());
        t.reasoning_effort = Some("high".into());
        let r = builtin_row(&s);
        let meta: HashMap<&str, &str> = r.codex_meta.iter().map(|(k, v)| (*k, v.as_ref())).collect();
        assert_eq!(meta["Source"], "Codex");
        assert_eq!(meta["Facts from"], "Codex's state database");
        assert_eq!(meta["Kind"], "subagent");
        assert_eq!(meta["source"], r#"{"subagent":{"thread_spawn":{}}}"#);
        assert_eq!((meta["originator"], meta["thread_source"]), ("codex-tui", "subagent"));
        assert_eq!((meta["Archived"], meta["Parent"], meta["Effort"]), ("yes", "019a0002", "high"));
        assert!(r.archived && r.kind == Kind::Subagent, "archived is marked apart from the kind");
        assert_eq!(r.short_id, "019a0001", "the short id is of the native id");
        assert!(builtin_row(&summary("c", "/p/a", 1)).codex_meta.is_empty());
    }

    #[test]
    fn a_thread_nobody_knows_the_folder_of_is_in_the_unknown_project_by_a_readable_name() {
        let r = Arc::new(builtin_row(&codex_history_summary("h", 10_000)));
        assert_eq!(r.project_key, UNKNOWN_PROJECT);
        assert_eq!(r.project, UNKNOWN_PROJECT_NAME);
        assert_eq!(r.project_path, "—");
        assert!(Filter::default().matches(&r), "not hidden");
        let entries = project_entries([&r].into_iter());
        assert_eq!((entries[0].key.as_ref(), entries[0].name.as_ref()), (UNKNOWN_PROJECT, UNKNOWN_PROJECT_NAME));
    }

    #[test]
    fn rows_of_a_hidden_project_are_filtered_out_whatever_else_matches() {
        let (a, b) = (row("a", "/p/alpha", 10_000), row("b", "/p/beta", 20_000));
        let mut filter = Filter::default();
        filter.hide_project("/p/beta".into(), std::iter::empty());
        assert!(filter.matches(&a) && !filter.matches(&b));
        assert!(!Filter { show_empty: true, since_ms: Some(1), ..filter.clone() }.matches(&b), "still hidden");
        filter.show_project("/p/beta", std::iter::empty::<&Arc<SessionRow>>());
        assert_eq!(filter, Filter::default(), "showing it again leaves no trace");
    }

    /// `/a/b_c` and `/a/b.c` are both in Claude's directory `-a-b-c`.
    fn collided_rows() -> [Arc<SessionRow>; 2] {
        let one = |id, path| {
            let mut s = summary(id, path, 10_000);
            s.encoded_dir = Some("-a-b-c".into());
            Arc::new(builtin_row(&s))
        };
        [one("u", "/a/b_c"), one("d", "/a/b.c")]
    }

    #[test]
    fn a_directory_name_saved_by_an_older_version_picks_and_hides_every_path_behind_it() {
        let [under, dot] = collided_rows();
        let picked = Filter { project: Some("-a-b-c".into()), ..Default::default() };
        assert!(picked.matches(&under) && picked.matches(&dot));
        let mut hidden = Filter::default();
        hidden.hide_project("-a-b-c".into(), std::iter::empty());
        assert!(!hidden.matches(&under) && !hidden.matches(&dot));
        let entries = project_entries([&under, &dot].into_iter());
        let (listed, hidden_entries) = split_hidden(entries, &hidden.hidden_projects);
        assert!(listed.is_empty());
        assert_eq!(hidden_entries.len(), 2, "each path is listed as hidden: {hidden_entries:?}");

        // showing one of them shows only that one
        let rows = [under.clone(), dot.clone()];
        hidden.show_project("/a/b.c", rows.iter());
        assert!(!hidden.matches(&under) && hidden.matches(&dot));
        assert_eq!(hidden.hidden_projects.iter().map(|h| h.as_ref()).collect::<Vec<_>>(), ["/a/b_c"]);
    }

    #[test]
    fn hiding_every_path_of_the_picked_directory_name_goes_back_to_all_projects() {
        let [under, dot] = collided_rows();
        let rows = [under.clone(), dot.clone()];
        let mut filter = Filter { project: Some("-a-b-c".into()), ..Default::default() };
        filter.hide_project("/a/b_c".into(), rows.iter());
        assert_eq!(filter.project.as_deref(), Some("-a-b-c"), "/a/b.c is still listed");
        filter.hide_project("/a/b.c".into(), rows.iter());
        assert_eq!(filter.project, None, "otherwise the table would be stuck on an empty project");
    }

    #[test]
    fn hiding_the_picked_project_goes_back_to_all_projects() {
        let mut filter = Filter { project: Some("/p/beta".into()), ..Default::default() };
        filter.hide_project("/p/alpha".into(), std::iter::empty());
        assert_eq!(filter.project.as_deref(), Some("/p/beta"), "another project stays picked");
        filter.hide_project("/p/beta".into(), std::iter::empty());
        assert_eq!(filter.project, None, "otherwise the table would be stuck on an empty project");
        assert!(filter.matches(&row("g", "/p/gamma", 1)));
    }

    #[test]
    fn hidden_projects_leave_the_project_list_and_are_listed_apart() {
        let rows = vec![row("a", "/p/alpha", 10_000), row("b", "/p/beta", 20_000), row("c", "/p/alpha", 30_000)];
        let hidden: BTreeSet<SharedString> = ["/p/alpha".into(), "/p/gone".into()].into();
        let (listed, hidden) = split_hidden(project_entries(rows.iter()), &hidden);
        let names = |entries: &[ProjectEntry]| -> Vec<(String, usize)> { entries.iter().map(|e| (e.name.to_string(), e.count)).collect() };
        assert_eq!(names(&listed), [("beta".to_string(), 1)]);
        assert_eq!(
            names(&hidden),
            [("alpha".to_string(), 2), ("/p/gone".to_string(), 0)],
            "a hidden project without any session left is still listed, so it can be shown again"
        );
    }

    #[test]
    fn projects_are_listed_most_recently_active_first_with_counts() {
        let rows = vec![row("a", "/p/alpha", 10_000), row("b", "/p/beta", 20_000), row("c", "/p/alpha", 30_000)];
        let entries = project_entries(rows.iter());
        let got: Vec<(&str, usize, i64)> = entries.iter().map(|e| (e.name.as_ref(), e.count, e.last_updated)).collect();
        assert_eq!(got, [("alpha", 2, 30_000), ("beta", 1, 20_000)]);
        assert_eq!(entries[0].key, "/p/alpha");
    }

    #[test]
    fn a_project_is_named_by_any_row_that_knows_its_path() {
        let mut nameless = summary("n", "/p/alpha", 40_000);
        nameless.project_path = None;
        let rows = vec![Arc::new(builtin_row(&nameless)), row("a", "/p/alpha", 10_000)];
        assert_eq!(project_entries(rows.iter())[0].name, "alpha");
    }






    #[test]
    fn a_row_lists_the_files_it_touched_relative_to_the_project() {
        let mut s = summary("s", "/Users/me/Code/alpha", 5000);
        // Claude Code records a file under the working directory relative to it, others absolute
        s.files_touched = ["/Users/me/Code/alpha/src/parse.rs", "README.md", "/Users/me/notes/todo.md", "/Users/me/Code/alphabet/x.rs", "crates/app/src/main.rs", "AGENTS.md"]
            .map(String::from)
            .into();
        let r = builtin_row(&s);
        assert_eq!(r.files_fmt, "6 files");
        assert_eq!(
            r.files_touched,
            ["AGENTS.md", "README.md", "crates/app/src/main.rs", "src/parse.rs", "/Users/me/Code/alphabet/x.rs", "/Users/me/notes/todo.md"],
            "the project's files first, relative and sorted; then the others as they are"
        );

        s.files_touched = ["/Users/me/Code/alpha/a.rs", "a.rs"].map(String::from).into();
        let r = builtin_row(&s);
        assert_eq!((r.files_fmt.as_ref(), r.files_touched.as_slice()), ("1 file", &["a.rs".into()][..]), "recorded both ways, one file");
        s.files_touched.clear();
        let r = builtin_row(&s);
        assert_eq!((r.files_fmt.as_ref(), r.files_touched.len()), ("—", 0), "no file changed: a dash");
    }

    #[test]
    fn a_row_knows_its_transcript_unless_it_was_cleaned_up() {
        let mut s = summary("s", "/p/a", 5000);
        assert_eq!(builtin_row(&s).transcript_path.as_deref(), Some(Path::new("/tmp/x.jsonl")));
        s.transcript_missing = true;
        assert_eq!(builtin_row(&s).transcript_path, None);
    }

    #[test]
    fn cost_is_the_priced_one_and_claude_codes_figure_is_kept_for_comparison() {
        let mut s = summary("s", "/p/a", 5000);
        (s.cost_usd, s.total_cost_usd) = (Some(3.4219), Some(3.5));
        (s.tokens_in, s.tokens_out, s.tokens_cache_read, s.tokens_cache_write) = (12, 1050, 89_000, 2900);
        let r = builtin_row(&s);
        assert_eq!((r.cost, r.cost_fmt.as_ref(), r.cc_cost_fmt.as_ref()), (Some(3.4219), "$3.42", "$3.50"));
        assert_eq!(r.tokens_fmt, "in 12 · out 1k · cache read 89k · write 3k · hit 96.8%", "89,000 of 91,912, rounded down");
        assert_eq!(builtin_row(&summary("e", "/p/a", 5000)).tokens_fmt, "in 0 · out 0 · cache read 0 · write 0", "no input, no hit rate");
        assert_eq!(r.unpriced, "");
        s.unpriced_models = ["claude-opus-9".to_string()].into();
        assert_eq!(builtin_row(&s).unpriced, "claude-opus-9");
    }

    #[test]
    fn context_is_a_share_of_the_models_window() {
        let mut s = summary("s", "/p/a", 5000);
        (s.context_tokens, s.context_peak, s.context_model) = (Some(412_000), Some(655_000), Some("claude-opus-5".into()));
        let r = builtin_row(&s);
        assert_eq!((r.context_fmt.as_ref(), r.context_detail.as_ref()), ("41%", "412k / 1M · peak 655k"));
        assert!((r.context_pct.unwrap() - 0.412).abs() < 1e-6);
        s.context_tokens = Some(4_000);
        assert_eq!(builtin_row(&s).context_fmt, "<1%");
        (s.context_tokens, s.context_model) = (Some(150_000), Some("claude-haiku-4-5-20251001".into()));
        assert_eq!(builtin_row(&s).context_fmt, "75%", "Haiku 4.5 has a 200K window");
        s.context_model = Some("claude-opus-9".into());
        let r = builtin_row(&s);
        assert_eq!((r.context_fmt.as_ref(), r.context_pct), ("—", None), "no window, no share");
        assert_eq!(r.context_detail, "150k · peak 655k");
    }

    #[test]
    fn catalog_windows_supply_new_models_and_override_builtin_windows() {
        use agent_session_core::claude::model_catalog::ModelCatalog;
        let mut s = summary("s", "/p/a", 5000);
        (s.context_tokens, s.context_peak, s.context_model) = (Some(412_000), Some(655_000), Some("claude-opus-9".into()));
        let catalog = ModelCatalog::from_windows([("claude-opus-9", 1_000_000), ("claude-opus-5", 500_000)]);
        let row = SessionRow::from_summary(&s, &catalog);
        assert_eq!((row.context_fmt.as_ref(), row.context_detail.as_ref()), ("41%", "412k / 1M · peak 655k"));
        assert!((row.context_pct.unwrap() - 0.412).abs() < 1e-6);
        s.context_model = Some("claude-opus-5".into());
        let row = SessionRow::from_summary(&s, &catalog);
        assert_eq!((row.context_fmt.as_ref(), row.context_detail.as_ref()), ("82%", "412k / 500k · peak 655k"));
        s.context_tokens = Some(750_000);
        assert_eq!(SessionRow::from_summary(&s, &catalog).context_fmt, "150%");
    }

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    /// 4:00 local on `date`, when its usage day starts.
    fn four(date: NaiveDate) -> Option<i64> {
        Some(date.and_hms_opt(4, 0, 0).unwrap().and_local_timezone(Local).earliest().unwrap().timestamp_millis())
    }

    fn local_ms(date: NaiveDate, h: u32, m: u32) -> i64 {
        date.and_hms_opt(h, m, 0).unwrap().and_local_timezone(Local).earliest().unwrap().timestamp_millis()
    }

    #[test]
    fn day_presets_have_only_a_lower_bound() {
        let today = day(2026, 10, 23);
        assert_eq!(RangePreset::Today.bounds_on(today, None), (four(today), None));
        assert_eq!(RangePreset::Days7.bounds_on(today, None), (four(day(2026, 10, 17)), None), "today and the 6 days before");
        assert_eq!(RangePreset::Any.bounds_on(today, None), (None, None));
    }

    #[test]
    fn month_presets_cover_whole_calendar_months() {
        let today = day(2026, 10, 23);
        assert_eq!(RangePreset::ThisMonth.bounds_on(today, None), (four(day(2026, 10, 1)), None));
        assert_eq!(RangePreset::LastMonth.bounds_on(today, None), (four(day(2026, 9, 1)), four(day(2026, 10, 1))));
        assert_eq!(
            RangePreset::LastMonth.bounds_on(day(2026, 1, 5), None),
            (four(day(2025, 12, 1)), four(day(2026, 1, 1))),
            "January looks back into last year"
        );
    }

    #[test]
    fn a_custom_range_includes_its_last_day_and_defaults_to_this_month_so_far() {
        let today = day(2026, 10, 23);
        let range = (day(2026, 9, 10), day(2026, 9, 20));
        assert_eq!(RangePreset::Custom.bounds_on(today, Some(range)), (four(day(2026, 9, 10)), four(day(2026, 9, 21))), "11-01 to 11-03 is 11-01 4:00 to 11-04 4:00");
        assert_eq!(RangePreset::default_custom(today), (day(2026, 10, 1), today));
        assert_eq!(RangePreset::Custom.bounds_on(today, None), (four(day(2026, 10, 1)), four(day(2026, 10, 24))));
        assert_eq!(RangePreset::Days3.bounds_on(today, Some(range)), (four(day(2026, 10, 21)), None), "only Custom reads the range");
    }

    #[test]
    fn before_four_today_is_the_calendar_day_before() {
        let (oct_23, oct_22) = (day(2026, 10, 23), day(2026, 10, 22));
        assert_eq!(today_at(local_ms(oct_23, 3, 59)), oct_22, "3:59 still belongs to the day before");
        assert_eq!(today_at(local_ms(oct_23, 4, 0)), oct_23);
        assert_eq!(RangePreset::Today.bounds_on(today_at(local_ms(oct_23, 2, 0)), None), (four(oct_22), None), "at 2:00, Today began at 4:00 yesterday");
        // on the first of a month before 4:00, This month is still the month before
        let nov_1 = day(2026, 11, 1);
        assert_eq!(RangePreset::ThisMonth.bounds_on(today_at(local_ms(nov_1, 3, 0)), None), (four(day(2026, 10, 1)), None));
        assert_eq!(RangePreset::default_custom(today_at(local_ms(nov_1, 3, 0))), (day(2026, 10, 1), day(2026, 10, 31)));
        assert_eq!(RangePreset::ThisMonth.bounds_on(today_at(local_ms(nov_1, 4, 0)), None), (four(nov_1), None));
    }

    #[test]
    fn the_filter_has_an_exclusive_upper_bound() {
        let filter = Filter { since_ms: Some(10_000), until_ms: Some(20_000), ..Default::default() };
        assert!(filter.matches(&row("a", "/p/a", 10_000)), "the lower bound is in");
        assert!(filter.matches(&row("b", "/p/a", 19_999)));
        assert!(!filter.matches(&row("c", "/p/a", 20_000)), "the upper bound is the next day's midnight: out");
        assert!(!filter.matches(&row("d", "/p/a", 9_999)));
    }

    fn usage(model: &str, input: u64, cache_read: u64, output: u64) -> ModelUsage {
        let tokens = Tokens { input, cache_read, output, ..Tokens::default() };
        ModelUsage { model: model.into(), fast: false, long_prompt: false, responses: 1, tokens, cost_usd: None }
    }

    fn on(id: &str, groups: Vec<ModelUsage>) -> Arc<SessionRow> {
        let mut s = summary(id, "/p/a", 5000);
        s.model_usage = groups;
        Arc::new(builtin_row(&s))
    }

    #[test]
    fn in_counts_every_input_token_and_out_the_output() {
        let mut s = summary("s", "/p/a", 5000);
        (s.tokens_in, s.tokens_out, s.tokens_cache_read, s.tokens_cache_write) = (12, 120_000, 13_000_000, 140_000);
        let r = builtin_row(&s);
        assert_eq!((r.input_tokens, r.input_fmt.as_ref()), (13_140_012, "13.1M"));
        assert_eq!((r.output_tokens, r.output_fmt.as_ref()), (120_000, "120k"));
        let empty = builtin_row(&summary("e", "/p/a", 5000));
        assert_eq!((empty.input_fmt.as_ref(), empty.output_fmt.as_ref()), ("—", "—"), "a session without calls shows dashes");
    }

    fn cached(read: u64, other_input: u64) -> SessionRow {
        let mut s = summary("s", "/p/a", 5000);
        (s.tokens_in, s.tokens_cache_read) = (other_input, read);
        builtin_row(&s)
    }

    #[test]
    fn hit_counts_cache_reads_and_hit_percent_their_share_of_the_input() {
        let r = cached(13_000_000, 140_012);
        assert_eq!((r.cache_read_tokens, r.cache_read_fmt.as_ref()), (13_000_000, "13M"));
        assert_eq!(r.cache_hit_fmt.as_ref(), "98%");
        assert!((r.cache_hit.unwrap() - 0.989_344).abs() < 1e-5);
        let empty = builtin_row(&summary("e", "/p/a", 5000));
        assert_eq!((empty.cache_read_fmt.as_ref(), empty.cache_hit_fmt.as_ref(), empty.cache_hit), ("—", "—", None), "a session without calls shows dashes");
    }

    #[test]
    fn hit_percent_rounds_down_so_only_a_perfect_session_reads_100() {
        assert_eq!(cached(996, 4).cache_hit_fmt.as_ref(), "99%", "99.6% is not 100%");
        assert_eq!(cached(1_000, 0).cache_hit_fmt.as_ref(), "100%");
        assert_eq!(cached(5, 995).cache_hit_fmt.as_ref(), "<1%");
        assert_eq!(cached(0, 1_000).cache_hit_fmt.as_ref(), "0%", "no hit at all is a number, not a dash");
        assert_eq!(cached(0, 1_000).cache_read_fmt.as_ref(), "0");
        assert_eq!(cached(290, 710).cache_hit_fmt.as_ref(), "29%", "0.29 * 100 in floating point is 28.999…");
    }

    #[test]
    fn a_row_knows_its_main_model() {
        let r = on("s", vec![usage("claude-haiku-4-5", 0, 0, 1_000_000), usage("claude-opus-5-5", 0, 0, 500_000)]);
        assert_eq!(r.primary_model.as_deref(), Some("claude-opus-5-5"), "$10 of Opus beats $5 of Haiku");
        assert_eq!(r.model_usage.len(), 2);
        assert_eq!(on("e", vec![]).primary_model, None);
    }

    #[test]
    fn the_model_filter_keeps_sessions_whose_main_model_it_is() {
        let filter = Filter { model: Some("claude-opus-5-5".into()), ..Default::default() };
        assert!(filter.matches(&on("a", vec![usage("claude-opus-5-5", 0, 0, 1)])));
        assert!(!filter.matches(&on("b", vec![usage("claude-fable-5-1", 0, 0, 1)])));
        assert!(!filter.matches(&on("c", vec![usage("claude-opus-5-5", 0, 0, 1), usage("claude-fable-5-1", 0, 0, 1)])), "Fable costs more there");
        assert!(!filter.matches(&on("d", vec![])), "no calls, no model");
        assert!(Filter::default().matches(&on("d", vec![])));
    }

    /// Usage hands the filter a model without its date or `[1m]` (`pricing::normalize`), and a
    /// state saved before may hold either: sessions match it whichever way it is written.
    #[test]
    fn the_model_filter_matches_a_main_model_with_or_without_its_date_or_window() {
        let dated = on("a", vec![usage("claude-haiku-4-5-20251001", 0, 0, 1)]);
        let long = on("b", vec![usage("claude-opus-4-6[1m]", 0, 0, 1)]);
        for (pick, row) in [("claude-haiku-4-5", &dated), ("claude-haiku-4-5-20251001", &dated), ("claude-opus-4-6", &long), ("claude-opus-4-6[1m]", &long)] {
            assert!(Filter { model: Some(pick.into()), ..Default::default() }.matches(row), "{pick}");
        }
        assert!(!Filter { model: Some("claude-haiku-4-5".into()), ..Default::default() }.matches(&long));
        // one menu entry a model, named as Usage names it
        let rows = [dated.clone(), on("c", vec![usage("claude-haiku-4-5", 0, 0, 1)]), long.clone()];
        let got: Vec<(String, usize)> = model_entries(rows.iter()).iter().map(|e| (e.model.to_string(), e.count)).collect();
        assert_eq!(got, [("claude-haiku-4-5".to_string(), 2), ("claude-opus-4-6".to_string(), 1)]);
    }

    #[test]
    fn the_model_menu_lists_main_models_by_session_count() {
        let rows = [
            on("a", vec![usage("claude-opus-5-5", 0, 0, 1)]),
            on("b", vec![usage("claude-fable-5-1", 0, 0, 1)]),
            on("c", vec![usage("claude-opus-5-5", 0, 0, 1)]),
            on("d", vec![]),
        ];
        let entries = model_entries(rows.iter());
        let got: Vec<(&str, &str, usize)> = entries.iter().map(|e| (e.model.as_ref(), e.name.as_ref(), e.count)).collect();
        assert_eq!(got, [("claude-opus-5-5", "Opus 5.5", 2), ("claude-fable-5-1", "Fable 5.1", 1)]);
    }

    #[test]
    fn the_range_button_reads_custom_while_its_menu_entry_invites_to_pick() {
        assert_eq!(RangePreset::Custom.label(), "Custom");
        assert_eq!(RangePreset::Custom.menu_label(), "Custom range…");
        assert_eq!(RangePreset::LastMonth.menu_label(), "Last month");
    }

    // ---- jumping from Usage to the session table ------------------------------------------

    fn nov(d: u32) -> ActiveRange {
        ActiveRange { first: day(2026, 11, d), last: day(2026, 11, d) }
    }

    /// `(relaxed, names)`, after checking the relaxed filter lets the row through and keeps the
    /// hidden projects as they were.
    fn relax(filter: &Filter, row: &SessionRow, calls: CallsInRange) -> (Filter, Vec<&'static str>) {
        let (relaxed, names) = filter.relaxed_for(row, calls);
        assert!(relaxed.matches(row), "{names:?}: the row shows with the relaxed filter");
        assert_eq!(relaxed.hidden_projects, filter.hidden_projects, "hidden projects are never shown on the user's behalf");
        (relaxed, names)
    }

    #[test]
    fn relaxing_changes_only_the_filters_that_hide_the_row() {
        let r = row("r", "/p/alpha", 10_000);
        let mut empty = summary("e", "/p/alpha", 10_000);
        empty.user_msg_count = 0;
        let empty = builtin_row(&empty);
        // everything else set but out of the row's way, so a relaxation that goes too far shows
        let mut kinds = KindSet::default();
        kinds.toggle(Kind::History);
        let base = Filter {
            project: Some("/p/alpha".into()),
            since_ms: Some(5_000),
            until_ms: Some(20_000),
            kinds,
            hidden_projects: ["/p/probe".into()].into(),
            active: Some(nov(12)),
            ..Default::default()
        };
        assert!(base.matches(&r));

        let mut no_cli = base.kinds;
        no_cli.toggle(Kind::Cli);
        let opus = || Some(SharedString::from("claude-opus-5-5"));
        let no_active = Filter { active: None, ..base.clone() };
        use CallsInRange::{None as NoCall, OtherModels, Picked};
        let cases: Vec<(Filter, &SessionRow, CallsInRange, &str, Filter)> = vec![
            (Filter { since_ms: Some(15_000), ..base.clone() }, &r, Picked, "Updated", Filter { since_ms: None, until_ms: None, ..base.clone() }),
            (Filter { until_ms: Some(9_000), ..base.clone() }, &r, Picked, "Updated", Filter { since_ms: None, until_ms: None, ..base.clone() }),
            (Filter { project: Some("/p/beta".into()), ..base.clone() }, &r, Picked, "Project", Filter { project: None, ..base.clone() }),
            (Filter { kinds: no_cli, ..base.clone() }, &r, Picked, "Kind", base.clone()),
            // without Active the main model decides, under it the calls in its days
            (Filter { model: opus(), ..no_active.clone() }, &r, Picked, "Model", no_active.clone()),
            (Filter { model: opus(), ..base.clone() }, &r, OtherModels, "Model", base.clone()),
            (Filter { favorites_only: true, ..base.clone() }, &r, Picked, "Favorites", base.clone()),
            (base.clone(), &empty, Picked, "Empty sessions", Filter { show_empty: true, ..base.clone() }),
            (base.clone(), &r, NoCall, "Active", no_active.clone()),
        ];
        for (filter, row, calls, name, expected) in cases {
            let (relaxed, names) = relax(&filter, row, calls);
            assert_eq!(names, [name]);
            assert_eq!(relaxed, expected, "{name}: only that filter changed");
        }

        // the kind turned on is the row's: the other kinds stay as they were
        let mut sdk_only = KindSet { sdk: true, ..no_kinds() };
        let (relaxed, _) = relax(&Filter { kinds: sdk_only, ..base.clone() }, &r, Picked);
        sdk_only.cli = true;
        assert_eq!(relaxed.kinds, sdk_only);

        // two at once, both relaxed, in the order the toolbar has them: no call in the Active
        // days, so Active goes, and then the main model decides the Model pick
        let filter = Filter { since_ms: Some(15_000), model: opus(), ..base.clone() };
        let (relaxed, names) = relax(&filter, &r, NoCall);
        assert_eq!(names, ["Updated", "Model", "Active"]);
        assert_eq!(relaxed, Filter { since_ms: None, until_ms: None, active: None, ..base.clone() });
        // a session whose main model is the pick keeps it once Active is gone
        let mut opus_row = summary("o", "/p/alpha", 10_000);
        opus_row.model_usage = vec![usage("claude-opus-5-5", 0, 0, 1)];
        let opus_row = builtin_row(&opus_row);
        let (relaxed, names) = relax(&Filter { model: opus(), ..base.clone() }, &opus_row, NoCall);
        assert_eq!(names, ["Active"]);
        assert_eq!(relaxed, Filter { model: opus(), ..no_active.clone() });
    }

    /// Under the Active filter the Model pick is the calls' model in its days (decision 20):
    /// the Active set, worked out with the model, decides; the main model does not. Without
    /// Active it is the main model again.
    #[test]
    fn under_the_active_filter_the_model_pick_is_not_the_main_model() {
        let filter = Filter { model: Some("claude-opus-5-5".into()), active: Some(nov(12)), ..Default::default() };
        let fable = on("b", vec![usage("claude-fable-5-1", 0, 0, 1)]);
        assert!(filter.matches(&fable), "the Active set (by calls) decides, not the main model");
        assert!(filter.matches(&on("d", vec![])));
        assert_eq!(filter.relaxed_for(&fable, CallsInRange::Picked), (filter.clone(), Vec::new()), "it had an Opus call in those days");
        let main_model = Filter { active: None, ..filter };
        assert!(!main_model.matches(&fable));
    }

    #[test]
    fn a_row_that_already_shows_relaxes_nothing() {
        let r = row("r", "/p/alpha", 10_000);
        for filter in [Filter::default(), Filter { project: Some("/p/alpha".into()), since_ms: Some(1), active: Some(nov(1)), ..Default::default() }] {
            assert_eq!(filter.relaxed_for(&r, CallsInRange::Picked), (filter.clone(), Vec::new()));
        }
        // a hidden project is not relaxed here: the caller says so and stops
        let mut hidden = Filter::default();
        hidden.hide_project("/p/alpha".into(), std::iter::empty());
        assert_eq!(hidden.relaxed_for(&r, CallsInRange::Picked), (hidden.clone(), Vec::new()));
    }

    #[test]
    fn the_active_label_reads_one_day_or_a_range() {
        assert_eq!(nov(12).label(2026), "11-12");
        assert_eq!(ActiveRange { first: day(2026, 11, 1), last: day(2026, 11, 12) }.label(2026), "11-01 – 11-12");
        // across a new year, or outside this year, the days say their years
        assert_eq!(ActiveRange { first: day(2025, 12, 28), last: day(2026, 1, 3) }.label(2026), "2025-12-28 – 2026-01-03");
        assert_eq!(ActiveRange { first: day(2025, 11, 12), last: day(2025, 11, 12) }.label(2026), "2025-11-12");
        assert_eq!(ActiveRange { first: day(2025, 11, 1), last: day(2025, 11, 12) }.label(2026), "2025-11-01 – 11-12");
    }
}
