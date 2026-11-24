//! Shared read model for Usage, Today and the menu bar.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use agent_session_core::claude::paths::encode_project_path;
use agent_session_core::model::{CodexHourly, CodexTotals, CostCoverage, Provider, SessionId, UNKNOWN_PROJECT};
use agent_session_core::pricing::{self, CodexCostBreakdown};
use agent_session_core::format::fmt_tokens;
use agent_session_core::session::{SessionKind, codex_kind};
use agent_session_core::usage::{self, CodexSessionUsage, CodexUsageData, ProjectEntry, Span, Totals, UsageData};
use chrono::{NaiveDate, TimeZone};

use crate::model::{Kind, ModelEntry, Source, UNKNOWN_PROJECT_NAME};
use crate::resident::thousands;
use crate::usage_view::UsageQuery;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UsageTotals {
    pub responses: u64,
    pub claude: Totals,
    pub codex: CodexTotals,
    pub codex_breakdown: CodexCostBreakdown,
}

impl UsageTotals {
    pub fn add(&mut self, other: Self) {
        self.responses += other.responses;
        self.claude.add(&other.claude);
        self.codex.add(other.codex);
        self.codex_breakdown.add(other.codex_breakdown);
    }

    pub fn input(self) -> u64 {
        self.uncached() + self.cache_read() + self.cache_write()
    }

    pub fn uncached(self) -> u64 { self.claude.tokens.input + self.codex.input }
    pub fn cache_read(self) -> u64 { self.claude.tokens.cache_read + self.codex.cache_read }
    pub fn cache_write(self) -> u64 { self.claude.tokens.cache_write_5m + self.claude.tokens.cache_write_1h + self.codex.cache_write }
    pub fn output(self) -> u64 { self.claude.tokens.output + self.codex.output }
    pub fn hit_rate(self) -> Option<f64> {
        let input = self.input();
        (self.codex.unsplit == 0 && input > 0).then(|| self.cache_read() as f64 / input as f64)
    }

    pub fn coverage(self) -> CostCoverage {
        let mut cost = self.codex.cost;
        let complete = self.claude.responses.saturating_sub(self.claude.unpriced_responses);
        cost.add(CostCoverage {
            estimated_usd: (complete > 0).then(|| self.claude.cost.total()),
            complete, partial: 0, unknown: self.claude.unpriced_responses,
        });
        cost
    }

    pub fn known_cost(self) -> f64 { self.claude.cost.total() + self.codex.cost.estimated_usd.unwrap_or_default() }

    pub fn visible_cost(self) -> Option<f64> {
        let coverage = self.coverage();
        if self.responses == 0 { Some(0.0) } else { coverage.complete_usd().or(positive_estimate(coverage)) }
    }

    pub fn marked_cost(self, fmt: impl FnOnce(f64) -> String) -> String {
        let coverage = self.coverage();
        if coverage.partial + coverage.unknown > 0 {
            partial_cost(coverage.estimated_usd.unwrap_or_default(), 0.01, fmt)
        } else {
            self.visible_cost().map_or_else(|| "—".into(), fmt)
        }
    }

    pub fn cost_shares_known(self) -> bool {
        self.codex.responses == 0 || self.coverage().complete_usd().is_some()
    }
}

impl From<Totals> for UsageTotals {
    fn from(claude: Totals) -> Self {
        Self { responses: claude.responses, claude, ..Default::default() }
    }
}

impl From<&CodexHourly> for UsageTotals {
    fn from(hour: &CodexHourly) -> Self {
        Self { responses: hour.totals.responses, codex: hour.totals, codex_breakdown: hour.cost_breakdown, ..Default::default() }
    }
}

fn positive_estimate(coverage: CostCoverage) -> Option<f64> {
    coverage.estimated_usd.filter(|&amount| amount > 0.0)
}

pub fn partial_cost(usd: f64, smallest_unit: f64, fmt: impl FnOnce(f64) -> String) -> String {
    if usd <= 0.0 {
        "—".into()
    } else if usd < smallest_unit {
        format!("<{}*", fmt(smallest_unit))
    } else {
        format!("{}*", fmt(usd))
    }
}

pub fn cache_bucket_tokens(known: u64, unsplit: u64) -> String {
    if unsplit == 0 {
        return fmt_tokens(known);
    }
    let (unit, suffix) = match known {
        0 => return "—".into(),
        1..=999 => return format!("≥{known}"),
        1_000..=999_999 => (1_000, "k"),
        1_000_000..=999_999_999 => (1_000_000, "M"),
        _ => (1_000_000_000, "B"),
    };
    let whole = known / unit;
    let decimal = (known % unit) / (unit / 10);
    if decimal == 0 { format!("≥{whole}{suffix}") } else { format!("≥{whole}.{decimal}{suffix}") }
}

pub fn codex_tokens_line(responses: u64, input: u64, output: u64, cache_read: u64, unsplit: u64) -> String {
    let read = cache_bucket_tokens(cache_read, unsplit);
    let mut line = format!("{responses} calls · In {} · Cache read {read} · Out {}", fmt_tokens(input), fmt_tokens(output));
    if unsplit > 0 {
        line.push_str(&format!(" · {} calls missing input split", thousands(unsplit)));
    }
    line
}

pub fn coverage_note(coverage: CostCoverage) -> String {
    let mut notes = Vec::new();
    if positive_estimate(coverage).is_some() && coverage.partial + coverage.unknown > 0 {
        notes.push("estimated subtotal".into());
    }
    if coverage.partial > 0 {
        notes.push(format!("{} calls partly priced", thousands(coverage.partial)));
    }
    if coverage.unknown > 0 {
        notes.push(format!("{} calls unpriced", thousands(coverage.unknown)));
    }
    notes.join(" · ")
}

/// Global Today ignores all view filters and includes the current UTC hour's bucket.
pub fn today_totals<T: TimeZone>(claude: &UsageData, codex: &CodexUsageData, day: NaiveDate, now_ms: i64, tz: &T) -> UsageTotals {
    let from_ms = usage::day_start_ms(day, tz);
    let until_ms = (now_ms.div_euclid(3_600_000) + 1) * 3_600_000;
    let totals = usage::source_totals(claude, codex, Span { from_ms, until_ms });
    UsageTotals { responses: totals.claude.responses + totals.codex.responses, claude: totals.claude, codex: totals.codex, ..Default::default() }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UsageModel(pub Provider, pub String);

impl UsageModel {
    pub fn label(&self) -> String {
        match self.0 {
            _ if self.1.is_empty() => "Unknown model".into(),
            Provider::Codex => self.1.clone(),
            Provider::Claude => pricing::display_name(&self.1),
        }
    }
}

struct Owner<'a> {
    id: &'a str,
    project: &'a str,
    project_name: String,
    aliases: BTreeSet<String>,
    title: &'a str,
}

pub struct SessionTotal {
    pub id: SessionId,
    pub title: String,
    pub project_name: String,
    pub totals: UsageTotals,
}

pub struct ProjectTotal {
    pub entry: ProjectEntry,
    pub totals: UsageTotals,
}

#[derive(Default)]
pub struct Summary {
    pub totals: UsageTotals,
    pub by_model: Vec<(UsageModel, UsageTotals)>,
    pub by_project: Vec<ProjectTotal>,
    pub by_session: Vec<SessionTotal>,
}

#[derive(Default)]
pub struct SlotTotals {
    pub totals: UsageTotals,
    pub by_model: Vec<UsageTotals>,
}

pub struct UsageScope<'a> {
    pub claude: &'a UsageData,
    pub codex: &'a CodexUsageData,
    pub query: &'a UsageQuery,
}

fn codex_project(session: &CodexSessionUsage) -> &str {
    session.thread.as_ref().and_then(|t| t.project_path.as_deref()).filter(|path| !path.is_empty()).unwrap_or(UNKNOWN_PROJECT)
}

fn codex_project_name(project: &str) -> &str {
    if project == UNKNOWN_PROJECT {
        UNKNOWN_PROJECT_NAME
    } else {
        Path::new(project).file_name().and_then(|name| name.to_str()).unwrap_or(project)
    }
}

fn codex_owner_kind(session: &CodexSessionUsage) -> Kind {
    let Some(t) = session.thread.as_ref().map(|t| &t.facts) else { return Kind::Other };
    codex_kind(t.source.as_deref(), t.originator.as_deref(), t.thread_source.as_deref()).into()
}

fn has_calls(session: &CodexSessionUsage) -> bool {
    session.hours.iter().any(|hour| hour.totals.responses > 0)
}

impl UsageScope<'_> {
    pub fn has_usage(&self) -> bool {
        (self.query.source.matches(Provider::Claude) && self.claude.sessions.values().any(|s| s.hours.iter().any(|h| h.responses > 0)))
            || (self.query.source.matches(Provider::Codex) && self.has_codex_calls())
    }

    pub fn has_codex_calls(&self) -> bool { self.codex.sessions.values().any(has_calls) }

    pub fn dynamic_models(&self) -> bool {
        self.query.source == Source::Codex || (self.query.source == Source::All && self.has_codex_calls())
    }

    fn codex_aliases(&self, project: &str) -> BTreeSet<String> {
        let mut aliases = self.query.aliases.0.names_of(project).map(ToString::to_string).collect::<BTreeSet<_>>();
        if project.starts_with('/') {
            aliases.insert(encode_project_path(project));
        }
        // Historical Claude directory names may have no remaining row in the index.
        aliases
    }

    fn visit(&self, accepts_hour: impl Fn(i64) -> bool, mut visit: impl FnMut(Provider, &Owner<'_>, &str, i64, UsageTotals)) {
        let filter = &self.query.filter;
        if self.query.source.matches(Provider::Claude) && self.query.model_source.is_none_or(|p| p == Provider::Claude) {
            let selected = filter.model.as_deref().map(pricing::normalize);
            for s in self.claude.sessions.values().filter(|s| filter.accepts(&s.session)) {
                let owner = Owner {
                    id: &s.session.id,
                    project: usage::project_key(&s.session),
                    project_name: usage::project_name(&s.session),
                    aliases: BTreeSet::from([s.session.project_key.clone()]),
                    title: &s.session.title,
                };
                for h in &s.hours {
                    let model = pricing::normalize(&h.model);
                    if h.responses > 0 && selected.is_none_or(|s| s == model) && accepts_hour(h.hour) {
                        visit(Provider::Claude, &owner, model, h.hour, usage::hour_totals(h, &pricing::price).into());
                    }
                }
            }
        }
        if self.query.source.matches(Provider::Codex) && self.query.model_source.is_none_or(|p| p == Provider::Codex) {
            for session in self.codex.sessions.values() {
                if !has_calls(session) || !self.query.kinds.contains(codex_owner_kind(session)) {
                    continue;
                }
                let project = codex_project(session);
                let aliases = self.codex_aliases(project);
                if filter.project.as_deref().is_some_and(|p| p != project && !aliases.contains(p)) {
                    continue;
                }
                let owner = Owner {
                    id: &session.id, project, project_name: codex_project_name(project).into(), aliases,
                    title: session.thread.as_ref().and_then(|t| t.title.as_deref()).unwrap_or_default(),
                };
                for h in &session.hours {
                    if h.totals.responses > 0 && filter.model.as_deref().is_none_or(|m| m == h.model) && accepts_hour(h.hour) {
                        visit(Provider::Codex, &owner, &h.model, h.hour, h.into());
                    }
                }
            }
        }
    }

    pub fn summary(&self, span: Span) -> Summary {
        let mut totals = UsageTotals::default();
        let mut models = BTreeMap::<UsageModel, UsageTotals>::new();
        let mut projects = BTreeMap::<String, ProjectTotal>::new();
        let mut sessions = BTreeMap::<(Provider, String), SessionTotal>::new();
        self.visit(|h| span.contains_hour(h), |source, owner, model, _, t| {
            totals.add(t);
            models.entry(UsageModel(source, model.into())).or_default().add(t);
            let mut fresh = false;
            sessions.entry((source, owner.id.into())).or_insert_with(|| {
                fresh = true;
                let id = match source {
                    Provider::Claude => SessionId::claude(owner.id),
                    Provider::Codex => SessionId::codex(owner.id),
                };
                SessionTotal { id, title: owner.title.into(), project_name: owner.project_name.clone(), totals: UsageTotals::default() }
            }).totals.add(t);
            let p = projects.entry(owner.project.into()).or_insert_with(|| ProjectTotal {
                entry: ProjectEntry { key: owner.project.into(), name: owner.project_name.clone(), sessions: 0, aliases: BTreeSet::new() },
                totals: UsageTotals::default(),
            });
            p.totals.add(t);
            if fresh {
                p.entry.sessions += 1;
                p.entry.aliases.extend(owner.aliases.iter().cloned());
            }
        });
        let mut by_model: Vec<_> = models.into_iter().collect();
        let mut by_project: Vec<_> = projects.into_values().collect();
        let mut by_session: Vec<_> = sessions.into_values().collect();
        by_model.sort_by(|a, b| b.1.known_cost().total_cmp(&a.1.known_cost()));
        by_project.sort_by(|a, b| b.totals.known_cost().total_cmp(&a.totals.known_cost()));
        by_session.sort_by(|a, b| b.totals.known_cost().total_cmp(&a.totals.known_cost()));
        Summary { totals, by_model, by_project, by_session }
    }

    pub fn series(&self, spans: &[Span], model_count: usize, slot_for: impl Fn(Provider, &str) -> Option<usize>) -> Vec<SlotTotals> {
        let mut totals: Vec<_> = spans.iter().map(|_| SlotTotals {
            by_model: vec![UsageTotals::default(); model_count], ..Default::default()
        }).collect();
        let slot_at = |h| {
            let i = spans.partition_point(|s| s.until_ms.div_euclid(3_600_000) <= h);
            spans.get(i).filter(|s| s.contains_hour(h)).map(|_| i)
        };
        self.visit(|h| slot_at(h).is_some(), |source, _, model, h, t| {
            if let Some(i) = slot_at(h) {
                totals[i].totals.add(t);
                if let Some(slot) = slot_for(source, model) {
                    totals[i].by_model[slot].add(t);
                }
            }
        });
        totals
    }

    pub fn menus(&self) -> (Vec<ProjectEntry>, Vec<ModelEntry>, [usize; Kind::ALL.len()]) {
        let mut projects = BTreeMap::new();
        let mut models = BTreeMap::new();
        let mut kinds = [0; Kind::ALL.len()];
        if self.query.source.matches(Provider::Claude) {
            projects.extend(self.claude.project_entries().into_iter().map(|p| (p.key.clone(), p)));
            models.extend(self.claude.model_entries().into_iter().map(|(model, count)| ((Provider::Claude, model), count)));
            for s in self.claude.sessions.values().filter(|s| s.hours.iter().any(|h| h.responses > 0)) {
                let kind = SessionKind::from_metadata(s.session.is_background, s.session.entrypoint.as_deref());
                kinds[Kind::from(kind) as usize] += 1;
            }
        }
        if self.query.source.matches(Provider::Codex) {
            for s in self.codex.sessions.values().filter(|s| has_calls(s)) {
                let key = codex_project(s);
                let entry = projects.entry(key.into()).or_insert_with(|| ProjectEntry {
                    key: key.into(), name: codex_project_name(key).into(), sessions: 0, aliases: BTreeSet::new(),
                });
                entry.sessions += 1;
                entry.aliases.extend(self.codex_aliases(key));
                kinds[codex_owner_kind(s) as usize] += 1;
                for h in s.hours.iter().filter(|h| h.totals.responses > 0 && !h.model.is_empty()) {
                    *models.entry((Provider::Codex, h.model.clone())).or_default() += h.totals.responses;
                }
            }
        }
        let mut models: Vec<_> = models.into_iter().map(|((source, model), count)| ModelEntry::new(source, &model, count as usize)).collect();
        ModelEntry::sort(&mut models);
        (projects.into_values().collect(), models, kinds)
    }
}
