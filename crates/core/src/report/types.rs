//! The weekly report's data contract (`schema_version` 1), what `asm report --json` prints and
//! what the HTML template reads from `window.__ASM_REPORT__`. Dollar amounts (`Usd`) are
//! rounded to cents; shares and rates are percentages (0–100) rounded to one decimal; hours have
//! one decimal; `null` also stands for "nothing to compute it from" (an empty week, no previous
//! spend). A share of cost is `null` when the amount it is of is unknown.

use serde::Serialize;

pub const SCHEMA_VERSION: u32 = 1;

/// Dollars, by the Usage view's rule. `null` with `hide_cost: true` is hidden. `null` without it
/// is unknown: no call the amount covers could be priced (or the part that could is nothing). An
/// amount named in its object's `partial_amounts` leaves some calls out, unpriced or priced in
/// part: it is a lower bound (the net `keep_warm.saved_usd` is only incomplete), shown with `*` (a marked `0.0` is less than a cent). No call at all
/// is a known `0.0`. `--hide-cost` empties every `partial_amounts`.
pub type Usd = Option<f64>;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct WeeklyReport {
    pub schema_version: u32,
    pub meta: Meta,
    /// Page 1.
    pub overview: Overview,
    /// Page 2.
    pub time_and_leverage: TimeAndLeverage,
    /// Page 2: always Claude Code, Codex and Antigravity, in this order, zeros when unused.
    pub providers: Vec<ProviderStats>,
    /// Page 1's daily trend: Monday to Friday, and the weekend days up to the last one used.
    pub days: Vec<DayStats>,
    /// Page 3: the 8 costliest projects.
    pub projects: Vec<ProjectStats>,
    /// Page 3: the models the projects are split by, costliest first, then `其他`.
    pub project_model_legend: Vec<LegendEntry>,
    /// Page 3: the labels of the models inside `其他`.
    pub other_models: Vec<String>,
    /// Page 4: the 8 costliest (provider, model) pairs.
    pub models: Vec<ModelStats>,
    /// Pages 5 and 6.
    pub sessions: SessionLists,
    /// Page 6.
    pub cache_anatomy: CacheAnatomy,
    /// Page 7.
    pub rhythm: Rhythm,
    /// Pages 4 and 7.
    pub craft: Craft,
    /// Page 8.
    pub persona: Persona,
    pub redacted: bool,
    pub hide_cost: bool,
    /// Every project's name, costliest first: what redaction numbers them by.
    #[serde(skip)]
    pub(crate) project_order: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Meta {
    /// `2026-W49`.
    pub iso_week: String,
    /// Monday, `2026-11-30`.
    pub week_start: String,
    /// The last day shown: today's usage day in a week in progress, else Friday or the last day
    /// of the weekend that was used.
    pub week_end: String,
    /// `2026.11.30 – 12.04`.
    pub period_label: String,
    /// Local `2026-12-04 17:50`.
    pub generated_at: String,
    pub day_start_hour: u32,
    /// The week is over: nothing more can be added to it.
    pub week_complete: bool,
    /// Data sources that could not be read (`claude_ledger`, `codex_ledger`, `agy_ledger`,
    /// `index`); their numbers count as zero.
    pub missing: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Overview {
    pub total_cost: Usd,
    /// What the cache reads would have cost as uncached input, less what they cost.
    pub total_saved: Usd,
    pub total_tokens: u64,
    /// Uncached input (of a Codex call whose input does not split, its whole input).
    pub input_tokens: u64,
    pub cache_write_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    pub total_calls: u64,
    /// Sessions with a call in the week; subagents and child threads count under their parents.
    pub total_sessions: u64,
    pub total_projects: u64,
    pub active_providers_count: u32,
    /// Cache reads / (uncached input + cache writes + cache reads), over the calls whose input
    /// splits.
    pub hit_rate: Option<f64>,
    /// The previous week over the same elapsed time.
    pub prev_same_cost: Usd,
    /// The whole previous week.
    pub prev_full_cost: Usd,
    /// Change against `prev_same_cost`; `None` when that is zero.
    pub wow_cost_pct: Option<f64>,
    pub wow_calls_pct: Option<f64>,
    pub wow_tokens_pct: Option<f64>,
    pub top3_projects_share: Option<f64>,
    /// Calls whose model has no public price: in no amount.
    pub unpriced_calls: u64,
    /// Calls priced only in part: the amounts include what could be priced.
    pub partial_calls: u64,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct TimeAndLeverage {
    /// Wall-clock hours some agent was responding (gaps of 5 minutes or less join; each stretch
    /// counts 30 more seconds).
    pub human_wall_hours: f64,
    /// The same for each session alone, added up.
    pub total_agent_hours: f64,
    /// `total_agent_hours / human_wall_hours`; 0 without activity.
    pub leverage: f64,
    /// Most sessions with a call in one 5-minute bucket.
    pub peak_concurrency: u32,
    /// Start of the earliest such bucket, `12/02 20:45`.
    pub peak_concurrency_at: Option<String>,
    /// `周三`.
    pub peak_concurrency_weekday: Option<String>,
    /// Share of active 5-minute buckets with two or more sessions.
    pub multi_session_pct: Option<f64>,
    /// Names of the providers with the most wall-clock hours and the most agent hours.
    pub wall_longest_provider: Option<String>,
    pub agent_hours_longest_provider: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ProviderStats {
    /// `claude`, `codex` or `agy`.
    pub key: String,
    /// `Claude Code`, `Codex`, `Antigravity`.
    pub name: String,
    pub cost: Usd,
    pub cost_share: Option<f64>,
    pub calls: u64,
    pub calls_share: f64,
    pub sessions: u64,
    pub sessions_share: f64,
    pub wall_hours: f64,
    pub agent_hours: f64,
    pub hit_rate: Option<f64>,
    pub saved: Usd,
    pub tokens: u64,
    pub output_tokens: u64,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct DayStats {
    /// `2026-11-30` (a usage day: from 04:00).
    pub date: String,
    /// `11/30`.
    pub label: String,
    /// `周一` … `周日`.
    pub weekday: String,
    pub cost: Usd,
    pub claude: Usd,
    pub codex: Usd,
    pub agy: Usd,
    pub calls: u64,
    /// Shares of the week's total cost, for bars without amounts.
    pub cost_share: Option<f64>,
    pub claude_share: Option<f64>,
    pub codex_share: Option<f64>,
    pub agy_share: Option<f64>,
    /// The day has not begun yet.
    pub future: bool,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ProjectStats {
    /// The directory's name (`parent/name` when two share one), `Unknown` without a path.
    pub name: String,
    pub cost: Usd,
    /// Share of the week's cost.
    pub share: Option<f64>,
    pub calls: u64,
    pub sessions: u64,
    pub tokens: u64,
    pub claude: Usd,
    pub codex: Usd,
    pub agy: Usd,
    /// In the legend's order, only the models with a cost.
    pub model_segments: Vec<Segment>,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Segment {
    pub label: String,
    pub color: String,
    pub cost: Usd,
    /// Share of the project's cost.
    pub pct: f64,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct LegendEntry {
    pub label: String,
    pub color: String,
    /// Share of the week's cost.
    pub share: f64,
    /// The provider the model cost the most through; `None` for `其他`.
    pub provider: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ModelStats {
    pub provider: String,
    pub provider_name: String,
    /// The normalized model id (`claude-opus-5-5`, `gpt-6.2-sol`, `gemini-4-neon`).
    pub model_key: String,
    /// `Opus 5.5`, `GPT-6.2-sol`, `Gemini 4 Neon`.
    pub label: String,
    pub cost: Usd,
    pub cost_share: Option<f64>,
    pub calls: u64,
    pub calls_share: f64,
    pub tokens: u64,
    pub output_tokens: u64,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

/// The five longest lists of sessions, at most 5 each.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SessionLists {
    pub most_expensive: Vec<SessionRecord>,
    /// By the time between the first and the last call in the week.
    pub longest_span: Vec<SessionRecord>,
    /// By active time.
    pub deepest_grind: Vec<SessionRecord>,
    /// 15 calls and $2 or more, lowest hit rate first, ties by cost.
    pub lowest_hit_rate: Vec<SessionRecord>,
    /// By the cost of uncached input and cache writes.
    pub highest_non_cache: Vec<SessionRecord>,
    /// Claude sessions by what their cache rebuilds cost.
    pub top_rebuild_bleeders: Vec<RebuildSession>,
}

/// A session's part in the week.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct SessionRecord {
    pub provider: String,
    pub provider_name: String,
    /// The client's session / thread / conversation id.
    pub id: String,
    pub short_id: String,
    pub project: String,
    pub title: String,
    pub cost: Usd,
    pub uncached_cost: Usd,
    /// Share of `cost`; `None` when the session cost nothing known.
    pub uncached_share: Option<f64>,
    pub saved: Usd,
    pub calls: u64,
    pub hit_rate: Option<f64>,
    pub span_hours: f64,
    pub active_mins: u64,
    pub main_model: Option<String>,
    /// From the index; `None` when it does not count them (Codex).
    pub tools: Option<u64>,
    /// Claude only, from the index.
    pub lines_added: Option<u64>,
    pub lines_removed: Option<u64>,
    /// `12/02 06:45`, first and last call in the week.
    pub start_str: String,
    pub end_str: String,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct RebuildSession {
    pub provider: String,
    pub provider_name: String,
    pub id: String,
    pub short_id: String,
    pub project: String,
    pub title: String,
    pub rebuild_cost: Usd,
    pub rebuilds: u64,
    pub unpriced_rebuilds: u64,
    pub dropped: u64,
    /// Cause codes, the costliest first.
    pub causes: Vec<String>,
    pub cause_labels: Vec<String>,
    pub session_cost: Usd,
    pub hit_rate: Option<f64>,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CacheAnatomy {
    pub rebuild_count: u64,
    /// The cache writes of the rebuilding calls (as `asm cache`); the causes add up to it.
    pub rebuild_cost: Usd,
    pub rebuild_dropped: u64,
    pub unpriced_rebuilds: u64,
    pub causes: Vec<CauseStats>,
    pub keep_warm: KeepWarm,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CauseStats {
    /// `compaction`, `idle`, `effort`, `model_switch`, `fast_mode`, …
    pub cause: String,
    pub label: String,
    pub count: u64,
    pub dropped: u64,
    pub written: u64,
    pub cost: Usd,
    /// Share of `rebuild_cost`.
    pub cost_share: Option<f64>,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct KeepWarm {
    /// `[asm keep-warm]` turns of the week that got a response.
    pub calls: u64,
    pub cost_usd: Usd,
    /// The 1-hour cache writes they avoided, less what they cost.
    pub saved_usd: Usd,
    pub idle_bleed_count: u64,
    pub idle_bleed_cost: Usd,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Rhythm {
    /// 24 entries, by the local clock hour.
    pub hours: Vec<HourStats>,
    /// `10:00`; the hour with the most cost (then calls), `None` without calls.
    pub peak_hour: Option<String>,
    pub peak_cost: Usd,
    /// The busiest hour from 06:00 to 12:00.
    pub morning_peak_hour: Option<String>,
    pub morning_peak_cost: Usd,
    /// The busiest hour from 18:00 to 23:00.
    pub evening_peak_hour: Option<String>,
    pub evening_peak_cost: Usd,
    /// The hour with the least cost (then calls), `None` in an empty week.
    pub quiet_hour: Option<String>,
    pub quiet_cost: Usd,
    /// Calls between 00:00 and 03:59 (they belong to the usage day before).
    pub late_night_calls: u64,
    pub late_night_cost: Usd,
    /// The call latest in the night (closest to 04:00); `None` when there was none.
    pub latest_night: Option<LatestNight>,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct HourStats {
    pub hour: u32,
    pub calls: u64,
    pub cost: Usd,
    pub cost_share: Option<f64>,
    /// The amounts here that leave calls out (see `Usd`).
    pub partial_amounts: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct LatestNight {
    /// `12/02 03:40`.
    pub time_str: String,
    pub hour_min: String,
    pub weekday: String,
    pub provider: String,
    pub provider_name: String,
    pub project: String,
    pub title: String,
    pub id: String,
    pub short_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Craft {
    /// Sums over the indexed sessions with a call in the week (their whole lifetime).
    pub user_messages: u64,
    pub tool_uses: u64,
    pub subagents: u64,
    /// Claude only.
    pub lines_added: u64,
    pub lines_removed: u64,
    /// Output tokens / 250,000.
    pub novel_equivalents: u64,
    /// Output tokens / 30.
    pub code_line_equivalents: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Persona {
    pub title: String,
    pub tag: String,
    pub desc: String,
    /// `并行杠杆 4.49× ≥ 3.5×`.
    pub rule: String,
    pub top_provider: Option<String>,
    pub top_project: Option<String>,
    pub top_model: Option<String>,
    /// The text to copy; its numbers are this report's.
    pub summary_markdown: String,
}
