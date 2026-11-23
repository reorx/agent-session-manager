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
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
        }
    }

    pub fn parse(s: &str) -> Option<Provider> {
        match s {
            "claude" => Some(Provider::Claude),
            "codex" => Some(Provider::Codex),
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

    pub fn new(provider: Provider, native: impl Into<String>) -> SessionId {
        let native = native.into();
        let key = match provider {
            Provider::Claude => native,
            Provider::Codex => format!("{}{native}", Self::CODEX_PREFIX),
        };
        SessionId { provider, key }
    }

    pub fn claude(native: impl Into<String>) -> SessionId {
        Self::new(Provider::Claude, native)
    }

    pub fn codex(native: impl Into<String>) -> SessionId {
        Self::new(Provider::Codex, native)
    }

    /// The identity a row key stands for.
    pub fn from_row_key(key: &str) -> SessionId {
        let provider = if key.starts_with(Self::CODEX_PREFIX) { Provider::Codex } else { Provider::Claude };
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
        }
    }

    /// What the index, the ledger and the saved state key the session by.
    pub fn row_key(&self) -> &str {
        &self.key
    }

    /// True for a native id Claude may use: one that does not read as another provider's row key.
    pub fn is_claude_native(native: &str) -> bool {
        !native.starts_with(Self::CODEX_PREFIX)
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
    /// Nothing yet: this source's sessions cannot be read or exported here.
    Unsupported,
}

/// What a session's content can be reached through, apart from which session it is. Readers,
/// exports, the Finder action and resume ask it instead of guessing from the row's fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Locator<'a> {
    pub provider: Provider,
    pub carrier: Carrier,
    file: Option<&'a Path>,
}

impl<'a> Locator<'a> {
    /// What reads the conversation, from the source and the carrier together: Claude's record
    /// file, else Claude's input history; nothing yet for another source, whatever file its row
    /// names (a Claude reader would misread it).
    pub fn reader(&self) -> Reader {
        match (self.provider, self.carrier, self.file) {
            (Provider::Claude, Carrier::Transcript | Carrier::Favorite, Some(_)) => Reader::Transcript,
            (Provider::Claude, _, _) => Reader::History,
            _ => Reader::Unsupported,
        }
    }

    /// The Claude record file the conversation, an export and the Finder action read; `None`
    /// when only the input history is left, and for another source's session.
    pub fn record_file(&self) -> Option<&'a Path> {
        match self.reader() {
            Reader::Transcript => self.file,
            Reader::History | Reader::Unsupported => None,
        }
    }

    /// The conversation is the input history's prompts, not a record file.
    pub fn reads_history(&self) -> bool {
        self.reader() == Reader::History
    }

    pub fn can_export(&self) -> bool {
        self.record_file().is_some()
    }

    pub fn can_reveal(&self) -> bool {
        self.record_file().is_some()
    }

    pub fn resumable(&self) -> Resumable {
        match (self.reader(), self.carrier) {
            (Reader::Transcript, Carrier::Transcript) => Resumable::Yes,
            (Reader::Transcript, Carrier::Favorite) => Resumable::IfOriginalExists,
            _ => Resumable::No,
        }
    }
}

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
}

impl SessionSummary {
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
        }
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
        Locator { provider: self.id.provider(), carrier, file: self.file_path.as_deref() }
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
        let window = crate::pricing::context_window(catalog, self.context_model.as_deref()?)?;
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
    pub byte_offset: u64,
    pub byte_len: u64,
    pub model: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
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
    /// Invalid complete JSON lines; an unfinished final line is not counted.
    pub skipped_lines: usize,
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
}
#[derive(Debug)]
pub struct ToolResult { pub output: Marked, pub bytes: usize, pub lines: usize, pub is_error: bool }
#[derive(Debug)]
pub struct Reply { pub ts: Option<i64>, pub text: Marked }
#[derive(Debug)]
pub enum TurnEnd { Completed, Interrupted { ts: Option<i64> }, ApiError { ts: Option<i64>, text: String }, NoReply }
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

#[derive(Clone, Debug, Default)]
pub struct CacheReport {
    pub totals: CacheStats,
    pub sessions: std::collections::BTreeMap<String, CacheStats>,
    pub groups: std::collections::BTreeMap<Option<String>, CacheStats>,
}
