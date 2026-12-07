//! The weekly report over three ledgers and an index built with the real schemas.

use std::path::{Path, PathBuf};

use agent_session_core::agy::ledger::AgyLedger;
use agent_session_core::claude::paths::{agy_ledger_path, codex_ledger_path, ledger_path};
use agent_session_core::codex::ledger::CodexLedger;
use agent_session_core::index::Db;
use agent_session_core::ledger::Ledger;
use agent_session_core::model::{CacheBreak, CacheBreakCause, CacheQuery, CodexThread, IndexedCacheBreak};
use agent_session_core::pricing;
use agent_session_core::report::{WeeklyReport, WeeklyReportOptions, build_weekly_report_in};
use agent_session_core::search::sessions::{SessionFilter, select_sessions};
use agent_session_core::usage::{CodexUsageData, Span, UsageData, day_start_ms};
use chrono::{FixedOffset, NaiveDate, TimeZone};
use rusqlite::{Connection, params};

const WEEK: &str = "2026-W49";
const ALPHA: &str = "/w/alpha";
const BETA: &str = "/w/beta";

fn tz() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).unwrap()
}

/// Local time in 2026: `at(11, 30, 10, 0)`.
fn at(month: u32, day: u32, hour: u32, minute: u32) -> i64 {
    tz().with_ymd_and_hms(2026, month, day, hour, minute, 0).unwrap().timestamp_millis()
}

struct Data {
    _tmp: tempfile::TempDir,
    index: PathBuf,
}

impl Data {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("index-multi.sqlite");
        drop(Db::open(&index).unwrap());
        drop(Ledger::open(&ledger_path(&index)).unwrap());
        drop(CodexLedger::open(&codex_ledger_path(&index)).unwrap());
        drop(AgyLedger::open(&agy_ledger_path(&index)).unwrap());
        Data { _tmp: tmp, index }
    }

    fn index_db(&self) -> Connection {
        Connection::open(&self.index).unwrap()
    }

    fn claude_db(&self) -> Connection {
        Connection::open(ledger_path(&self.index)).unwrap()
    }

    /// A Claude session the ledger knows.
    fn claude_session(&self, id: &str, project: Option<&str>, title: &str) {
        let db = self.claude_db();
        let key = project.map(|p| p.replace('/', "-")).unwrap_or_else(|| format!("-nowhere-{id}"));
        db.execute("INSERT OR IGNORE INTO projects VALUES (?1, ?2)", params![key, project]).unwrap();
        db.execute("INSERT INTO sessions VALUES (?1, ?2, ?3, 'cli', 0, 0, 0)", params![id, key, title]).unwrap();
    }

    /// `tokens`: uncached input, 1-hour writes, reads, output.
    fn claude_call(&self, session: &str, agent: &str, ts: i64, model: &str, tokens: [u64; 4]) {
        let db = self.claude_db();
        let n: i64 = db.query_row("SELECT count(*) FROM responses", [], |r| r.get(0)).unwrap();
        db.execute(
            "INSERT INTO responses VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8, ?9, 0, 0)",
            params![session, agent, format!("msg-{n}"), model, ts, tokens[0] as i64, tokens[1] as i64, tokens[2] as i64, tokens[3] as i64],
        )
        .unwrap();
        drop(db);
        Ledger::open(&ledger_path(&self.index)).unwrap().refresh_hourly(session).unwrap();
    }

    fn codex_thread(&self, id: &str, owner: &str, project: &str, title: &str) {
        let db = Connection::open(codex_ledger_path(&self.index)).unwrap();
        let facts = CodexThread { model_provider: Some("openai".into()), ..Default::default() };
        db.execute(
            "INSERT INTO threads VALUES (?1, ?2, ?2, ?3, '', 0, 0, NULL, NULL, NULL, ?4, 'state', 0)",
            params![id, project, title, serde_json::to_string(&facts).unwrap()],
        )
        .unwrap();
        db.execute("INSERT INTO owners VALUES (?1, ?2, NULL, NULL)", params![id, owner]).unwrap();
    }

    /// `input` includes `cached`.
    fn codex_call(&self, thread: &str, ts: i64, model: &str, input: u64, cached: u64, output: u64) {
        let db = Connection::open(codex_ledger_path(&self.index)).unwrap();
        let n: i64 = db.query_row("SELECT count(*) FROM responses", [], |r| r.get(0)).unwrap();
        db.execute(
            "INSERT INTO responses VALUES (?1, ?2, NULL, NULL, NULL, ?3, NULL, NULL, ?4, ?5, 'turn', ?6, ?7, 0, ?8, 0, ?9, NULL, NULL, 0)",
            params![thread, format!("r-{n}"), n, ts, model, input as i64, cached as i64, output as i64, (input + output) as i64],
        )
        .unwrap();
    }

    fn agy_conversation(&self, id: &str, owner: &str, project: Option<&str>, title: &str) {
        let db = Connection::open(agy_ledger_path(&self.index)).unwrap();
        db.execute(
            "INSERT INTO conversations VALUES ('/agy', ?1, ?2, ?2, ?3, '', 0, 0, NULL, NULL, 0, '{}', 'state', 0)",
            params![id, project, title],
        )
        .unwrap();
        db.execute("INSERT INTO owners VALUES (?1, ?2, NULL)", params![id, owner]).unwrap();
    }

    fn agy_call(&self, conversation: &str, ts: i64, model: &str, input: u64, cache_read: u64, output: u64) {
        let db = Connection::open(agy_ledger_path(&self.index)).unwrap();
        let n: i64 = db.query_row("SELECT count(*) FROM responses", [], |r| r.get(0)).unwrap();
        db.execute(
            "INSERT INTO responses VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7, 0)",
            params![conversation, n, ts, model, input as i64, cache_read as i64, output as i64],
        )
        .unwrap();
    }

    /// An index row: `(tool_use, user_msg, subagent, lines)`.
    fn index_session(&self, row_id: &str, project: &str, title: &str, counts: (u64, u64, u64), lines: Option<(u64, u64)>) {
        let db = self.index_db();
        let (provider, native) = match row_id.split_once(':') {
            Some((p, n)) => (p, n),
            None => ("claude", row_id),
        };
        db.execute("INSERT OR IGNORE INTO projects (key, path) VALUES (?1, ?1)", [project]).unwrap();
        let pid: i64 = db.query_row("SELECT id FROM projects WHERE key = ?1", [project], |r| r.get(0)).unwrap();
        db.execute(
            "INSERT INTO sessions (id, provider, native_id, project_id, title, tool_use_count, user_msg_count, subagent_count, lines_added, lines_removed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![row_id, provider, native, pid, title, counts.0 as i64, counts.1 as i64, counts.2 as i64, lines.map(|l| l.0 as i64), lines.map(|l| l.1 as i64)],
        )
        .unwrap();
    }

    fn message(&self, row_id: &str, ts: i64, text: &str) {
        let db = self.index_db();
        db.execute(
            "INSERT INTO messages (session_id, uuid, role, kind, ts, text, byte_offset, byte_len) VALUES (?1, ?2, 'user', 'prompt', ?3, ?4, 0, 0)",
            params![row_id, format!("u{ts}"), ts, text],
        )
        .unwrap();
    }

    fn cache_break(&self, row_id: &str, ts: i64, cause: &str, cost: Option<f64>, dropped: u64, written: u64) {
        let db = self.index_db();
        let n: i64 = db.query_row("SELECT count(*) FROM cache_breaks", [], |r| r.get(0)).unwrap();
        let typed = match cause {
            "compaction" => CacheBreakCause::Compaction,
            "idle" => CacheBreakCause::Idle { gap_ms: 4_000_000, ttl_ms: 3_600_000 },
            _ => CacheBreakCause::Unknown,
        };
        let data = IndexedCacheBreak {
            msg_id: format!("m{n}"),
            byte_offset: n as u64,
            turn: None,
            model: "claude-opus-5-5".into(),
            rebuilt: CacheBreak { ts: Some(ts), dropped, written, cost_usd: cost, cause: typed },
        };
        db.execute(
            "INSERT INTO cache_breaks VALUES (?1, ?2, ?3, ?4, NULL, 'claude-opus-5-5', ?5, ?6, ?7, ?8, ?9)",
            params![row_id, format!("m{n}"), n, ts, dropped as i64, written as i64, cost, cause, serde_json::to_string(&data).unwrap()],
        )
        .unwrap();
    }

    fn report_at(&self, week: &str, now: i64) -> WeeklyReport {
        let opts = WeeklyReportOptions { week: Some(week.into()), now_ms: now, ..Default::default() };
        build_weekly_report_in(&self.index, &opts, &tz()).unwrap()
    }

    /// The week as it stands after it ended.
    fn report(&self) -> WeeklyReport {
        self.report_at(WEEK, at(12, 20, 12, 0))
    }

    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let dir = self.index.parent().unwrap();
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "sqlite"))
            .map(|p| (p.clone(), std::fs::read(&p).unwrap()))
            .collect();
        files.sort();
        files
    }
}

const OPUS: &str = "claude-opus-5-5";

/// Two Claude sessions (one with a subagent), a low-hit one, a Codex thread with a child, an
/// agy conversation with a child, and the previous week.
fn sample() -> Data {
    let d = Data::new();
    d.claude_session("c1", Some(ALPHA), "ledger title");
    d.claude_session("c2", Some(BETA), "uncached");
    d.claude_session("c3", None, "no project");
    // Monday 10:00–10:19, one call a minute, a subagent among them
    for i in 0..20 {
        let agent = if i % 5 == 4 { "agent-sub" } else { "" };
        d.claude_call("c1", agent, at(11, 30, 10, i), OPUS, [1_000, 2_000, 100_000, 6_000]);
    }
    // c2: 16 calls, nothing from the cache, $2.88 (above both thresholds)
    for i in 0..16 {
        d.claude_call("c2", "", at(12, 1, 20, i), OPUS, [40_000, 0, 0, 1_000]);
    }
    d.claude_call("c3", "", at(12, 2, 9, 0), "claude-haiku-4-5-20251001", [1_000, 0, 0, 100]);
    // Tuesday night, 03:40 on Wednesday: still Tuesday's usage day
    d.claude_call("c1", "", at(12, 2, 3, 40), OPUS, [100, 0, 1_000, 10]);
    // a call at 02:00 is earlier in the night than 03:40
    d.claude_call("c1", "", at(12, 3, 2, 0), OPUS, [100, 0, 1_000, 10]);

    d.codex_thread("t1", "t1", BETA, "codex task");
    d.codex_thread("t2", "t1", BETA, "child");
    for i in 0..4 {
        d.codex_call("t1", at(11, 30, 10, i), "gpt-6.2-sol", 100_000, 90_000, 2_000);
    }
    d.codex_call("t2", at(11, 30, 10, 10), "gpt-6.2-sol", 50_000, 10_000, 1_000);

    d.agy_conversation("g1", "g1", Some("/w/gamma"), "agy task");
    d.agy_conversation("g2", "g1", Some("/w/gamma"), "agy child");
    d.agy_call("g1", at(12, 3, 15, 0), "gemini-4-neon-high", 200_000, 300_000, 5_000);
    d.agy_call("g2", at(12, 3, 15, 2), "gemini-4-neon-xhigh", 1_000, 1_000, 100);

    // the previous week: Monday (within the same elapsed time), Sunday (not)
    d.claude_session("p", Some(ALPHA), "previous");
    d.claude_call("p", "", at(11, 23, 10, 0), OPUS, [100_000, 0, 0, 1_000]);
    d.claude_call("p", "", at(11, 29, 10, 0), OPUS, [200_000, 0, 0, 1_000]);

    d.index_session("c1", ALPHA, "Alpha one", (30, 5, 2), Some((100, 20)));
    d.index_session("c2", BETA, "Uncached", (3, 1, 0), None);
    d.index_session("codex:t1", BETA, "Codex indexed", (0, 4, 1), None);
    d.index_session("agy:g1", "/w/gamma", "Agy indexed", (7, 2, 0), None);
    d
}

fn claude_usd(model: &str, tokens: [u64; 4], long: bool) -> f64 {
    let price = pricing::price(model).unwrap();
    let t = agent_session_core::model::Tokens { input: tokens[0], cache_write_1h: tokens[1], cache_read: tokens[2], output: tokens[3], ..Default::default() };
    pricing::price_tokens(&price, &t, false, long).total()
}

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 0.011, "{a} != {b}");
}

/// The week's total over the three ledgers as the Usage view reads them.
fn usage_view_totals(index: &Path, span: Span) -> (f64, u64) {
    let mut claude = UsageData::default();
    claude.replace_all(Ledger::open(&ledger_path(index)).unwrap().usage(None).unwrap());
    let mut codex = CodexUsageData::default();
    codex.replace_all(CodexLedger::open(&codex_ledger_path(index)).unwrap().usage(None).unwrap());
    let mut agy = UsageData::default();
    agy.replace_all(AgyLedger::open(&agy_ledger_path(index)).unwrap().usage(None).unwrap());
    let c = claude.totals(span.from_ms, span.until_ms);
    let x = codex.totals(span);
    let a = agy.totals_with(span.from_ms, span.until_ms, pricing::agy_price);
    (
        c.cost.total() + x.cost.estimated_usd.unwrap_or(0.0) + a.cost.total(),
        c.responses + x.responses + a.responses,
    )
}

fn week_span() -> Span {
    let monday = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
    Span { from_ms: day_start_ms(monday, &tz()), until_ms: day_start_ms(monday + chrono::Days::new(7), &tz()) }
}

#[test]
fn totals_agree_with_the_usage_view_and_children_count_under_their_parents() {
    let d = sample();
    let report = d.report();
    let o = &report.overview;
    let (cost, calls) = usage_view_totals(&d.index, week_span());
    assert_eq!(o.total_calls, calls);
    close(o.total_cost.unwrap(), cost);
    // c1, c2, c3, t1, g1
    assert_eq!(o.total_sessions, 5);
    // alpha, beta, Unknown, gamma
    assert_eq!(o.total_projects, 4);
    assert_eq!(o.active_providers_count, 3);
    assert_eq!(report.meta.iso_week, WEEK);
    assert_eq!(report.meta.week_start, "2026-11-30");
    assert!(report.meta.week_complete);
    assert!(report.meta.missing.is_empty());
    assert_eq!(report.meta.day_start_hour, 4);
    assert_eq!(report.schema_version, 1);
}

#[test]
fn tokens_hit_rate_and_savings_follow_each_provider() {
    let d = sample();
    let report = d.report();
    let providers = &report.providers;
    assert_eq!(providers.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(), ["claude", "codex", "agy"]);
    let codex = &providers[1];
    // Codex's input includes what it read from the cache
    assert_eq!(codex.tokens, (4 * 100_000 + 50_000) + (4 * 2_000 + 1_000));
    assert_eq!(codex.hit_rate, Some(((4 * 90_000 + 10_000) as f64 / 450_000.0 * 1000.0).round() / 10.0));
    assert_eq!((codex.calls, codex.sessions), (5, 1));
    // saved: reads at the uncached input price less the read price (gpt-6.2-sol: $2 / $0.10)
    close(codex.saved.unwrap(), 370_000.0 * (2.0 - 0.10) / 1e6);
    let agy = &providers[2];
    // gemini-4-neon: $3 input, $0.15 read
    close(agy.saved.unwrap(), 301_000.0 * (3.0 - 0.15) / 1e6);
    assert_eq!(agy.sessions, 1);
    let claude = &providers[0];
    close(claude.saved.unwrap(), (2_000_000.0 + 2_000.0) * (4.0 - 0.20) / 1e6);
    let o = &report.overview;
    assert_eq!(o.total_tokens, providers.iter().map(|p| p.tokens).sum::<u64>());
    assert_eq!(o.total_tokens, o.input_tokens + o.cache_write_tokens + o.cache_read_tokens + o.output_tokens);
    close(o.total_saved.unwrap(), providers.iter().map(|p| p.saved.unwrap()).sum());
    let reads = o.cache_read_tokens as f64;
    let all = (o.input_tokens + o.cache_write_tokens + o.cache_read_tokens) as f64;
    assert_eq!(o.hit_rate, Some((reads / all * 1000.0).round() / 10.0));
    let shares: f64 = providers.iter().map(|p| p.calls_share).sum();
    assert!((shares - 100.0).abs() < 0.3);
}

#[test]
fn days_hours_and_providers_add_up_to_the_total() {
    let d = sample();
    let report = d.report();
    let total = report.overview.total_cost.unwrap();
    let cents = |v: f64| (v * 100.0).round() as i64;
    assert_eq!(report.days.iter().map(|d| cents(d.cost.unwrap())).sum::<i64>(), cents(total));
    for day in &report.days {
        assert_eq!(cents(day.cost.unwrap()), cents(day.claude.unwrap()) + cents(day.codex.unwrap()) + cents(day.agy.unwrap()));
    }
    assert_eq!(report.days.iter().map(|d| d.calls).sum::<u64>(), report.overview.total_calls);
    assert_eq!(report.rhythm.hours.len(), 24);
    assert_eq!(report.rhythm.hours.iter().map(|h| cents(h.cost.unwrap())).sum::<i64>(), cents(total));
    assert_eq!(report.rhythm.hours.iter().map(|h| h.calls).sum::<u64>(), report.overview.total_calls);
    assert_eq!(report.providers.iter().map(|p| cents(p.cost.unwrap())).sum::<i64>(), cents(total));
    assert_eq!(report.days.iter().map(|d| d.weekday.as_str()).collect::<Vec<_>>(), ["周一", "周二", "周三", "周四", "周五"]);
    // the 03:40 call of Wednesday is on Tuesday's bar
    assert_eq!(report.days[1].calls, 16 + 1);
}

#[test]
fn the_comparison_takes_the_previous_week_over_the_same_elapsed_time() {
    let d = sample();
    // Wednesday 12:00: the previous Monday call counts, its Sunday one does not
    let report = d.report_at(WEEK, at(12, 2, 12, 0));
    assert!(!report.meta.week_complete);
    assert_eq!(report.meta.week_end, "2026-12-02");
    let monday_prev = claude_usd(OPUS, [100_000, 0, 0, 1_000], false);
    close(report.overview.prev_same_cost.unwrap(), monday_prev);
    close(report.overview.prev_full_cost.unwrap(), monday_prev + claude_usd(OPUS, [200_000, 0, 0, 1_000], false));
    let total = report.overview.total_cost.unwrap();
    assert!((report.overview.wow_cost_pct.unwrap() - (total - monday_prev) / monday_prev * 100.0).abs() < 1.0);
    // nothing after "now": agy's call is on Thursday
    assert_eq!(report.providers[2].calls, 0);
    assert!(report.days.iter().any(|d| d.future));
    // without previous spend no percentage
    let early = d.report_at("2026-W48", at(12, 20, 12, 0));
    assert_eq!(early.overview.prev_same_cost, Some(0.0));
    assert_eq!(early.overview.wow_cost_pct, None);
}

#[test]
fn models_under_three_percent_and_past_the_sixth_become_other() {
    let d = sample();
    let report = d.report();
    let total = report.overview.total_cost.unwrap();
    let labels: Vec<&str> = report.project_model_legend.iter().map(|l| l.label.as_str()).collect();
    // haiku is far below 3% of the week
    assert_eq!(labels.last(), Some(&"其他"));
    assert!(report.other_models.contains(&"Haiku 4.5".to_string()));
    assert!(labels.contains(&"Opus 5.5") && !labels.contains(&"Haiku 4.5"));
    // every named entry is at least 3% and the legend has one per model name
    for entry in &report.project_model_legend[..labels.len() - 1] {
        assert!(entry.share >= 3.0, "{}", entry.label);
        assert!(!entry.color.is_empty());
    }
    // agy's effort suffixes are one model
    assert_eq!(labels.iter().filter(|l| **l == "Gemini 4 Neon").count(), 1);
    assert_eq!(report.models.iter().filter(|m| m.model_key == "gemini-4-neon").count(), 1);
    assert_eq!(report.models.iter().find(|m| m.model_key == "gemini-4-neon").unwrap().calls, 2);
    assert_eq!(report.models[0].label, "Opus 5.5");
    assert!(report.models.iter().any(|m| m.label == "GPT-6.2-sol" && m.model_key == "gpt-6.2-sol"));
    assert!((report.models.iter().map(|m| m.cost.unwrap()).sum::<f64>() - total).abs() < 0.05);
    // projects: the unknown one is named so, and their segments use the legend
    assert!(report.projects.iter().any(|p| p.name == "Unknown"));
    for project in &report.projects {
        assert!(project.model_segments.iter().all(|s| labels.contains(&s.label.as_str())));
        let pct: f64 = project.model_segments.iter().map(|s| s.pct).sum();
        assert!((pct - 100.0).abs() < 0.5, "{}: {pct}", project.name);
    }
}

#[test]
fn session_lists_use_the_index_titles_and_the_thresholds() {
    let d = sample();
    let report = d.report();
    let s = &report.sessions;
    assert_eq!(s.most_expensive[0].title, "Alpha one");
    let c1 = s.most_expensive.iter().find(|r| r.id == "c1").unwrap();
    assert_eq!((c1.project.as_str(), c1.calls), ("alpha", 22));
    assert_eq!((c1.tools, c1.lines_added, c1.lines_removed), (Some(30), Some(100), Some(20)));
    assert_eq!(c1.main_model.as_deref(), Some("Opus 5.5"));
    assert_eq!(c1.start_str, "11/30 10:00");
    assert_eq!(c1.end_str, "12/03 02:00");
    // Codex: no tool count, no line counts
    let t1 = s.most_expensive.iter().find(|r| r.id == "t1").unwrap();
    assert_eq!((t1.tools, t1.lines_added, t1.title.as_str()), (None, None, "Codex indexed"));
    assert_eq!(s.longest_span[0].id, "c1");
    // only sessions with 15 calls and $2 are eligible for the low-hit list
    assert_eq!(s.lowest_hit_rate.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["c2", "c1"]);
    assert_eq!(s.lowest_hit_rate[0].hit_rate, Some(0.0));
    assert!(s.lowest_hit_rate.iter().all(|r| r.calls >= 15 && r.cost.unwrap() >= 2.0));
    assert_eq!(s.highest_non_cache[0].id, "c2");
    assert_eq!(s.highest_non_cache[0].uncached_share, Some(((16.0 * 40_000.0 * 4.0 / 1e6) / s.highest_non_cache[0].cost.unwrap() * 1000.0).round() / 10.0));
    assert!(s.most_expensive.len() <= 5);
}

#[test]
fn time_leverage_and_concurrency_come_from_response_times() {
    let d = sample();
    let report = d.report();
    let t = &report.time_and_leverage;
    // Monday 10:00–10:10 has c1 and t1 at once
    assert_eq!(t.peak_concurrency, 2);
    assert_eq!(t.peak_concurrency_at.as_deref(), Some("11/30 10:00"));
    assert_eq!(t.peak_concurrency_weekday.as_deref(), Some("周一"));
    assert!(t.multi_session_pct.unwrap() > 0.0);
    assert!(t.total_agent_hours >= t.human_wall_hours);
    assert!(t.leverage >= 1.0 && t.leverage.is_finite());
    assert_eq!(report.persona.title, "深度单线程匠人");
    assert!(report.persona.summary_markdown.contains("Alpha one"));
    assert!(report.persona.summary_markdown.contains(&format!("{} API 调用", report.overview.total_calls)));
    assert_eq!(report.persona.top_provider.as_deref(), Some("Claude Code"));
}

#[test]
fn rhythm_marks_the_peaks_and_the_latest_night_call() {
    let d = sample();
    let report = d.report();
    let r = &report.rhythm;
    assert_eq!(r.morning_peak_hour.as_deref(), Some("10:00"));
    assert_eq!(r.evening_peak_hour.as_deref(), Some("20:00"));
    assert_eq!(r.quiet_hour.as_deref(), Some("00:00"));
    assert_eq!(r.late_night_calls, 2);
    let night = r.latest_night.as_ref().unwrap();
    assert_eq!((night.time_str.as_str(), night.hour_min.as_str(), night.weekday.as_str()), ("12/02 03:40", "03:40", "周三"));
    assert_eq!((night.provider.as_str(), night.project.as_str()), ("claude", "alpha"));

    let quiet = Data::new();
    quiet.claude_session("a", Some(ALPHA), "day only");
    quiet.claude_call("a", "", at(12, 1, 12, 0), OPUS, [1, 0, 0, 1]);
    let report = quiet.report();
    assert_eq!(report.rhythm.latest_night, None);
    assert_eq!(report.rhythm.late_night_calls, 0);
    assert_eq!(report.rhythm.evening_peak_hour, None);
}

#[test]
fn craft_sums_the_indexed_sessions_active_in_the_week() {
    let d = sample();
    d.index_session("idle", "/w/idle", "not in this week", (1000, 1000, 1000), Some((1000, 1000)));
    let report = d.report();
    let c = &report.craft;
    assert_eq!((c.tool_uses, c.user_messages, c.subagents), (30 + 3 + 7, 5 + 1 + 4 + 2, 2 + 1));
    assert_eq!((c.lines_added, c.lines_removed), (100, 20));
    let output = report.overview.output_tokens;
    assert_eq!(c.novel_equivalents, ((output as f64) / 250_000.0).round() as u64);
    assert_eq!(c.code_line_equivalents, ((output as f64) / 30.0).round() as u64);
}

#[test]
fn rebuild_anatomy_agrees_with_asm_cache_and_its_causes_add_up() {
    let d = sample();
    d.cache_break("c1", at(11, 30, 10, 5), "compaction", Some(1.005), 10_000, 20_000);
    d.cache_break("c1", at(11, 30, 10, 6), "idle", Some(0.334), 5_000, 6_000);
    d.cache_break("c2", at(12, 1, 20, 3), "idle", Some(0.333), 7_000, 8_000);
    // outside the week
    d.cache_break("c1", at(11, 29, 10, 0), "idle", Some(9.0), 1, 1);
    let report = d.report();
    let a = &report.cache_anatomy;
    assert_eq!((a.rebuild_count, a.rebuild_dropped), (3, 22_000));
    close(a.rebuild_cost.unwrap(), 1.005 + 0.334 + 0.333);
    let cents = |v: f64| (v * 100.0).round() as i64;
    assert_eq!(a.causes.iter().map(|c| c.count).sum::<u64>(), a.rebuild_count);
    assert_eq!(a.causes.iter().map(|c| cents(c.cost.unwrap())).sum::<i64>(), cents(a.rebuild_cost.unwrap()));
    assert_eq!(a.causes[0].cause, "compaction");
    assert_eq!(a.causes[0].label, "上下文压缩");
    assert_eq!(a.keep_warm.idle_bleed_count, 2);
    close(a.keep_warm.idle_bleed_cost.unwrap(), 0.667);
    let worst = &report.sessions.top_rebuild_bleeders;
    assert_eq!(worst[0].id, "c1");
    assert_eq!((worst[0].rebuilds, worst[0].dropped, worst[0].causes.clone()), (2, 15_000, vec!["compaction".to_string(), "idle".to_string()]));

    // the same numbers as `asm cache` over the same window
    let db = Db::open_read_only(&d.index).unwrap();
    let span = week_span();
    let sessions = select_sessions(&db, &SessionFilter::default()).unwrap();
    let cache = db.query_cache(&CacheQuery { since_ms: Some(span.from_ms), until_ms: Some(span.until_ms), ..Default::default() }, &sessions).unwrap();
    assert_eq!(cache.totals.rebuilds, a.rebuild_count);
    close(cache.totals.cost_usd.unwrap(), a.rebuild_cost.unwrap());
    for cause in &a.causes {
        assert_eq!(cache.totals.causes[&cause.cause].rebuilds, cause.count);
    }
}

#[test]
fn keep_warm_is_zero_until_a_turn_of_it_is_found() {
    let d = sample();
    let report = d.report();
    let warm = &report.cache_anatomy.keep_warm;
    assert_eq!((warm.calls, warm.cost_usd, warm.saved_usd), (0, Some(0.0), Some(0.0)));

    // two keep-warm turns: one answered within 120 s by the main thread, one by nothing
    d.message("c1", at(11, 30, 10, 3) - 5_000, "  \n[asm keep-warm] ping");
    d.message("c2", at(12, 1, 22, 0), "[asm keep-warm]");
    // not at the start, so not one
    d.message("c1", at(11, 30, 10, 4), "see [asm keep-warm] above");
    let report = d.report();
    let warm = &report.cache_anatomy.keep_warm;
    assert_eq!(warm.calls, 1);
    let call = claude_usd(OPUS, [1_000, 2_000, 100_000, 6_000], true);
    close(warm.cost_usd.unwrap(), call);
    // the avoided 1-hour write of what it read, less what it cost
    close(warm.saved_usd.unwrap(), 100_000.0 * 8.0 / 1e6 - call);
}

#[test]
fn an_empty_week_and_missing_sources_degrade_to_zeros() {
    let d = sample();
    let empty = d.report_at("2026-W30", at(12, 20, 12, 0));
    assert_eq!((empty.overview.total_calls, empty.overview.total_cost), (0, Some(0.0)));
    assert_eq!(empty.overview.hit_rate, None);
    assert_eq!(empty.overview.wow_cost_pct, None);
    assert_eq!(empty.time_and_leverage.leverage, 0.0);
    assert_eq!(empty.time_and_leverage.peak_concurrency, 0);
    assert!(empty.projects.is_empty() && empty.models.is_empty() && empty.sessions.most_expensive.is_empty());
    assert_eq!(empty.days.len(), 5);
    assert_eq!(empty.providers.len(), 3);
    assert_eq!(empty.rhythm.peak_hour, None);
    assert_eq!(empty.persona.title, "暂无记录");
    let json = serde_json::to_string(&empty).unwrap();
    assert!(!json.contains("NaN") && !json.contains("inf"));

    // no ledgers at all
    std::fs::remove_file(codex_ledger_path(&d.index)).unwrap();
    std::fs::remove_file(agy_ledger_path(&d.index)).unwrap();
    let report = d.report();
    assert_eq!(report.meta.missing, ["codex_ledger", "agy_ledger"]);
    assert_eq!((report.providers[1].calls, report.providers[2].calls), (0, 0));
    assert!(report.providers[0].calls > 0);
    assert!(!codex_ledger_path(&d.index).exists(), "a report creates nothing");

    // no index: usage from the ledgers, titles from them
    std::fs::remove_file(&d.index).unwrap();
    let report = d.report();
    assert!(report.meta.missing.contains(&"index".to_string()));
    assert_eq!(report.sessions.most_expensive[0].title, "ledger title");
    assert_eq!(report.craft.tool_uses, 0);
    assert!(!d.index.exists());
}

#[test]
fn missing_index_columns_and_tables_count_as_nothing() {
    let d = sample();
    let db = d.index_db();
    db.execute_batch("ALTER TABLE sessions DROP COLUMN lines_added; DROP TABLE cache_breaks; DROP TABLE messages_fts; DROP TABLE messages;").unwrap();
    drop(db);
    let report = d.report();
    assert_eq!(report.craft.lines_added, 0);
    assert_eq!(report.craft.lines_removed, 20);
    assert_eq!(report.cache_anatomy.rebuild_count, 0);
    assert_eq!(report.cache_anatomy.keep_warm.calls, 0);
    assert_eq!(report.sessions.most_expensive[0].title, "Alpha one");
}

#[test]
fn building_a_report_is_read_only_and_repeatable() {
    let d = sample();
    let before = d.files();
    let first = d.report();
    let second = d.report();
    assert_eq!(first, second);
    assert_eq!(d.files(), before, "no database was written");
    // the date option names the week that holds it
    let by_date = WeeklyReportOptions { date: NaiveDate::from_ymd_opt(2026, 12, 3), now_ms: at(12, 20, 12, 0), ..Default::default() };
    assert_eq!(build_weekly_report_in(&d.index, &by_date, &tz()).unwrap(), first);
    // without either, the week of the current usage day: Monday 03:00 is still the week before
    let current = WeeklyReportOptions { now_ms: at(12, 7, 3, 0), ..Default::default() };
    assert_eq!(build_weekly_report_in(&d.index, &current, &tz()).unwrap().meta.iso_week, WEEK);
    let bad = WeeklyReportOptions { week: Some("2026-W99".into()), now_ms: 0, ..Default::default() };
    assert!(build_weekly_report_in(&d.index, &bad, &tz()).is_err());
}

#[test]
fn redaction_options_reach_the_built_report() {
    let d = sample();
    let opts = WeeklyReportOptions { week: Some(WEEK.into()), now_ms: at(12, 20, 12, 0), redact: true, hide_cost: true, ..Default::default() };
    let report = build_weekly_report_in(&d.index, &opts, &tz()).unwrap();
    let json = serde_json::to_string(&report).unwrap();
    for leaked in ["alpha", "beta", "gamma", "Alpha one", "Uncached\"", "Codex indexed", "Agy indexed", "/w/"] {
        assert!(!json.contains(leaked), "{leaked}");
    }
    assert!(!json.contains('$'));
    assert_eq!(report.projects[0].name, "Project A");
    assert_eq!(report.overview.total_cost, None);
    assert!(report.overview.total_tokens > 0);
    assert!(report.projects[0].share.unwrap() > 0.0);
}

const UNPRICED: &str = "claude-unreleased-9";

#[test]
fn a_week_without_any_price_has_no_amounts_and_the_summary_shows_no_zero_dollars() {
    let d = Data::new();
    d.claude_session("a", Some(ALPHA), "t");
    d.claude_call("a", "", at(12, 1, 10, 0), UNPRICED, [1_000, 0, 5_000, 1_000]);
    d.index_session("a", ALPHA, "t", (1, 1, 0), None);
    d.cache_break("a", at(12, 1, 10, 0), "idle", None, 10, 10);
    d.message("a", at(12, 1, 10, 0) - 1_000, "[asm keep-warm]");
    let report = d.report();
    let o = &report.overview;
    assert_eq!((o.unpriced_calls, o.total_tokens), (1, 7_000));
    assert_eq!((o.total_cost, o.total_saved, o.top3_projects_share), (None, None, None));
    // no call at all is a known zero
    assert_eq!((o.prev_same_cost, o.prev_full_cost), (Some(0.0), Some(0.0)));
    let claude = &report.providers[0];
    assert_eq!((claude.cost, claude.saved, claude.cost_share), (None, None, None));
    assert_eq!((report.providers[1].cost, report.providers[1].cost_share), (Some(0.0), Some(0.0)));
    let day = &report.days[1];
    assert_eq!((day.cost, day.claude, day.codex, day.cost_share, day.claude_share), (None, None, Some(0.0), None, None));
    assert_eq!(report.days[0].cost, Some(0.0));
    let project = &report.projects[0];
    assert_eq!((project.cost, project.claude, project.codex, project.share), (None, None, Some(0.0), None));
    assert_eq!((report.models[0].cost, report.models[0].cost_share), (None, None));
    let session = &report.sessions.longest_span[0];
    assert_eq!((session.cost, session.uncached_cost, session.saved, session.uncached_share), (None, None, None, None));
    assert!(report.sessions.most_expensive.is_empty() && report.project_model_legend.is_empty());
    let a = &report.cache_anatomy;
    assert_eq!((a.rebuild_count, a.rebuild_cost, a.causes[0].cost, a.causes[0].cost_share), (1, None, None, None));
    assert_eq!((a.keep_warm.calls, a.keep_warm.cost_usd, a.keep_warm.saved_usd, a.keep_warm.idle_bleed_cost), (1, None, None, None));
    let bleeder = &report.sessions.top_rebuild_bleeders[0];
    assert_eq!((bleeder.rebuild_cost, bleeder.session_cost), (None, None));
    let r = &report.rhythm;
    assert_eq!((r.peak_cost, r.morning_peak_cost, r.hours[10].cost, r.hours[10].cost_share), (None, None, None, None));
    assert_eq!(r.hours[11].cost, Some(0.0));
    assert_eq!((r.evening_peak_cost, r.late_night_cost), (Some(0.0), Some(0.0)));
    assert_eq!(report.persona.top_provider, None);
    let markdown = &report.persona.summary_markdown;
    assert!(!markdown.contains('$') && !markdown.contains("(0.0%") && !markdown.contains(", 0.0%"), "{markdown}");
    // nothing here is "priced in part": there is no amount to mark
    let json = serde_json::to_value(&report).unwrap();
    assert!(partial_marks(&json).is_empty(), "{:?}", partial_marks(&json));
}

/// Every `partial_amounts` entry of a report, as `path.field`.
fn partial_marks(value: &serde_json::Value) -> Vec<String> {
    fn walk(value: &serde_json::Value, path: &str, out: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, child) in map {
                    match key.as_str() {
                        "partial_amounts" => {
                            for field in child.as_array().unwrap() {
                                let field = field.as_str().unwrap();
                                // in these fixtures what is marked is a positive amount of the same object
                                assert!(map[field].as_f64().is_some_and(|v| v > 0.0), "{path}.{field}: {}", map[field]);
                                out.push(format!("{path}.{field}"));
                            }
                        }
                        _ => walk(child, &format!("{path}.{key}"), out),
                    }
                }
            }
            serde_json::Value::Array(items) => items.iter().enumerate().for_each(|(i, v)| walk(v, &format!("{path}[{i}]"), out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(value, "", &mut out);
    out.sort();
    out
}

#[test]
fn amounts_that_leave_calls_out_are_marked_as_partial() {
    let d = Data::new();
    d.claude_session("a", Some(ALPHA), "mixed");
    d.claude_session("b", Some(BETA), "priced");
    d.claude_call("a", "", at(12, 1, 10, 0), OPUS, [10_000, 0, 5_000, 1_000]);
    d.claude_call("a", "", at(12, 1, 10, 1), UNPRICED, [10_000, 0, 5_000, 1_000]);
    d.claude_call("b", "", at(12, 2, 15, 0), OPUS, [1_000, 0, 0, 100]);
    d.claude_call("b", "", at(11, 24, 15, 0), OPUS, [1_000, 0, 0, 100]);
    d.index_session("a", ALPHA, "mixed", (0, 0, 0), None);
    d.cache_break("a", at(12, 1, 10, 0), "idle", Some(1.0), 10, 10);
    d.cache_break("a", at(12, 1, 10, 1), "idle", None, 10, 10);
    d.cache_break("a", at(12, 1, 10, 1), "compaction", None, 10, 10);
    let report = d.report();
    let marks = partial_marks(&serde_json::to_value(&report).unwrap());
    let has = |m: &str| marks.contains(&m.to_string());
    for mark in [
        ".overview.total_cost",
        ".overview.total_saved",
        ".providers[0].cost",
        ".providers[0].saved",
        ".days[1].cost",
        ".days[1].claude",
        ".projects[0].cost",
        ".projects[0].claude",
        ".sessions.most_expensive[0].cost",
        ".sessions.most_expensive[0].uncached_cost",
        ".cache_anatomy.rebuild_cost",
        ".cache_anatomy.causes[0].cost",
        ".cache_anatomy.keep_warm.idle_bleed_cost",
        ".sessions.top_rebuild_bleeders[0].rebuild_cost",
        ".sessions.top_rebuild_bleeders[0].session_cost",
        ".rhythm.hours[10].cost",
        ".rhythm.peak_cost",
        ".rhythm.morning_peak_cost",
    ] {
        assert!(has(mark), "{mark} not in {marks:#?}");
    }
    // groups of priced calls only are not marked
    for mark in [".days[2].cost", ".projects[1].cost", ".models[0].cost", ".sessions.most_expensive[1].cost", ".rhythm.hours[15].cost"] {
        assert!(!has(mark), "{mark}");
    }
    // the unpriced model and cause are unknown, not zero
    let unpriced = report.models.iter().find(|m| m.model_key == "claude-unreleased-9").unwrap();
    assert_eq!((unpriced.cost, unpriced.cost_share), (None, None));
    let compaction = report.cache_anatomy.causes.iter().find(|c| c.cause == "compaction").unwrap();
    assert_eq!(compaction.cost, None);
    // no change against or of a subtotal, as the Usage view
    assert!(report.overview.prev_same_cost.unwrap() > 0.0);
    assert_eq!(report.overview.wow_cost_pct, None);
    assert!(report.overview.wow_calls_pct.is_some());
    let markdown = &report.persona.summary_markdown;
    let total = report.overview.total_cost.unwrap();
    assert!(markdown.contains(&format!("${total:.2}* · ")), "{markdown}");
    assert!(markdown.contains("**最贵会话**: mixed ($") && markdown.contains("*)"), "{markdown}");

    // hidden amounts leave nothing to mark
    let opts = WeeklyReportOptions { week: Some(WEEK.into()), now_ms: at(12, 20, 12, 0), hide_cost: true, ..Default::default() };
    let hidden = build_weekly_report_in(&d.index, &opts, &tz()).unwrap();
    assert!(partial_marks(&serde_json::to_value(&hidden).unwrap()).is_empty());
    assert!(hidden.hide_cost && !hidden.persona.summary_markdown.contains('*') || !hidden.persona.summary_markdown.contains('$'));
}

#[test]
fn a_codex_call_priced_in_part_leaves_its_unknown_amounts_unknown() {
    let d = Data::new();
    d.codex_thread("t", "t", ALPHA, "split missing");
    d.codex_call("t", at(12, 1, 10, 0), "gpt-6.2-sol", 100_000, 90_000, 2_000);
    let db = Connection::open(codex_ledger_path(&d.index)).unwrap();
    db.execute("UPDATE responses SET cached = NULL, cache_write = NULL", []).unwrap();
    drop(db);
    let report = d.report();
    assert_eq!(report.overview.partial_calls, 1);
    // the output is priced, the input is not
    assert!(report.overview.total_cost.unwrap() > 0.0);
    let session = &report.sessions.most_expensive[0];
    assert_eq!((session.uncached_cost, session.saved), (None, None));
    let marks = partial_marks(&serde_json::to_value(&report).unwrap());
    assert!(marks.contains(&".overview.total_cost".to_string()), "{marks:?}");
}

#[test]
fn rankings_compare_the_values_before_rounding() {
    let d = Data::new();
    for id in ["hit-low", "hit-high", "span-long", "span-short"] {
        d.claude_session(id, Some(ALPHA), id);
    }
    // both show 50.0%: the lower one is cheaper
    for i in 0..15 {
        d.claude_call("hit-low", "", at(12, 1, 10, i), OPUS, [40_001, 0, 39_999, 0]);
    }
    for i in 0..20 {
        d.claude_call("hit-high", "", at(12, 2, 10, i), OPUS, [39_999, 0, 40_001, 0]);
    }
    // both spans show 1.0h: the longer one is cheaper
    d.claude_call("span-long", "", at(12, 3, 10, 0), OPUS, [10, 0, 0, 10]);
    d.claude_call("span-long", "", at(12, 3, 11, 2), OPUS, [10, 0, 0, 10]);
    d.claude_call("span-short", "", at(12, 3, 14, 0), OPUS, [9_000, 0, 0, 10]);
    d.claude_call("span-short", "", at(12, 3, 15, 0), OPUS, [9_000, 0, 0, 10]);
    let report = d.report();
    let ids = |list: &[agent_session_core::report::SessionRecord]| list.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&report.sessions.lowest_hit_rate), ["hit-low", "hit-high"]);
    let longest = ids(&report.sessions.longest_span);
    let place = |ids: &[String], id: &str| ids.iter().position(|i| i == id).unwrap();
    assert!(place(&longest, "span-long") < place(&longest, "span-short"), "{longest:?}");

    let d = Data::new();
    for id in ["uncached-more", "uncached-less", "active-more", "active-less"] {
        d.claude_session(id, Some(ALPHA), id);
    }
    // $0.2004 and $0.2000 of uncached input both show $0.20
    d.claude_call("uncached-more", "", at(12, 1, 10, 0), OPUS, [50_100, 0, 0, 0]);
    d.claude_call("uncached-less", "", at(12, 1, 11, 0), OPUS, [50_000, 0, 0, 9_000]);
    // 5m20s and 5m10s of work both show 5 minutes
    d.claude_call("active-more", "", at(12, 2, 10, 0), OPUS, [1, 0, 0, 1]);
    d.claude_call("active-more", "", at(12, 2, 10, 0) + 290_000, OPUS, [1, 0, 0, 1]);
    d.claude_call("active-less", "", at(12, 2, 12, 0), OPUS, [500, 0, 0, 1]);
    d.claude_call("active-less", "", at(12, 2, 12, 0) + 280_000, OPUS, [500, 0, 0, 1]);
    let report = d.report();
    assert_eq!(report.sessions.highest_non_cache[0].id, "uncached-more");
    assert_eq!(report.sessions.deepest_grind[0].id, "active-more");
}

#[test]
fn a_week_that_has_not_started_is_refused() {
    let d = sample();
    let build = |opts: WeeklyReportOptions| build_weekly_report_in(&d.index, &opts, &tz());
    let week = |week: &str, now: i64| build(WeeklyReportOptions { week: Some(week.into()), now_ms: now, ..Default::default() });
    let error = week("2026-W50", at(12, 7, 3, 59)).unwrap_err().to_string();
    assert!(error.contains("2026-W50") && error.contains("not started"), "{error}");
    assert!(week("2026-W50", at(12, 7, 4, 0)).is_ok());
    assert!(week("9999-W52", at(12, 7, 4, 0)).is_err());
    let by_date = WeeklyReportOptions { date: NaiveDate::from_ymd_opt(2026, 12, 14), now_ms: at(12, 7, 4, 0), ..Default::default() };
    assert!(build(by_date).is_err());
}

#[test]
fn a_keep_warm_answer_after_the_week_ends_is_still_its_answer() {
    let d = Data::new();
    d.claude_session("a", Some(ALPHA), "t");
    d.index_session("a", ALPHA, "t", (0, 0, 0), None);
    d.message("a", at(12, 7, 3, 59), "[asm keep-warm]");
    d.claude_call("a", "", at(12, 7, 4, 0) + 30_000, OPUS, [100, 0, 50_000, 10]);
    let report = d.report();
    assert_eq!(report.cache_anatomy.keep_warm.calls, 1);
    // the answer itself belongs to the next week
    assert_eq!(report.overview.total_calls, 0);
}

#[test]
fn rebuild_bleeders_keep_their_project_without_the_claude_ledger() {
    let d = sample();
    d.cache_break("c1", at(11, 30, 10, 5), "idle", Some(1.0), 1, 1);
    std::fs::remove_file(ledger_path(&d.index)).unwrap();
    let report = d.report();
    let bleeder = &report.sessions.top_rebuild_bleeders[0];
    assert_eq!(bleeder.project, "alpha");
    // nothing is known of what the session cost
    assert_eq!(bleeder.session_cost, None);
    let opts = WeeklyReportOptions { week: Some(WEEK.into()), now_ms: at(12, 20, 12, 0), redact: true, ..Default::default() };
    let redacted = build_weekly_report_in(&d.index, &opts, &tz()).unwrap();
    let label = &redacted.sessions.top_rebuild_bleeders[0].project;
    assert!(label.starts_with("Project ") && label.len() > "Project ".len(), "{label}");
}

#[test]
fn same_named_directories_are_told_apart() {
    let d = Data::new();
    d.claude_session("a", Some("/home/x/api"), "t");
    d.claude_session("b", Some("/srv/y/api"), "u");
    d.claude_call("a", "", at(12, 1, 10, 0), OPUS, [2_000, 0, 0, 1_000]);
    d.claude_call("b", "", at(12, 1, 11, 0), OPUS, [1_000, 0, 0, 100]);
    let report = d.report();
    let names: Vec<&str> = report.projects.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["x/api", "y/api"]);
}
