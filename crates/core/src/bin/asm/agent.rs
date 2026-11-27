//! What the commands for agents (`search`, `session`, `projects`, `cache`) share: the time range, the
//! current session, how a session is titled and resumed, times in JSON, and failures in JSON.
//! The conventions are in `skills/asm/references/cli.md` ("Conventions").

use std::io::Write;
use std::path::{Path, PathBuf};
use agent_session_core::claude::clean::one_line;
use agent_session_core::claude::paths::ClaudeDir;
use agent_session_core::favorites::original_exists;
use agent_session_core::format::fmt_datetime;
use agent_session_core::index::Db;
use agent_session_core::model::{Provider, Reader, Resumable, SessionId, SessionSummary};
use agent_session_core::search::Highlighted;
use agent_session_core::search::sessions::ProjectMatcher;
use agent_session_core::session::{agy_resume_command, codex_resume_command, resume_command};
use anyhow::Result;
use chrono::{Local, NaiveDate, SecondsFormat, TimeZone};
use clap::Args;
use serde_json::{Value, json};

use crate::{App, Palette, is_broken_pipe};

/// Characters of a title in text output.
pub const TITLE_LEN: usize = 120;
/// Characters of a prompt in JSON.
pub const JSON_PROMPT_LEN: usize = 2000;
/// Shown for a session with neither a title nor a prompt.
pub const NO_PROMPT: &str = "(no prompt)";

/// Invalid arguments found after clap parsed them (exit 2).
#[derive(Debug)]
pub struct UsageError(pub String);

impl std::fmt::Display for UsageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UsageError {}

pub fn usage(e: impl std::fmt::Display) -> anyhow::Error {
    UsageError(e.to_string()).into()
}

// ---------------------------------------------------------------------------------------------
// Time range

/// `-d N | --since DATE [--until DATE]`.
#[derive(Args, Debug)]
pub struct RangeArgs {
    /// Activity within the last N days (N × 24 hours, decimals allowed); 0 for all time
    #[arg(short = 'd', long, value_name = "N", conflicts_with_all = ["since", "until"])]
    days: Option<f64>,
    /// Activity on or after local midnight of DATE (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    since: Option<NaiveDate>,
    /// Activity on or before the end of local day DATE (YYYY-MM-DD)
    #[arg(long, value_name = "DATE")]
    until: Option<NaiveDate>,
}

/// The range a command used: activity overlapping `[since_ms, until_ms)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Range {
    pub label: String,
    pub since_ms: Option<i64>,
    pub until_ms: Option<i64>,
    /// No range option was given.
    pub default: bool,
}

impl Range {
    pub fn limited(&self) -> bool {
        self.since_ms.is_some() || self.until_ms.is_some()
    }

    pub fn json(&self) -> Value {
        json!({
            "label": self.label,
            "since": self.since_ms.and_then(rfc3339),
            "until": self.until_ms.and_then(rfc3339),
            "default": self.default,
        })
    }
}

impl RangeArgs {
    /// The range, or the command's default without a range option: the last `default_days`
    /// days, or all time for `None`.
    pub fn resolve(&self, now_ms: i64, default_days: Option<u32>) -> Result<Range> {
        let all_time = |default| Range { label: "all time".into(), since_ms: None, until_ms: None, default };
        if let Some(days) = self.days {
            if !days.is_finite() || days < 0.0 {
                return Err(usage(format!("--days must be a number of days, 0 or more (got {days})")));
            }
            if days == 0.0 {
                return Ok(all_time(false));
            }
            let since = now_ms - (days * 86_400_000.0) as i64;
            return Ok(Range { label: format!("last {}", days_label(days)), since_ms: Some(since), until_ms: None, default: false });
        }
        if let (Some(since), Some(until)) = (self.since, self.until)
            && since > until
        {
            return Err(usage(format!("--since {since} is later than --until {until}")));
        }
        let since_ms = self.since.map(local_midnight).transpose()?;
        let until_ms = self.until.map(|d| local_midnight(d + chrono::Days::new(1))).transpose()?;
        let label = match (self.since, self.until) {
            (Some(s), Some(u)) => format!("{s} to {u}"),
            (Some(s), None) => format!("since {s}"),
            (None, Some(u)) => format!("until {u}"),
            (None, None) => {
                return Ok(match default_days {
                    Some(days) => Range {
                        label: format!("last {} (default)", days_label(days as f64)),
                        since_ms: Some(now_ms - days as i64 * 86_400_000),
                        until_ms: None,
                        default: true,
                    },
                    None => all_time(true),
                });
            }
        };
        Ok(Range { label, since_ms, until_ms, default: false })
    }
}

/// `7 days`, `1 day`, `0.5 days`.
fn days_label(days: f64) -> String {
    match days == 1.0 {
        true => "1 day".into(),
        false => format!("{days} days"),
    }
}

fn local_midnight(date: NaiveDate) -> Result<i64> {
    let midnight = date.and_hms_opt(0, 0, 0).expect("midnight exists");
    match Local.from_local_datetime(&midnight).earliest() {
        Some(dt) => Ok(dt.timestamp_millis()),
        None => Err(usage(format!("{date} has no local midnight"))),
    }
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// RFC 3339 with the local offset, to the second.
pub fn rfc3339(ms: i64) -> Option<String> {
    Local.timestamp_millis_opt(ms).single().map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, false))
}

// ---------------------------------------------------------------------------------------------
// The current session

/// The session to leave out: the one `asm` runs inside (`CLAUDE_CODE_SESSION_ID`), unless
/// `--include-self`.
pub fn excluded_session(include_self: bool) -> Option<SessionId> {
    let id = std::env::var("CLAUDE_CODE_SESSION_ID").ok().filter(|id| !id.trim().is_empty())?;
    (!include_self).then(|| SessionId::claude(id))
}

#[derive(Args)]
pub struct ProviderArgs {
    /// Only sessions from this source
    #[arg(long, value_parser = ["claude", "codex", "agy"])]
    provider: Option<String>,
}

impl ProviderArgs {
    pub fn provider(&self) -> Option<Provider> {
        self.provider.as_deref().and_then(Provider::parse)
    }

    pub fn scope(&self, db: &Db) -> Result<SourceScope> {
        let provider = self.provider();
        let has_codex = db.has_sessions_for(Provider::Codex)?;
        let has_agy = db.has_sessions_for(Provider::Agy)?;
        let show_provider = provider.is_some() || has_codex || has_agy;
        let show_codex = provider == Some(Provider::Codex) || has_codex;
        let show_agy = provider == Some(Provider::Agy) || has_agy;
        Ok(SourceScope { provider, show_provider, show_codex, show_agy })
    }
}

#[derive(Clone, Copy)]
pub struct SourceScope {
    pub provider: Option<Provider>,
    pub show_provider: bool,
    /// The index has Codex sessions or `--provider codex`: Codex's own parts (`cache`'s
    /// statistics, `stats`' line) are printed when no other source was chosen.
    pub show_codex: bool,
    pub show_agy: bool,
}

impl SourceScope {
    /// agy's sessions are among the answers and agy's own parts are printed: the index has agy
    /// sessions (or `--provider agy`) and no other source was chosen. Scoped to Claude or Codex,
    /// the output is the same with or without agy's sessions in the index.
    pub fn agy_in_scope(self) -> bool {
        self.show_agy && self.provider.is_none_or(|p| p == Provider::Agy)
    }

    /// The same for Codex's own parts: the index has Codex sessions (or `--provider codex`) and
    /// no other source was chosen.
    pub fn codex_in_scope(self) -> bool {
        self.show_codex && self.provider.is_none_or(|p| p == Provider::Codex)
    }

    pub fn excluded(self, include_self: bool) -> Vec<SessionId> {
        let claude = excluded_session(include_self);
        let codex = (!include_self).then(|| std::env::var("CODEX_THREAD_ID").ok()).flatten()
            .filter(|id| !id.trim().is_empty()).map(SessionId::codex);
        let agy = (!include_self).then(|| std::env::var("ANTIGRAVITY_CONVERSATION_ID").ok()).flatten()
            .filter(|id| !id.trim().is_empty()).map(SessionId::agy);
        claude.into_iter().chain(codex).chain(agy)
            .filter(|id| self.provider.is_none_or(|p| p == id.provider())).collect()
    }

    pub fn json_meta(self, meta: &mut Value, excluded: Option<&[SessionId]>) {
        if !self.show_provider {
            return;
        }
        meta["provider"] = json!(self.provider.map(Provider::as_str));
        if let Some(ids) = excluded {
            meta["excluded_sessions"] = json!(ids.iter().map(|id| {
                json!({ "provider": id.provider().as_str(), "session_id": id.native() })
            }).collect::<Vec<_>>());
        }
    }

    pub fn json_provider(self, value: &mut Value, id: &SessionId) {
        if self.show_provider {
            value["provider"] = json!(id.provider().as_str());
        }
    }

    pub fn id_line(self, id: &SessionId) -> String {
        let native = id.native();
        if self.show_provider { format!("{native} · {}", id.provider().as_str()) } else { native.to_string() }
    }
}

// ---------------------------------------------------------------------------------------------
// Sessions

/// The session's title, else the first line of its first prompt; `None` when both are empty.
pub fn title(s: &SessionSummary) -> Option<String> {
    let title = s.display_title().trim();
    (!title.is_empty()).then(|| one_line(title, TITLE_LEN))
}

/// The session has a title of its own (not its first prompt).
pub fn has_own_title(s: &SessionSummary) -> bool {
    s.title.as_deref().is_some_and(|t| !t.trim().is_empty())
}

/// The project directory, else the working directory.
pub fn project_dir(s: &SessionSummary) -> Option<&str> {
    s.project_path.as_deref().or(s.cwd.as_deref())
}

/// Last component of the project directory, else the encoded directory name.
pub fn project_name(s: &SessionSummary) -> String {
    agent_session_core::session::project_name(s)
}

/// Only the copy kept by favoriting is left of the transcript.
pub fn favorite_copy_only(s: &SessionSummary, claude: &ClaudeDir) -> bool {
    s.locator().resumable() == Resumable::IfOriginalExists && !original_exists(claude, s.encoded_dir.as_deref().unwrap_or_default(), &s.id)
}

/// The command that resumes the session in Claude Code, or why there is none.
fn claude_resume(s: &SessionSummary, claude: &ClaudeDir) -> Result<String, &'static str> {
    match s.locator().reader() {
        Reader::Unsupported => return Err("not supported for this source yet"),
        _ if s.locator().resumable() == Resumable::No => return Err("history only"),
        _ => {}
    }
    if favorite_copy_only(s, claude) {
        return Err("only a favorite copy is left");
    }
    let dir = project_dir(s).unwrap_or("");
    let exists = Path::new(dir).is_absolute() && Path::new(dir).is_dir();
    resume_command(&s.id, dir, exists).ok_or("no plain session id")
}

impl App {
    pub fn resume(&self, s: &SessionSummary) -> Result<String, String> {
        match s.id.provider() {
            Provider::Claude => claude_resume(s, &self.claude).map_err(str::to_string),
            Provider::Codex => {
                let exists = s.cwd.as_deref().is_some_and(|p| Path::new(p).is_dir());
                codex_resume_command(s, exists, &self.codex).map_err(|why| why.reason())
            }
            Provider::Agy => {
                let exists = s.cwd.as_deref().is_some_and(|p| Path::new(p).is_dir());
                agy_resume_command(s, exists, &self.agy).map_err(|why| why.reason_for(Provider::Agy))
            }
        }
    }

    pub fn resume_text(&self, s: &SessionSummary) -> String {
        self.resume(s).unwrap_or_else(|why| format!("none ({why})"))
    }
}

pub fn transcript_path(s: &SessionSummary) -> Option<&Path> {
    let locator = s.locator();
    match s.id.provider() {
        Provider::Claude => locator.record_file(),
        Provider::Codex | Provider::Agy => locator.reveal_path(),
    }
}

/// At most `max` characters, `…` when cut.
pub fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

/// A prompt for JSON: `null` when empty.
pub fn json_prompt(text: Option<&str>) -> Value {
    match text.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => cut(t, JSON_PROMPT_LEN).into(),
        None => Value::Null,
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Matched text between `«` and `»`, also bold red with colors.
pub fn marked(h: &Highlighted, pal: &Palette) -> String {
    h.render(&format!("«{}", pal.hl), &format!("{}»", pal.reset))
}

// ---------------------------------------------------------------------------------------------
// Looking a session up, and failures

/// `asm session ID` matched no session, or several.
#[derive(Debug)]
pub enum LookupError {
    NotFound(String),
    /// Most recently updated first. `source_hint`: end the text with a `--provider` line when
    /// the candidates come from different sources; only with agy data, so that output on Claude
    /// and Codex data alone stays as it was before agy.
    Ambiguous { prefix: String, candidates: Vec<SessionSummary>, show_provider: bool, source_hint: bool },
}

/// Resolve native IDs from either index or direct discovery after narrowing by source.
pub fn resolve_id(prefix: &str, mut candidates: Vec<SessionSummary>, show_provider: bool, source_hint: bool) -> Result<SessionSummary> {
    if show_provider && candidates.iter().any(|s| s.id.native() == prefix) {
        candidates.retain(|s| s.id.native() == prefix);
    }
    match candidates.len() {
        0 => Err(LookupError::NotFound(prefix.into()).into()),
        1 => Ok(candidates.remove(0)),
        _ => {
            candidates.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then_with(|| a.id.cmp(&b.id))
                .then_with(|| project_dir(a).cmp(&project_dir(b))));
            Err(LookupError::Ambiguous { prefix: prefix.into(), candidates, show_provider, source_hint }.into())
        }
    }
}

/// A partial Codex or agy estimate uses the same marker as the session table.
pub fn session_cost_text(s: &SessionSummary) -> Option<String> {
    if s.id.provider() == Provider::Agy {
        let coverage = agent_session_core::cost::agy_coverage(&s.model_usage);
        return match coverage.complete_usd() {
            Some(usd) => Some(agent_session_core::format::fmt_usd(usd)),
            None if coverage.partial + coverage.unknown > 0 => {
                let usd = coverage.estimated_usd.unwrap_or_default();
                (usd > 0.0).then(|| agent_session_core::format::partial_cost(usd, 0.01, agent_session_core::format::fmt_usd))
            }
            None => None,
        };
    }
    s.cost_usd.map(|usd| {
        let partial = usd > 0.0 && s.codex_usage.as_ref().is_some_and(|usage| usage.cost.complete_usd().is_none());
        format!("{}{}", agent_session_core::format::fmt_usd(usd), if partial { "*" } else { "" })
    })
}

/// Candidates listed on stderr.
const CANDIDATES_SHOWN: usize = 20;

impl LookupError {
    /// One line: what `error.message` carries in JSON.
    pub fn message(&self) -> String {
        match self {
            LookupError::NotFound(prefix) => format!("no session matches '{prefix}'"),
            LookupError::Ambiguous { prefix, candidates, .. } => format!("prefix '{prefix}' matches {} sessions:", candidates.len()),
        }
    }
}

/// The message, and for an ambiguous prefix the candidates, one per line.
impl std::fmt::Display for LookupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message())?;
        if let LookupError::Ambiguous { candidates, show_provider, source_hint, .. } = self {
            for s in candidates.iter().take(CANDIDATES_SHOWN) {
                let title = title(s).unwrap_or_else(|| NO_PROMPT.into());
                if *show_provider {
                    let project = project_dir(s).or(s.encoded_dir.as_deref()).unwrap_or("(unknown project)");
                    write!(f, "\n  {}  {}  {project}  {title}", s.id.provider().as_str(), s.id.native())?;
                } else {
                    write!(f, "\n  {}  {}  {title}", s.id, fmt_datetime(Some(s.updated_at)))?;
                }
            }
            if candidates.len() > CANDIDATES_SHOWN {
                write!(f, "\n  … {} more", candidates.len() - CANDIDATES_SHOWN)?;
            }
            if *show_provider && *source_hint {
                let mut providers: Vec<Provider> = candidates.iter().map(|s| s.id.provider()).collect();
                providers.sort();
                providers.dedup();
                if providers.len() > 1 {
                    let list: Vec<&str> = providers.into_iter().map(Provider::as_str).collect();
                    write!(f, "\nuse --provider {} to select a source", list.join("|"))?;
                }
            }
        }
        Ok(())
    }
}

impl std::error::Error for LookupError {}

impl App {
    /// Serialized first, so that a failed write is an I/O error (`main` tells a closed pipe).
    pub(crate) fn write_json(&mut self, value: &Value) -> Result<()> {
        let text = serde_json::to_string_pretty(value)?;
        writeln!(self.out, "{text}")?;
        Ok(())
    }

    /// With `--json`, a failure (exit 1) also goes to stdout as `{ "error": … }`; stderr gets
    /// the same message. Invalid arguments (exit 2) only go to stderr, and a closed stdout is
    /// left to `main`.
    pub(crate) fn fail_as_json(&mut self, json: bool, result: Result<()>) -> Result<()> {
        let Err(e) = result else { return Ok(()) };
        if !json || e.is::<UsageError>() || is_broken_pipe(&e) {
            return Err(e);
        }
        let (error, message) = match e.downcast_ref::<LookupError>() {
            Some(LookupError::NotFound(_)) => {
                let message = e.to_string();
                (json!({ "code": "not_found", "message": message }), message)
            }
            Some(lookup @ LookupError::Ambiguous { candidates, show_provider, .. }) => {
                let candidates: Vec<Value> = candidates
                    .iter()
                    .map(|s| {
                        let mut value = json!({ "session_id": s.id.native(), "updated_at": rfc3339(s.updated_at), "title": title(s) });
                        if *show_provider {
                            value["provider"] = json!(s.id.provider().as_str());
                            value["project"] = json!(project_name(s));
                            value["project_path"] = json!(project_dir(s));
                        }
                        value
                    })
                    .collect();
                let message = lookup.message();
                let stderr = if *show_provider { lookup.to_string() } else { message.clone() };
                (json!({ "code": "ambiguous", "message": message, "candidates": candidates }), stderr)
            }
            None => {
                let message = e.to_string();
                (json!({ "code": "failed", "message": message }), message)
            }
        };
        self.write_json(&json!({ "error": error }))?;
        Err(anyhow::anyhow!(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(days: Option<f64>, since: Option<&str>, until: Option<&str>) -> RangeArgs {
        RangeArgs { days, since: since.map(|d| d.parse().unwrap()), until: until.map(|d| d.parse().unwrap()) }
    }

    #[test]
    fn range_labels_name_what_was_used() {
        let now = 1_800_000_000_000;
        let label = |r: RangeArgs, default| r.resolve(now, default).unwrap().label;
        assert_eq!(label(range(Some(7.0), None, None), None), "last 7 days");
        assert_eq!(label(range(Some(1.0), None, None), None), "last 1 day");
        assert_eq!(label(range(Some(0.5), None, None), None), "last 0.5 days");
        assert_eq!(label(range(Some(0.0), None, None), Some(30)), "all time", "--days 0 removes the default too");
        assert_eq!(label(range(None, None, None), Some(30)), "last 30 days (default)");
        assert_eq!(label(range(None, None, None), None), "all time");
        assert_eq!(label(range(None, Some("2026-11-01"), None), Some(30)), "since 2026-11-01");
        assert_eq!(label(range(None, Some("2026-11-01"), Some("2026-11-14")), None), "2026-11-01 to 2026-11-14");
        assert_eq!(label(range(None, None, Some("2026-11-14")), None), "until 2026-11-14");
        let r = range(Some(2.0), None, None).resolve(now, None).unwrap();
        assert_eq!((r.since_ms, r.until_ms, r.default), (Some(now - 2 * 86_400_000), None, false));
        assert!(range(None, None, None).resolve(now, None).unwrap().default);
    }

    #[test]
    fn until_covers_its_whole_local_day() {
        let r = range(None, Some("2026-11-01"), Some("2026-11-01")).resolve(0, None).unwrap();
        assert_eq!(r.until_ms.unwrap() - r.since_ms.unwrap(), 86_400_000);
    }

    #[test]
    fn a_range_that_ends_before_it_starts_or_counts_back_is_invalid() {
        let e = range(None, Some("2026-11-14"), Some("2026-11-01")).resolve(0, None).unwrap_err();
        assert_eq!(e.to_string(), "--since 2026-11-14 is later than --until 2026-11-01");
        assert!(e.is::<UsageError>());
        assert!(range(Some(-1.0), None, None).resolve(0, None).unwrap_err().is::<UsageError>());
    }

    #[test]
    fn cut_counts_characters() {
        assert_eq!(cut("连不上网络", 3), "连不上…");
        assert_eq!(cut("abc", 3), "abc");
    }
}

/// The current directory, read only when a `--project` is relative to it: a search run from a
/// directory deleted since needs it for nothing else.
pub fn current_dir_for(projects: &[String]) -> Result<PathBuf> {
    let Some(relative) = projects.iter().find(|p| ProjectMatcher::needs_cwd(p)) else { return Ok(PathBuf::new()) };
    std::env::current_dir().map_err(|e| anyhow::anyhow!("--project {relative} is relative, and the current directory cannot be read: {e}"))
}

/// Format a percentage already truncated to tenths (one part per thousand).
pub fn percent_text(permille: u64) -> String {
    format!("{}.{}%", permille / 10, permille % 10)
}
