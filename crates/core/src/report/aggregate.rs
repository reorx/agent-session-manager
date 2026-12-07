//! The eight pages' numbers from the loaded calls and index facts. Rankings use unrounded
//! amounts; what is shown is rounded here, and amounts that must add up (days, hours,
//! providers, rebuild causes) are rounded together so that they do.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use chrono::{Datelike, NaiveDate, TimeZone, Timelike};

use super::load::{Call, Loaded, SessionMeta};
use super::time::{self, Concurrency};
use super::types::*;
use super::keep_warm;
use crate::model::Provider;
use crate::usage::{DAY_START_HOUR, Span, day_start_ms, usage_day};

const PROVIDERS: [Provider; 3] = [Provider::Claude, Provider::Codex, Provider::Agy];
const PROJECTS_SHOWN: usize = 8;
const MODELS_SHOWN: usize = 8;
const LIST_LEN: usize = 5;
/// A model under this share of the week's cost is part of `其他`.
const NAMED_MIN_SHARE: f64 = 3.0;
const NAMED_MAX: usize = 6;
/// The low-hit list wants a session at least this big.
const LOW_HIT_CALLS: u64 = 15;
const LOW_HIT_USD: f64 = 2.0;
const TITLE_CHARS: usize = 80;
const TOKENS_PER_NOVEL: f64 = 250_000.0;
const TOKENS_PER_CODE_LINE: f64 = 30.0;
const UNKNOWN_PROJECT: &str = "Unknown";
const OTHER: &str = "其他";
const OTHER_COLOR: &str = "#E3E3E6";

fn slot(provider: Provider) -> usize {
    match provider {
        Provider::Claude => 0,
        Provider::Codex => 1,
        Provider::Agy => 2,
    }
}

fn key(provider: Provider) -> &'static str {
    ["claude", "codex", "agy"][slot(provider)]
}

fn name(provider: Provider) -> &'static str {
    ["Claude Code", "Codex", "Antigravity"][slot(provider)]
}

/// Shades of each provider's colour, its models taking them in order of cost.
fn shades(provider: Provider) -> [&'static str; NAMED_MAX] {
    match provider {
        Provider::Claude => ["#2340D8", "#8EA0EE", "#C7CFF5", "#5A6FE0", "#B0BAF0", "#DDE2FA"],
        Provider::Codex => ["#141414", "#77777D", "#B4B4BB", "#47474C", "#9B9BA1", "#CDCDD1"],
        Provider::Agy => ["#F0A23B", "#F7CC8A", "#C77F1D", "#FBE3BC", "#E7B368", "#9A6214"],
    }
}

fn cents(amount: f64) -> f64 {
    (amount * 100.0).round() / 100.0
}

fn money(amount: f64) -> Usd {
    Some(cents(amount) + 0.0)
}

fn round1(n: f64) -> f64 {
    (n * 10.0).round() / 10.0 + 0.0
}

/// `part` of `whole` in percent, 0 of nothing.
fn pct(part: f64, whole: f64) -> f64 {
    if whole > 0.0 { round1(part / whole * 100.0) } else { 0.0 }
}

fn hours(ms: i64) -> f64 {
    round1(ms as f64 / 3_600_000.0)
}

/// `values` in cents, adding up to their sum in cents (largest remainders get the extra cent).
fn apportion(values: &[f64]) -> Vec<f64> {
    let total = (values.iter().sum::<f64>() * 100.0).round() as i64;
    let mut parts: Vec<i64> = values.iter().map(|v| (v * 100.0).floor() as i64).collect();
    let mut order: Vec<usize> = (0..values.len()).collect();
    let fraction = |i: usize| values[i] * 100.0 - (values[i] * 100.0).floor();
    order.sort_by(|&a, &b| fraction(b).total_cmp(&fraction(a)).then(a.cmp(&b)));
    let left = total - parts.iter().sum::<i64>();
    for &i in order.iter().cycle().take(left.max(0) as usize) {
        parts[i] += 1;
    }
    parts.into_iter().map(|c| c as f64 / 100.0 + 0.0).collect()
}

/// Sums over a set of calls.
#[derive(Clone, Debug, Default)]
struct Sum {
    calls: u64,
    usd: f64,
    unpriced: u64,
    partial: u64,
    saved: f64,
    uncached_usd: f64,
    input: u64,
    cache_write: u64,
    cache_read: u64,
    output: u64,
    split_read: u64,
    split_input: u64,
}

impl Sum {
    fn add(&mut self, c: &Call) {
        self.calls += 1;
        self.usd += c.usd.unwrap_or(0.0);
        self.unpriced += u64::from(c.usd.is_none());
        self.partial += u64::from(c.partial);
        self.saved += c.saved_usd;
        self.uncached_usd += c.uncached_usd;
        self.input += c.input;
        self.cache_write += c.cache_write;
        self.cache_read += c.cache_read;
        self.output += c.output;
        if c.split {
            self.split_read += c.cache_read;
            self.split_input += c.input + c.cache_write + c.cache_read;
        }
    }

    fn of<'a>(calls: impl IntoIterator<Item = &'a Call>) -> Sum {
        let mut sum = Sum::default();
        calls.into_iter().for_each(|c| sum.add(c));
        sum
    }

    fn tokens(&self) -> u64 {
        self.input + self.cache_write + self.cache_read + self.output
    }

    fn hit_rate(&self) -> Option<f64> {
        (self.split_input > 0).then(|| pct(self.split_read as f64, self.split_input as f64))
    }
}

type SessionKey = (usize, String);

#[derive(Default)]
struct Session {
    sum: Sum,
    times: Vec<i64>,
    /// `label → (cost, calls)`.
    models: BTreeMap<String, (f64, u64)>,
    project: String,
}

impl Session {
    fn span_ms(&self) -> i64 {
        let min = self.times.iter().min().copied().unwrap_or(0);
        let max = self.times.iter().max().copied().unwrap_or(0);
        max - min
    }

    fn main_model(&self) -> Option<String> {
        let best = self.models.iter().max_by(|a, b| a.1.0.total_cmp(&b.1.0).then(a.1.1.cmp(&b.1.1)).then(b.0.cmp(a.0)));
        best.map(|(label, _)| label.clone())
    }
}

#[derive(Default)]
struct Project {
    sum: Sum,
    sessions: BTreeSet<SessionKey>,
    by_provider: [f64; 3],
    by_model: BTreeMap<String, f64>,
}

/// The week being reported.
pub(crate) struct Window<T: TimeZone> {
    pub monday: NaiveDate,
    pub now_ms: i64,
    pub tz: T,
    pub week: Span,
    /// What of the week has happened.
    pub elapsed: Span,
    pub previous_same: Span,
    pub previous_full: Span,
}

fn within(span: Span, ts: i64) -> bool {
    span.from_ms <= ts && ts < span.until_ms
}

/// `周一` … `周日`.
fn weekday(date: NaiveDate) -> String {
    ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][date.weekday().num_days_from_monday() as usize].to_string()
}

fn local<T: TimeZone>(ts: i64, tz: &T) -> chrono::NaiveDateTime {
    tz.timestamp_millis_opt(ts).single().map(|t| t.naive_local()).unwrap_or_default()
}

fn month_day_time<T: TimeZone>(ts: i64, tz: &T) -> String {
    local(ts, tz).format("%m/%d %H:%M").to_string()
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// One line, at most `TITLE_CHARS` characters.
fn one_line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let line = words.join(" ");
    match line.char_indices().nth(TITLE_CHARS) {
        Some((cut, _)) => format!("{}…", line[..cut].trim_end()),
        None => line,
    }
}

/// The title, else the first prompt, else the short id.
fn title_of(meta: Option<&SessionMeta>, id: &str) -> String {
    meta.and_then(|m| [&m.title, &m.first_prompt].into_iter().flatten().map(|t| one_line(t)).find(|t| !t.is_empty()))
        .unwrap_or_else(|| short_id(id))
}

/// The project a session counts under: its real path, empty when unknown.
fn project_path(meta: Option<&SessionMeta>) -> String {
    meta.and_then(|m| m.project_path.as_deref()).map(|p| p.trim_end_matches('/').to_string()).unwrap_or_default()
}

/// Each path's name: its last directory, with as many parents as it takes to tell apart the
/// paths that would be called the same.
fn project_names(paths: &BTreeSet<String>) -> HashMap<String, String> {
    let parts: Vec<(&String, Vec<&str>)> = paths
        .iter()
        .map(|p| (p, Path::new(p).iter().filter_map(|c| c.to_str()).filter(|c| *c != "/").collect()))
        .collect();
    let mut depth: Vec<usize> = vec![1; parts.len()];
    let name_at = |i: usize, depth: usize| -> String {
        let components = &parts[i].1;
        if components.is_empty() {
            return UNKNOWN_PROJECT.to_string();
        }
        components[components.len().saturating_sub(depth)..].join("/")
    };
    loop {
        let mut seen: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, &d) in depth.iter().enumerate() {
            seen.entry(name_at(i, d)).or_default().push(i);
        }
        let mut grown = false;
        for clash in seen.values().filter(|v| v.len() > 1) {
            for &i in clash {
                if depth[i] < parts[i].1.len() {
                    depth[i] += 1;
                    grown = true;
                }
            }
        }
        if !grown {
            break;
        }
    }
    parts.iter().enumerate().map(|(i, (path, _))| ((*path).clone(), name_at(i, depth[i]))).collect()
}

/// Everything but the persona, which reads the result.
pub(crate) fn aggregate<T: TimeZone>(loaded: &Loaded, window: &Window<T>) -> WeeklyReport {
    let tz = &window.tz;
    let calls: Vec<&Call> = loaded.calls.iter().filter(|c| within(window.elapsed, c.ts)).collect();
    let total = Sum::of(calls.iter().copied());

    let mut sessions: BTreeMap<SessionKey, Session> = BTreeMap::new();
    for c in &calls {
        let entry = sessions.entry((slot(c.provider), c.owner.clone())).or_insert_with(|| Session {
            project: project_path(loaded.meta.get(&(c.provider, c.owner.clone()))),
            ..Default::default()
        });
        entry.sum.add(c);
        entry.times.push(c.ts);
        let model = entry.models.entry(c.label.clone()).or_default();
        model.0 += c.usd.unwrap_or(0.0);
        model.1 += 1;
    }

    let mut projects: BTreeMap<String, Project> = BTreeMap::new();
    for c in &calls {
        let session = (slot(c.provider), c.owner.clone());
        let project = projects.entry(sessions[&session].project.clone()).or_default();
        project.sum.add(c);
        let usd = c.usd.unwrap_or(0.0);
        project.by_provider[slot(c.provider)] += usd;
        *project.by_model.entry(c.label.clone()).or_default() += usd;
        project.sessions.insert(session);
    }
    let names = project_names(&projects.keys().cloned().collect());
    let mut ranked_projects: Vec<(&String, &Project)> = projects.iter().collect();
    ranked_projects.sort_by(|a, b| b.1.sum.usd.total_cmp(&a.1.sum.usd).then(b.1.sum.calls.cmp(&a.1.sum.calls)).then(a.0.cmp(b.0)));

    let legend = Legend::of(&calls, total.usd);
    let time_and_leverage = time_and_leverage(&calls, &sessions, tz);
    let providers = providers(&calls, &sessions, &total);

    let records: Vec<(usize, SessionRecord, f64)> = sessions
        .iter()
        .map(|((provider, id), s)| {
            let provider = PROVIDERS[*provider];
            let record = session_record(loaded, provider, id, s, &names, tz);
            (slot(provider), record, s.sum.usd)
        })
        .collect();

    let cache_anatomy = cache_anatomy(loaded);
    let bleeders = bleeders(loaded, &sessions, &names);

    let report_projects: Vec<ProjectStats> = ranked_projects
        .iter()
        .take(PROJECTS_SHOWN)
        .map(|(path, p)| ProjectStats {
            name: names[*path].clone(),
            cost: money(p.sum.usd),
            share: pct(p.sum.usd, total.usd),
            calls: p.sum.calls,
            sessions: p.sessions.len() as u64,
            tokens: p.sum.tokens(),
            claude: money(p.by_provider[0]),
            codex: money(p.by_provider[1]),
            agy: money(p.by_provider[2]),
            model_segments: legend.segments(p),
        })
        .collect();

    let (same, full) = (
        Sum::of(loaded.calls.iter().filter(|c| within(window.previous_same, c.ts))),
        Sum::of(loaded.calls.iter().filter(|c| within(window.previous_full, c.ts))),
    );
    let change = |now: f64, before: f64| (before > 0.0).then(|| round1((now - before) / before * 100.0));
    let top3: f64 = ranked_projects.iter().take(3).map(|(_, p)| p.sum.usd).sum();

    let overview = Overview {
        total_cost: money(total.usd),
        total_saved: money(total.saved),
        total_tokens: total.tokens(),
        input_tokens: total.input,
        cache_write_tokens: total.cache_write,
        cache_read_tokens: total.cache_read,
        output_tokens: total.output,
        total_calls: total.calls,
        total_sessions: sessions.len() as u64,
        total_projects: projects.len() as u64,
        active_providers_count: providers.iter().filter(|p| p.calls > 0).count() as u32,
        hit_rate: total.hit_rate(),
        prev_same_cost: money(same.usd),
        prev_full_cost: money(full.usd),
        wow_cost_pct: change(total.usd, same.usd),
        wow_calls_pct: change(total.calls as f64, same.calls as f64),
        wow_tokens_pct: change(total.tokens() as f64, same.tokens() as f64),
        top3_projects_share: (total.usd > 0.0).then(|| pct(top3, total.usd)),
        unpriced_calls: total.unpriced,
        partial_calls: total.partial,
    };

    let last_used = calls.iter().map(|c| usage_day(c.ts, tz)).max();
    WeeklyReport {
        schema_version: SCHEMA_VERSION,
        meta: meta(window, last_used, loaded),
        overview,
        time_and_leverage,
        providers,
        days: days(&calls, window, last_used, total.usd),
        projects: report_projects,
        project_model_legend: legend.entries.clone(),
        other_models: legend.other_models.clone(),
        models: models(&calls, &total),
        sessions: session_lists(records, bleeders),
        cache_anatomy,
        rhythm: rhythm(&calls, loaded, &sessions, &names, total.usd, tz),
        craft: craft(loaded, &sessions, &total),
        persona: Persona::default(),
        redacted: false,
        hide_cost: false,
        project_order: ranked_projects.iter().map(|(path, _)| names[*path].clone()).collect(),
    }
}

fn meta<T: TimeZone>(window: &Window<T>, last_used: Option<NaiveDate>, loaded: &Loaded) -> Meta {
    let start = window.monday;
    let end = time::period_end(start, window.now_ms, last_used, &window.tz);
    let end_label = if end.year() == start.year() { end.format("%m.%d") } else { end.format("%Y.%m.%d") };
    Meta {
        iso_week: time::iso_week_label(start),
        week_start: start.to_string(),
        week_end: end.to_string(),
        period_label: format!("{} – {end_label}", start.format("%Y.%m.%d")),
        generated_at: local(window.now_ms, &window.tz).format("%Y-%m-%d %H:%M").to_string(),
        day_start_hour: DAY_START_HOUR,
        week_complete: window.now_ms >= window.week.until_ms,
        missing: loaded.missing.clone(),
    }
}

fn time_and_leverage<T: TimeZone>(calls: &[&Call], sessions: &BTreeMap<SessionKey, Session>, tz: &T) -> TimeAndLeverage {
    let wall = time::active_ms(&calls.iter().map(|c| c.ts).collect::<Vec<_>>());
    let agent: i64 = sessions.values().map(|s| time::active_ms(&s.times)).sum();
    let concurrency: Concurrency = time::concurrency(calls.iter().map(|c| (c.ts, (slot(c.provider), c.owner.as_str()))));
    // the first provider listed wins a tie; one without calls never does
    let longest = |ms: &dyn Fn(usize) -> i64| {
        let mut best: Option<(i64, usize)> = None;
        for i in 0..PROVIDERS.len() {
            if sessions.keys().any(|k| k.0 == i) && best.is_none_or(|(b, _)| ms(i) > b) {
                best = Some((ms(i), i));
            }
        }
        best.map(|(_, i)| name(PROVIDERS[i]).to_string())
    };
    let provider_wall = |i: usize| time::active_ms(&calls.iter().filter(|c| slot(c.provider) == i).map(|c| c.ts).collect::<Vec<_>>());
    let provider_agent = |i: usize| sessions.iter().filter(|(k, _)| k.0 == i).map(|(_, s)| time::active_ms(&s.times)).sum();
    TimeAndLeverage {
        human_wall_hours: hours(wall),
        total_agent_hours: hours(agent),
        leverage: if wall > 0 { (agent as f64 / wall as f64 * 100.0).round() / 100.0 } else { 0.0 },
        peak_concurrency: concurrency.peak,
        peak_concurrency_at: concurrency.peak_at_ms.map(|ts| month_day_time(ts, tz)),
        peak_concurrency_weekday: concurrency.peak_at_ms.map(|ts| weekday(local(ts, tz).date())),
        multi_session_pct: concurrency.multi_pct().map(round1),
        wall_longest_provider: longest(&provider_wall),
        agent_hours_longest_provider: longest(&provider_agent),
    }
}

fn providers(calls: &[&Call], sessions: &BTreeMap<SessionKey, Session>, total: &Sum) -> Vec<ProviderStats> {
    let sums: Vec<Sum> = PROVIDERS.iter().map(|&p| Sum::of(calls.iter().copied().filter(|c| c.provider == p))).collect();
    let costs = apportion(&sums.iter().map(|s| s.usd).collect::<Vec<_>>());
    PROVIDERS
        .iter()
        .zip(sums)
        .zip(costs)
        .map(|((&provider, sum), cost)| {
            let own: Vec<&Session> = sessions.iter().filter(|(k, _)| k.0 == slot(provider)).map(|(_, s)| s).collect();
            let times: Vec<i64> = calls.iter().filter(|c| c.provider == provider).map(|c| c.ts).collect();
            ProviderStats {
                key: key(provider).into(),
                name: name(provider).into(),
                cost: Some(cost),
                cost_share: pct(sum.usd, total.usd),
                calls: sum.calls,
                calls_share: pct(sum.calls as f64, total.calls as f64),
                sessions: own.len() as u64,
                sessions_share: pct(own.len() as f64, sessions.len() as f64),
                wall_hours: hours(time::active_ms(&times)),
                agent_hours: hours(own.iter().map(|s| time::active_ms(&s.times)).sum()),
                hit_rate: sum.hit_rate(),
                saved: money(sum.saved),
                tokens: sum.tokens(),
                output_tokens: sum.output,
            }
        })
        .collect()
}

fn days<T: TimeZone>(calls: &[&Call], window: &Window<T>, last_used: Option<NaiveDate>, total: f64) -> Vec<DayStats> {
    let dates = time::trend_days(window.monday, last_used);
    let mut usd = vec![[0.0f64; 3]; dates.len()];
    let mut count = vec![0u64; dates.len()];
    for c in calls {
        let day = (usage_day(c.ts, &window.tz) - window.monday).num_days();
        if let Some(i) = usize::try_from(day).ok().filter(|&i| i < dates.len()) {
            usd[i][slot(c.provider)] += c.usd.unwrap_or(0.0);
            count[i] += 1;
        }
    }
    let rounded = apportion(&usd.iter().flatten().copied().collect::<Vec<_>>());
    dates
        .iter()
        .enumerate()
        .map(|(i, &date)| {
            let part = &rounded[i * 3..i * 3 + 3];
            DayStats {
                date: date.to_string(),
                label: date.format("%m/%d").to_string(),
                weekday: weekday(date),
                cost: money(part.iter().sum()),
                claude: Some(part[0]),
                codex: Some(part[1]),
                agy: Some(part[2]),
                calls: count[i],
                cost_share: pct(usd[i].iter().sum(), total),
                claude_share: pct(usd[i][0], total),
                codex_share: pct(usd[i][1], total),
                agy_share: pct(usd[i][2], total),
                future: day_start_ms(date, &window.tz) > window.now_ms,
            }
        })
        .collect()
}

/// The model names the projects are split by: one per label, whichever provider ran it.
struct Legend {
    entries: Vec<LegendEntry>,
    other_models: Vec<String>,
}

impl Legend {
    fn of(calls: &[&Call], total: f64) -> Legend {
        let mut by_label: BTreeMap<&str, [f64; 3]> = BTreeMap::new();
        for c in calls {
            by_label.entry(&c.label).or_default()[slot(c.provider)] += c.usd.unwrap_or(0.0);
        }
        let mut ranked: Vec<(&str, f64, [f64; 3])> =
            by_label.into_iter().map(|(label, usd)| (label, usd.iter().sum(), usd)).filter(|(_, sum, _)| *sum > 0.0).collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
        let named = ranked.iter().take(NAMED_MAX).take_while(|(_, usd, _)| usd / total * 100.0 >= NAMED_MIN_SHARE).count();
        let mut used = [0usize; 3];
        let mut entries: Vec<LegendEntry> = ranked[..named]
            .iter()
            .map(|(label, usd, by_provider)| {
                let main = (1..3).fold(0, |best, i| if by_provider[i] > by_provider[best] { i } else { best });
                let color = shades(PROVIDERS[main])[used[main] % NAMED_MAX];
                used[main] += 1;
                LegendEntry { label: label.to_string(), color: color.into(), share: pct(*usd, total), provider: Some(key(PROVIDERS[main]).into()) }
            })
            .collect();
        let rest = &ranked[named..];
        if !rest.is_empty() {
            let usd: f64 = rest.iter().map(|r| r.1).sum();
            entries.push(LegendEntry { label: OTHER.into(), color: OTHER_COLOR.into(), share: pct(usd, total), provider: None });
        }
        Legend { entries, other_models: rest.iter().map(|r| r.0.to_string()).collect() }
    }

    /// A project's cost split by the legend's entries.
    fn segments(&self, project: &Project) -> Vec<Segment> {
        let named: BTreeSet<&str> = self.entries.iter().filter(|e| e.provider.is_some()).map(|e| e.label.as_str()).collect();
        self.entries
            .iter()
            .filter_map(|entry| {
                let usd: f64 = match entry.provider {
                    Some(_) => project.by_model.get(&entry.label).copied().unwrap_or(0.0),
                    None => project.by_model.iter().filter(|(label, _)| !named.contains(label.as_str())).map(|(_, usd)| usd).sum(),
                };
                (usd > 0.0).then(|| Segment { label: entry.label.clone(), color: entry.color.clone(), cost: money(usd), pct: pct(usd, project.sum.usd) })
            })
            .collect()
    }
}

fn models(calls: &[&Call], total: &Sum) -> Vec<ModelStats> {
    let mut by_model: BTreeMap<(usize, &str), (&str, Sum)> = BTreeMap::new();
    for c in calls {
        by_model.entry((slot(c.provider), &c.model_key)).or_insert_with(|| (&c.label, Sum::default())).1.add(c);
    }
    let mut ranked: Vec<_> = by_model.into_iter().collect();
    ranked.sort_by(|a, b| b.1.1.usd.total_cmp(&a.1.1.usd).then(b.1.1.calls.cmp(&a.1.1.calls)).then(a.0.cmp(&b.0)));
    ranked
        .into_iter()
        .take(MODELS_SHOWN)
        .map(|((provider, model_key), (label, sum))| ModelStats {
            provider: key(PROVIDERS[provider]).into(),
            provider_name: name(PROVIDERS[provider]).into(),
            model_key: model_key.into(),
            label: label.into(),
            cost: money(sum.usd),
            cost_share: pct(sum.usd, total.usd),
            calls: sum.calls,
            calls_share: pct(sum.calls as f64, total.calls as f64),
            tokens: sum.tokens(),
            output_tokens: sum.output,
        })
        .collect()
}

fn session_record<T: TimeZone>(
    loaded: &Loaded,
    provider: Provider,
    id: &str,
    session: &Session,
    names: &HashMap<String, String>,
    tz: &T,
) -> SessionRecord {
    let key_of = (provider, id.to_string());
    let index = loaded.index.get(&key_of);
    let sum = &session.sum;
    let lines = index.filter(|_| provider == Provider::Claude);
    SessionRecord {
        provider: key(provider).into(),
        provider_name: name(provider).into(),
        id: id.into(),
        short_id: short_id(id),
        project: project_name(names, &session.project),
        title: title_of(loaded.meta.get(&key_of), id),
        cost: money(sum.usd),
        uncached_cost: money(sum.uncached_usd),
        uncached_share: (sum.usd > 0.0).then(|| pct(sum.uncached_usd, sum.usd)),
        saved: money(sum.saved),
        calls: sum.calls,
        hit_rate: sum.hit_rate(),
        span_hours: hours(session.span_ms()),
        active_mins: (time::active_ms(&session.times) as f64 / 60_000.0).round() as u64,
        main_model: session.main_model(),
        // Codex's records do not count tool calls
        tools: index.filter(|_| provider != Provider::Codex).map(|i| i.tools),
        lines_added: lines.and_then(|i| i.lines_added),
        lines_removed: lines.and_then(|i| i.lines_removed),
        start_str: session.times.iter().min().map(|&ts| month_day_time(ts, tz)).unwrap_or_default(),
        end_str: session.times.iter().max().map(|&ts| month_day_time(ts, tz)).unwrap_or_default(),
    }
}

fn project_name(names: &HashMap<String, String>, path: &str) -> String {
    names.get(path).cloned().unwrap_or_else(|| UNKNOWN_PROJECT.into())
}

/// `records`: `(provider slot, record, unrounded cost)`.
fn session_lists(records: Vec<(usize, SessionRecord, f64)>, bleeders: Vec<RebuildSession>) -> SessionLists {
    use std::cmp::Ordering;
    let top = |keep: &dyn Fn(&(usize, SessionRecord, f64)) -> bool,
               order: &dyn Fn(&(usize, SessionRecord, f64), &(usize, SessionRecord, f64)) -> Ordering|
     -> Vec<SessionRecord> {
        let mut chosen: Vec<_> = records.iter().filter(|r| keep(r)).collect();
        chosen.sort_by(|a, b| order(a, b).then(a.0.cmp(&b.0)).then_with(|| a.1.id.cmp(&b.1.id)));
        chosen.into_iter().take(LIST_LEN).map(|r| r.1.clone()).collect()
    };
    let amount = |usd: Usd| usd.unwrap_or(0.0);
    SessionLists {
        most_expensive: top(&|r| r.2 > 0.0, &|a, b| b.2.total_cmp(&a.2)),
        longest_span: top(&|_| true, &|a, b| b.1.span_hours.total_cmp(&a.1.span_hours).then(b.2.total_cmp(&a.2))),
        deepest_grind: top(&|_| true, &|a, b| b.1.active_mins.cmp(&a.1.active_mins).then(b.2.total_cmp(&a.2))),
        lowest_hit_rate: top(
            &|r| r.1.calls >= LOW_HIT_CALLS && r.2 >= LOW_HIT_USD && r.1.hit_rate.is_some(),
            &|a, b| amount(a.1.hit_rate).total_cmp(&amount(b.1.hit_rate)).then(b.2.total_cmp(&a.2)),
        ),
        highest_non_cache: top(&|r| amount(r.1.uncached_cost) > 0.0, &|a, b| {
            amount(b.1.uncached_cost).total_cmp(&amount(a.1.uncached_cost)).then(b.2.total_cmp(&a.2))
        }),
        top_rebuild_bleeders: bleeders,
    }
}

fn cause_label(cause: &str) -> String {
    match cause {
        "compaction" => "上下文压缩",
        "idle" => "超时失温",
        "effort" => "切换推理强度",
        "model_switch" => "切换模型",
        "fast_mode" => "Fast 模式切换",
        "sign_in" => "重新登录",
        "request_settings" => "请求设置变化",
        "system_or_tools" => "系统提示或工具变化",
        "earlier_messages" => "早前消息变化",
        "request_unchanged" => "请求未变",
        "unknown" => "原因不明",
        other => other,
    }
    .to_string()
}

#[derive(Default)]
struct Rebuilds {
    count: u64,
    dropped: u64,
    written: u64,
    usd: f64,
    unpriced: u64,
}

impl Rebuilds {
    fn add(&mut self, r: &super::load::Rebuild) {
        self.count += 1;
        self.dropped += r.dropped;
        self.written += r.written;
        self.usd += r.cost_usd.unwrap_or(0.0);
        self.unpriced += u64::from(r.cost_usd.is_none());
    }
}

/// Rebuild sums by cause, the costliest first.
fn by_cause<'a>(rebuilds: impl Iterator<Item = &'a super::load::Rebuild>) -> Vec<(String, Rebuilds)> {
    let mut causes: BTreeMap<&str, Rebuilds> = BTreeMap::new();
    for r in rebuilds {
        causes.entry(&r.cause).or_default().add(r);
    }
    let mut ranked: Vec<(String, Rebuilds)> = causes.into_iter().map(|(c, r)| (c.to_string(), r)).collect();
    ranked.sort_by(|a, b| b.1.usd.total_cmp(&a.1.usd).then(b.1.count.cmp(&a.1.count)).then(a.0.cmp(&b.0)));
    ranked
}

fn cache_anatomy(loaded: &Loaded) -> CacheAnatomy {
    let causes = by_cause(loaded.rebuilds.iter());
    let costs = apportion(&causes.iter().map(|c| c.1.usd).collect::<Vec<_>>());
    let total: f64 = causes.iter().map(|c| c.1.usd).sum();
    let idle = causes.iter().position(|c| c.0 == "idle");
    let warm = keep_warm::find(&loaded.keep_warm, &loaded.main_thread);
    CacheAnatomy {
        rebuild_count: causes.iter().map(|c| c.1.count).sum(),
        rebuild_cost: money(total),
        rebuild_dropped: causes.iter().map(|c| c.1.dropped).sum(),
        unpriced_rebuilds: causes.iter().map(|c| c.1.unpriced).sum(),
        causes: causes
            .iter()
            .zip(&costs)
            .map(|((cause, r), &cost)| CauseStats {
                cause: cause.clone(),
                label: cause_label(cause),
                count: r.count,
                dropped: r.dropped,
                written: r.written,
                cost: Some(cost),
                cost_share: pct(r.usd, total),
            })
            .collect(),
        keep_warm: KeepWarm {
            calls: warm.calls,
            cost_usd: money(warm.cost),
            saved_usd: money(warm.saved),
            idle_bleed_count: idle.map_or(0, |i| causes[i].1.count),
            idle_bleed_cost: Some(idle.map_or(0.0, |i| costs[i])),
        },
    }
}

fn bleeders(loaded: &Loaded, sessions: &BTreeMap<SessionKey, Session>, names: &HashMap<String, String>) -> Vec<RebuildSession> {
    let claude = slot(Provider::Claude);
    let mut by_session: BTreeMap<&str, Rebuilds> = BTreeMap::new();
    for r in &loaded.rebuilds {
        by_session.entry(&r.session).or_default().add(r);
    }
    let mut ranked: Vec<(&str, Rebuilds)> = by_session.into_iter().collect();
    ranked.sort_by(|a, b| b.1.usd.total_cmp(&a.1.usd).then(b.1.count.cmp(&a.1.count)).then(a.0.cmp(b.0)));
    ranked
        .into_iter()
        .take(LIST_LEN)
        .map(|(id, r)| {
            let session = sessions.get(&(claude, id.to_string()));
            let meta = loaded.meta.get(&(Provider::Claude, id.to_string()));
            let path = session.map(|s| s.project.clone()).unwrap_or_else(|| project_path(meta));
            let causes: Vec<String> = by_cause(loaded.rebuilds.iter().filter(|b| b.session == id)).into_iter().map(|c| c.0).collect();
            RebuildSession {
                provider: key(Provider::Claude).into(),
                provider_name: name(Provider::Claude).into(),
                id: id.into(),
                short_id: short_id(id),
                project: project_name(names, &path),
                title: title_of(meta, id),
                rebuild_cost: money(r.usd),
                rebuilds: r.count,
                unpriced_rebuilds: r.unpriced,
                dropped: r.dropped,
                cause_labels: causes.iter().map(|c| cause_label(c)).collect(),
                causes,
                session_cost: money(session.map_or(0.0, |s| s.sum.usd)),
                hit_rate: session.and_then(|s| s.sum.hit_rate()),
            }
        })
        .collect()
}

fn rhythm<T: TimeZone>(
    calls: &[&Call],
    loaded: &Loaded,
    sessions: &BTreeMap<SessionKey, Session>,
    names: &HashMap<String, String>,
    total: f64,
    tz: &T,
) -> Rhythm {
    let mut usd = [0.0f64; 24];
    let mut count = [0u64; 24];
    // the call latest in the night: by clock time, then by date
    let mut latest: Option<(chrono::NaiveTime, i64, &Call)> = None;
    for &c in calls {
        let at = local(c.ts, tz);
        let hour = at.hour() as usize;
        usd[hour] += c.usd.unwrap_or(0.0);
        count[hour] += 1;
        if at.hour() < DAY_START_HOUR && latest.is_none_or(|(time, ts, _)| (at.time(), c.ts) > (time, ts)) {
            latest = Some((at.time(), c.ts, c));
        }
    }
    let costs = apportion(&usd);
    let label = |h: usize| format!("{h:02}:00");
    let busier = |a: usize, b: usize| usd[a].total_cmp(&usd[b]).then(count[a].cmp(&count[b]));
    // the first hour wins a tie
    let peak = |range: std::ops::RangeInclusive<usize>| {
        range.filter(|&h| count[h] > 0).fold(None, |best: Option<usize>, h| match best {
            Some(b) if busier(h, b).is_le() => Some(b),
            _ => Some(h),
        })
    };
    let quiet = (!calls.is_empty()).then(|| {
        (1..24).fold(0, |best, h| if busier(h, best).is_lt() { h } else { best })
    });
    let day_peak = peak(0..=23);
    let morning = peak(6..=12);
    let evening = peak(18..=23);
    let cost_of = |h: Option<usize>| Some(h.map_or(0.0, |h| costs[h]));
    let latest_night = latest.map(|(_, ts, c)| {
        let meta = loaded.meta.get(&(c.provider, c.owner.clone()));
        let at = local(ts, tz);
        let path = &sessions[&(slot(c.provider), c.owner.clone())].project;
        LatestNight {
            time_str: month_day_time(ts, tz),
            hour_min: at.format("%H:%M").to_string(),
            weekday: weekday(at.date()),
            provider: key(c.provider).into(),
            provider_name: name(c.provider).into(),
            project: project_name(names, path),
            title: title_of(meta, &c.owner),
            id: c.owner.clone(),
            short_id: short_id(&c.owner),
        }
    });
    let night = 0..DAY_START_HOUR as usize;
    Rhythm {
        hours: (0..24)
            .map(|h| HourStats { hour: h as u32, calls: count[h], cost: Some(costs[h]), cost_share: pct(usd[h], total) })
            .collect(),
        peak_hour: day_peak.map(label),
        peak_cost: cost_of(day_peak),
        morning_peak_hour: morning.map(label),
        morning_peak_cost: cost_of(morning),
        evening_peak_hour: evening.map(label),
        evening_peak_cost: cost_of(evening),
        quiet_hour: quiet.map(label),
        quiet_cost: cost_of(quiet),
        late_night_calls: count[night.clone()].iter().sum(),
        late_night_cost: money(costs[night].iter().sum()),
        latest_night,
    }
}

fn craft(loaded: &Loaded, sessions: &BTreeMap<SessionKey, Session>, total: &Sum) -> Craft {
    let mut craft = Craft {
        novel_equivalents: (total.output as f64 / TOKENS_PER_NOVEL).round() as u64,
        code_line_equivalents: (total.output as f64 / TOKENS_PER_CODE_LINE).round() as u64,
        ..Default::default()
    };
    for (provider, id) in sessions.keys() {
        let provider = PROVIDERS[*provider];
        let Some(row) = loaded.index.get(&(provider, id.clone())) else { continue };
        craft.user_messages += row.user_messages;
        craft.tool_uses += row.tools;
        craft.subagents += row.subagents;
        if provider == Provider::Claude {
            craft.lines_added += row.lines_added.unwrap_or(0);
            craft.lines_removed += row.lines_removed.unwrap_or(0);
        }
    }
    craft
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::testing::Rng;

    #[test]
    fn rounded_parts_add_up_to_the_rounded_total() {
        let mut rng = Rng::new(0x5eed_5);
        for _ in 0..2000 {
            let values: Vec<f64> = (0..rng.below(30)).map(|_| rng.below(10_000_000) as f64 / 7919.0).collect();
            let parts = apportion(&values);
            assert_eq!(parts.len(), values.len());
            let cent = |v: f64| (v * 100.0).round() as i64;
            assert_eq!(parts.iter().map(|&p| cent(p)).sum::<i64>(), cent(values.iter().sum()), "{values:?}");
            for (part, value) in parts.iter().zip(&values) {
                assert!((part - value).abs() < 0.0101, "{part} {value}");
            }
        }
        assert_eq!(apportion(&[0.004, 0.004]), [0.01, 0.0]);
        assert_eq!(apportion(&[]), Vec::<f64>::new());
    }

    #[test]
    fn paths_with_one_name_are_told_apart_by_their_parents() {
        let paths: BTreeSet<String> = ["", "/a/x/api", "/b/y/api", "/a/web", "/c/x/api"].iter().map(|s| s.to_string()).collect();
        let names = project_names(&paths);
        assert_eq!(names[""], "Unknown");
        assert_eq!(names["/a/web"], "web");
        assert_eq!(names["/a/x/api"], "a/x/api");
        assert_eq!(names["/c/x/api"], "c/x/api");
        assert_eq!(names["/b/y/api"], "y/api");
    }

    #[test]
    fn titles_are_one_line_and_cut() {
        assert_eq!(one_line("  a\n b\t c "), "a b c");
        let long = "字".repeat(100);
        assert_eq!(one_line(&long).chars().count(), TITLE_CHARS + 1);
        assert!(one_line(&long).ends_with('…'));
    }
}
