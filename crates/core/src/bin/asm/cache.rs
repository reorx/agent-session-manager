//! Cache overview and lifetime details; all statistics come from core index queries.
use std::{cmp::Ordering, collections::HashMap, io::Write, time::Instant};
use agent_session_core::{claude::paths::home_dir, format::{fmt_usd, fmt_datetime, parse_ts}, model::*, pricing::normalize,
    search::sessions::{ProjectMatcher, SessionFilter, select_sessions}};
use anyhow::Result;
use clap::{Args, ValueEnum};
use serde_json::{Value, json};
use crate::cost::sources::estimate_text;
use crate::{App, agent::{ProviderArgs, RangeArgs, SourceScope, now_ms, project_name, resolve_id, rfc3339, title, usage}};

#[path = "cache_codex.rs"]
mod codex;
#[path = "cache_agy.rs"]
mod agy;

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Group { Day, Project, Model }
#[derive(Clone, Copy, Debug, PartialEq, ValueEnum)]
enum Sort { RebuildCost, Hit, Tokens, Cost }
impl Sort {
    fn name(self) -> &'static str { match self { Self::RebuildCost => "rebuild-cost", Self::Hit => "hit", Self::Tokens => "tokens", Self::Cost => "cost" } }
}
impl Group {
    fn name(self) -> &'static str { match self { Self::Day => "day", Self::Project => "project", Self::Model => "model" } }
    fn core(self) -> CacheGroup { match self { Self::Day => CacheGroup::Day, Self::Project => CacheGroup::Project, Self::Model => CacheGroup::Model } }
}
#[derive(Args)]
pub struct CacheArgs {
    /// Inspect one session's entire lifetime (unique prefix accepted)
    #[arg(value_name = "ID", conflicts_with_all = ["days", "since", "until", "projects", "model", "include_self", "by", "sort", "limit"])]
    id: Option<String>,
    #[command(flatten)]
    source: ProviderArgs,
    #[command(flatten)]
    range: RangeArgs,
    /// Project directory or substring (repeatable)
    #[arg(short = 'p', long = "project", value_name = "P", allow_hyphen_values = true)]
    projects: Vec<String>,
    /// Normalized model of each call, including subagents
    #[arg(long, value_name = "M")]
    model: Option<String>,
    /// Include the current Claude, Codex and agy sessions in the overview
    #[arg(long)]
    include_self: bool,
    /// Add a group table
    #[arg(long, value_enum)]
    by: Option<Group>,
    /// Session ranking (default: rebuild-cost; cost: what the calls in range cost)
    #[arg(long, value_enum)]
    sort: Option<Sort>,
    /// Maximum ranked sessions (default 10; 0 is unlimited)
    #[arg(short = 'n', long, value_name = "N")]
    limit: Option<usize>,
    /// Include indexed calls in lifetime details
    #[arg(long, requires = "id")]
    calls: bool,
    /// One JSON object
    #[arg(long)]
    json: bool,
    /// Skip refresh when the index has already been scanned
    #[arg(long)]
    no_scan: bool,
}

impl App {
    pub(crate) fn cache(&mut self, args: CacheArgs) -> Result<()> {
        let result = self.cache_inner(&args);
        self.fail_as_json(args.json, result)
    }
    fn cache_inner(&mut self, a: &CacheArgs) -> Result<()> {
        let started = Instant::now();
        if a.id.as_ref().is_some_and(|s| s.trim().is_empty()) { return Err(usage("ID is empty")); }
        let range = a.range.resolve(now_ms(), a.id.is_none().then_some(7))?;
        let (db, refresh) = self.open_db_refreshed(!a.no_scan)?;
        // One read snapshot, including metadata, all three aggregates and lifetime details.
        let _snapshot = db.conn().unchecked_transaction()?;
        let scope = a.source.scope(&db)?;
        let excluded = scope.excluded(a.include_self || a.id.is_some());
        let excluded_claude = excluded.iter().find(|id| id.provider() == Provider::Claude);
        let sessions = if let Some(id) = &a.id {
            vec![resolve_id(id, db.find_by_prefix_in(scope.provider, id)?, scope.show_provider, scope.show_agy)?]
        } else {
            let cwd = crate::agent::current_dir_for(&a.projects)?;
            select_sessions(&db, &SessionFilter {
                provider: scope.provider,
                projects: a.projects.iter().map(|p| ProjectMatcher::parse(p, &cwd, &home_dir())).collect(),
                exclude: excluded.clone(), ..Default::default()
            })?
        };
        let provider = a.id.as_ref().map(|_| sessions[0].id.provider()).or(scope.provider);
        let show_claude = provider.is_none_or(|p| p == Provider::Claude);
        // by `provider`, not `scope`'s: with an ID it is that session's own source
        let show_codex = scope.show_codex && provider.is_none_or(|p| p == Provider::Codex);
        let show_agy = scope.show_agy && provider.is_none_or(|p| p == Provider::Agy);
        let model = a.model.as_deref().map(|m| normalize(m).to_string());
        let query = CacheQuery { since_ms: range.since_ms, until_ms: range.until_ms, model: model.clone(), group: a.by.map(Group::core) };
        // Claude's statistics and agy's (`CacheReport::agy`) come from the same query
        let claude = if show_claude || show_agy { db.query_cache(&query, &sessions)? } else { CacheReport::default() };
        let codex = if show_codex { codex::CodexCache::query(&db, &query, &sessions, a.id.is_some())? } else { codex::CodexCache::default() };
        let agy_detail = match &a.id {
            Some(_) if show_agy => Some(db.agy_cache(&sessions[0].id)?),
            _ => None,
        };
        let sort = a.sort.unwrap_or(Sort::RebuildCost);
        let limit = a.limit.unwrap_or(10);
        let (total, results) = if a.id.is_some() { (1, vec![]) } else {
            cache_ranking(&sessions, &claude, &codex, scope, sort, limit)
        };
        let shown = if a.id.is_some() { 1 } else { results.len() };
        let mut groups: Vec<_> = claude.groups.iter().collect();
        groups.sort_by(|(a, _), (b, _)| a.is_none().cmp(&b.is_none()).then(a.cmp(b)));
        let groups: Vec<_> = groups.into_iter().map(|(key, s)| json!({"key":key,"stats":stats_json(s)})).collect();
        let session = a.id.as_ref().map(|_| session_json(&sessions[0], scope));
        let breaks = if a.id.is_some() && show_claude { db.cache_breaks(&sessions[0].id)? } else { vec![] };
        let indexed_calls = if show_claude && (a.calls || (a.id.is_some() && !a.json)) { db.cache_calls(&sessions[0].id)? } else { vec![] };
        let gaps = reply_gaps(&indexed_calls);
        let rebuilds: Vec<_> = breaks.iter().map(break_json).collect();
        let calls: Vec<_> = indexed_calls.iter().filter(|_| a.calls).map(|c| json!({"msg_id":c.facts.msg_id,"offset":c.byte_offset,"turn":c.turn,
            "time":c.facts.ts.and_then(rfc3339),"model":normalize(&c.facts.model),"prompt_tokens":c.facts.prompt,
            "prompt_cache_read":c.facts.read,"tokens":c.facts.tokens,"rebuild":breaks.iter().any(|b| b.msg_id == c.facts.msg_id)})).collect();
        let mut value = json!({"meta":{"command":"cache","query":a.id,"range":range.json(),"projects":a.projects,
            "model":model,"excluded_session":excluded_claude,"by":a.by.map(Group::name),
            "sort":a.id.is_none().then_some(sort.name()),"limit":a.id.is_none().then_some(limit),
            "index_refresh":refresh.as_str(),"elapsed_ms":started.elapsed().as_millis(),"total":total,"shown":shown,"truncated":shown<total},
            "totals":show_claude.then(|| stats_json(&claude.totals)),"groups":groups,"results":results,"session":session,"rebuilds":rebuilds,"calls":calls});
        scope.json_meta(&mut value["meta"], a.id.is_none().then_some(&excluded));
        if show_codex {
            value["codex"] = codex.json(a.calls);
        }
        if show_agy {
            value["agy"] = agy::json(&claude.agy, agy_detail.as_ref(), a.calls);
        }
        if a.json { self.write_json(&value) } else {
            self.cache_text(&value, show_claude.then_some(&claude.totals), &range.label, &gaps)
        }
    }

    fn cache_text(&mut self, v: &Value, s: Option<&CacheStats>, range: &str, gaps: &HashMap<String, Option<i64>>) -> Result<()> {
        let mut heading = format!("{range} · {}", counted(v["meta"]["total"].as_u64().unwrap(), "session", "sessions"));
        if let Some(s) = s {
            let source = if v["meta"].get("provider").is_some() { "Claude " } else { "" };
            heading.push_str(&format!(" · {source}{}", counted(s.main_thread_calls, "main-thread call", "main-thread calls")));
        }
        writeln!(self.out, "{heading}")?;
        if !v["session"].is_null() { self.cache_session_line(&v["session"], None)?; }
        if let Some(s) = s {
            self.cache_claude_text(v, s)?;
        }
        if let Some(codex) = v.get("codex") {
            self.codex_cache_text(codex)?;
        }
        if let Some(agy) = v.get("agy") {
            self.agy_cache_text(agy)?;
        }
        if !v["results"].as_array().unwrap().is_empty() { writeln!(self.out, "top sessions by {}:", string(&v["meta"]["sort"]))?; }
        for r in v["results"].as_array().unwrap() { self.cache_session_line(r, Some(&r["stats"]))?; }
        if v["meta"]["truncated"] == true { writeln!(self.out, "showing {} of {} sessions, use -n for more", count(&v["meta"]["shown"]), count(&v["meta"]["total"]))?; }
        self.claude_cache_details(v, gaps)
    }

    fn cache_claude_text(&mut self, v: &Value, s: &CacheStats) -> Result<()> {
        if s.calls == 0 && s.main_thread_calls == 0 { writeln!(self.out, "0 calls in range")?; }
        writeln!(self.out, "input {} tokens: cache read {} · cache write {} (1h {}) · uncached {}", commas(s.input_tokens),
            percent(s.hit_rate), percent(s.write_rate), percent(s.write_1h_share), percent(s.uncached_rate))?;
        writeln!(self.out, "rebuilds {} · {} tokens written · {}", commas(s.rebuilds), commas(s.written), money(s.cost_usd))?;
        for (cause, c) in &s.causes {
            let gap = c.median_gap_ms.map(|n| format!(" · median gap {}", duration(n as i64))).unwrap_or_default();
            writeln!(self.out, "  {cause}  {} · {}{gap}", commas(c.rebuilds), money(c.cost_usd))?;
        }
        for g in v["groups"].as_array().unwrap() {
            let s = &g["stats"];
            writeln!(self.out, "{}  hit {} · write {} · rebuilds {} · {}", string(&g["key"]),
                percent(s["hit_rate"].as_f64()), percent(s["write_rate"].as_f64()), count(&s["rebuilds"]), money(s["cost_usd"].as_f64()))?;
        }
        Ok(())
    }

    fn claude_cache_details(&mut self, v: &Value, gaps: &HashMap<String, Option<i64>>) -> Result<()> {
        for b in v["rebuilds"].as_array().unwrap() {
            writeln!(self.out, "turn {} · {} · {} · dropped {} · written {} · {}", number(&b["turn"]), time(&b["time"]),
                cause_text(&b["cause"], gaps.get(string(&b["msg_id"])).copied().flatten()), count(&b["dropped"]), count(&b["written"]), money(b["cost_usd"].as_f64()))?;
        }
        for c in v["calls"].as_array().unwrap() {
            let t = &c["tokens"];
            writeln!(self.out, "{} · turn {} · {} · prompt {} · read {} · write 5m {} / 1h {} · uncached {}{}", time(&c["time"]),
                number(&c["turn"]), string(&c["model"]), count(&c["prompt_tokens"]), count(&c["prompt_cache_read"]), count(&t["cache_write_5m"]), count(&t["cache_write_1h"]),
                count(&t["input"]), if c["rebuild"] == true { " · rebuild" } else { "" })?;
        }
        Ok(())
    }

    fn cache_session_line(&mut self, r: &Value, stats: Option<&Value>) -> Result<()> {
        let metrics = match stats {
            Some(s) if r["provider"] == "codex" => format!(" · {}", codex::metrics(s)),
            Some(s) if r["provider"] == "agy" => format!(" · {}", agy::metrics(s)),
            Some(s) => format!(" · hit {} · rebuilds {} · {}", percent(s["hit_rate"].as_f64()), count(&s["rebuilds"]), money(s["cost_usd"].as_f64())),
            None => String::new(),
        };
        let source = r["provider"].as_str().map(|p| format!(" · {p}")).unwrap_or_default();
        // `--sort cost`: what the calls in the range cost, after the title
        let range_cost = r.get("estimated_usd").map(|usd| format!(" · cost in range {}", estimate_text(usd.as_f64(), r["partial"] == true))).unwrap_or_default();
        writeln!(self.out, "{}{source}  {}  {}{metrics}  {}{range_cost}", string(&r["session_id"]), time(&r["updated_at"]), string(&r["project"]), string(&r["title"]))?;
        if stats.is_none() { writeln!(self.out, "started {} · updated {}", time(&r["started_at"]), time(&r["updated_at"]))?; }
        Ok(())
    }
}

enum RankStats<'a> {
    Claude(&'a CacheStats),
    Codex(&'a codex::CodexStats),
    /// No rebuild and no rebuild cost: after the known costs, as Codex's.
    Agy(&'a ReadDropStats),
}

impl RankStats<'_> {
    fn order(&self, other: &Self, sort: Sort) -> Ordering {
        let cost = |s: &Self| match s { Self::Claude(s) => s.cost_usd, Self::Codex(_) | Self::Agy(_) => None };
        let hit = |s: &Self| match s { Self::Claude(s) => s.hit_rate, Self::Codex(s) => s.hit_rate(), Self::Agy(s) => s.hit_rate };
        let tokens = |s: &Self| match s { Self::Claude(s) => Some(s.input_tokens), Self::Codex(s) => s.input, Self::Agy(s) => Some(s.input_tokens) };
        match sort {
            Sort::RebuildCost => optional_number(cost(self), cost(other), true),
            Sort::Hit => optional_number(hit(self), hit(other), false),
            Sort::Tokens => tokens(other).cmp(&tokens(self)),
            // ranked by `cache_ranking` on the range cost, which is not a part of these stats
            Sort::Cost => Ordering::Equal,
        }
    }

    fn json(&self) -> Value {
        match self {
            Self::Claude(s) => stats_json(s),
            Self::Codex(s) => s.json(),
            Self::Agy(s) => agy::stats_json(s),
        }
    }
}

fn cache_ranking(sessions: &[SessionSummary], claude: &CacheReport, codex: &codex::CodexCache, scope: SourceScope, sort: Sort, limit: usize) -> (usize, Vec<Value>) {
    let mut ranked: Vec<_> = sessions.iter().filter_map(|s| {
        let (stats, cost) = match s.id.provider() {
            Provider::Claude => (RankStats::Claude(claude.sessions.get(s.id.row_key())?), claude.costs.get(s.id.row_key())),
            Provider::Codex => { let c = codex.sessions.get(&s.id)?; (RankStats::Codex(c), Some(&c.cost)) }
            Provider::Agy => (RankStats::Agy(claude.agy.sessions.get(s.id.row_key())?), claude.agy.costs.get(s.id.row_key())),
        };
        Some((s, stats, cost.copied().unwrap_or_default()))
    }).collect();
    ranked.sort_by(|(a, av, ac), (b, bv, bc)| {
        let by_sort = if sort == Sort::Cost { optional_number(ac.estimated_usd, bc.estimated_usd, true) } else { av.order(bv, sort) };
        by_sort.then_with(|| b.updated_at.cmp(&a.updated_at)).then_with(|| a.id.row_key().cmp(b.id.row_key()))
    });
    let total = ranked.len();
    if limit > 0 { ranked.truncate(limit); }
    let results = ranked.into_iter().map(|(s, stats, cost)| {
        let mut v = session_json(s, scope);
        v["stats"] = stats.json();
        if sort == Sort::Cost {
            v["estimated_usd"] = json!(cost.estimated_usd);
            v["partial"] = json!(cost.partial > 0 || cost.unknown > 0);
        }
        v
    }).collect();
    (total, results)
}

fn optional_number(a: Option<f64>, b: Option<f64>, descending: bool) -> Ordering {
    match (a, b) { (Some(a), Some(b)) => if descending { b.total_cmp(&a) } else { a.total_cmp(&b) },
        (None, Some(_)) => Ordering::Greater, (Some(_), None) => Ordering::Less, _ => Ordering::Equal }
}
fn session_json(s: &SessionSummary, scope: SourceScope) -> Value {
    let updated_at = (s.id.provider() == Provider::Claude || s.updated_at != 0).then(|| rfc3339(s.updated_at)).flatten();
    let mut value = json!({"session_id":s.id.native(),"title":title(s),"project":project_name(s),"project_path":s.project_path,
        "started_at":s.started_at.and_then(rfc3339),"updated_at":updated_at});
    scope.json_provider(&mut value, &s.id);
    value
}
fn stats_json(s: &CacheStats) -> Value {
    let mut v = serde_json::to_value(s).expect("cache statistics serialize");
    v["causes"] = s.causes.iter().map(|(code, stats)| { let mut v = serde_json::to_value(stats).unwrap(); v["cause"] = code.clone().into(); v }).collect();
    v
}
fn break_json(b: &IndexedCacheBreak) -> Value {
    let cause = match &b.rebuilt.cause {
        CacheBreakCause::EffortChange { from, to } => json!({"kind":"effort","from":from,"to":to}),
        CacheBreakCause::RequestSettings { sign_in } => json!({"kind":if *sign_in {"sign_in"} else {"request_settings"}}),
        c => serde_json::to_value(c).unwrap(),
    };
    json!({"msg_id":b.msg_id,"offset":b.byte_offset,"turn":b.turn,"time":b.rebuilt.ts.and_then(rfc3339),
        "model":normalize(&b.model),"dropped":b.rebuilt.dropped,"written":b.rebuilt.written,"cost_usd":b.rebuilt.cost_usd,"cause":cause})
}
fn cause_text(c: &Value, gap: Option<i64>) -> String {
    let kind = string(&c["kind"]);
    if kind == "idle" {
        return format!("idle · gap {} / TTL {}", duration(c["gap_ms"].as_i64().unwrap()), duration(c["ttl_ms"].as_i64().unwrap()));
    }
    let cause = match kind {
        "model_switch" => format!("model_switch from {}", string(&c["from"])),
        "effort" => format!("effort {} → {}", string(&c["from"]), string(&c["to"])),
        "fast_mode" => format!("fast_mode on={}", c["on"]),
        _ => kind.to_string(),
    };
    format!("{cause} · reply gap {}", gap.map(duration).unwrap_or_else(|| "—".into()))
}

/// Mirror the tracker's ancestor/file-order fallback, using only earlier indexed calls.
/// Request starts are not persisted; keep this explicitly a reply interval in text.
fn reply_gaps(calls: &[IndexedCacheCall]) -> HashMap<String, Option<i64>> {
    let mut seen: HashMap<&str, &IndexedCacheCall> = HashMap::new();
    let mut last: Option<&IndexedCacheCall> = None;
    let mut gaps = HashMap::new();
    for c in calls {
        let previous = c.parent_msg_id.as_deref().and_then(|id| seen.get(id).copied()).or(last);
        let gap = c.facts.ts.zip(previous.and_then(|p| p.facts.ts)).map(|(a, b)| a.saturating_sub(b));
        gaps.insert(c.facts.msg_id.clone(), gap);
        seen.insert(&c.facts.msg_id, c);
        last = Some(c);
    }
    gaps
}
fn time(v: &Value) -> String {
    v.as_str().and_then(parse_ts).map(|ms| fmt_datetime(Some(ms))).unwrap_or_else(|| "—".into())
}
fn commas(n: u64) -> String {
    let digits = n.to_string();
    let mut text = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 { text.push(','); }
        text.push(digit);
    }
    text
}
fn count(v: &Value) -> String { v.as_u64().map(commas).unwrap_or_else(|| "—".into()) }
fn counted(n: u64, one: &str, many: &str) -> String { format!("{} {}", commas(n), if n == 1 { one } else { many }) }
fn duration(ms: i64) -> String {
    let seconds = ms.unsigned_abs() / 1000;
    let text = if seconds >= 3600 { format!("{}h {}m", seconds / 3600, seconds % 3600 / 60) }
        else if seconds >= 60 { format!("{}m {}s", seconds / 60, seconds % 60) }
        else { format!("{seconds}s") };
    if ms < 0 { format!("-{text}") } else { text }
}
fn string(v: &Value) -> &str { v.as_str().unwrap_or("—") }
fn number(v: &Value) -> String { if v.is_null() { "—".into() } else { v.to_string() } }
fn percent(v: Option<f64>) -> String { v.map(|n| crate::agent::percent_text((n * 1000.0) as u64)).unwrap_or_else(|| "—".into()) }
fn money(v: Option<f64>) -> String { v.map(fmt_usd).unwrap_or_else(|| "unpriced".into()) }
