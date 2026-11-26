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

pub use agent_session_core::format::partial_cost;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UsageTotals {
    pub responses: u64,
    pub claude: Totals,
    pub codex: CodexTotals,
    pub codex_breakdown: CodexCostBreakdown,
    /// agy's calls, priced at agy's rates (`pricing::agy_price`): its unpriced ones are
    /// `unpriced_responses`, never $0. agy records no cache write.
    pub agy: Totals,
}

/// What the shares of a range's cost are of (decision 32, agy-p3-app r1), the same rule for the
/// three sources.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shares {
    /// every call priced: of the whole cost
    #[default]
    Whole,
    /// some calls have no price at all and none has a part of one: of the priced subtotal, an
    /// item without a priced call has none
    Priced,
    /// a call priced in part (Codex's without its input split): none is known
    Unknown,
}

/// What a source's calls of `Totals` cover: those priced complete, the rest unknown.
fn totals_coverage(t: &Totals) -> CostCoverage {
    let complete = t.responses.saturating_sub(t.unpriced_responses);
    CostCoverage { estimated_usd: (complete > 0).then(|| t.cost.total()), complete, partial: 0, unknown: t.unpriced_responses }
}

impl UsageTotals {
    pub fn add(&mut self, other: Self) {
        self.responses += other.responses;
        self.claude.add(&other.claude);
        self.codex.add(other.codex);
        self.codex_breakdown.add(other.codex_breakdown);
        self.agy.add(&other.agy);
    }

    /// agy's calls of an hour, a day or a range.
    pub fn of_agy(agy: Totals) -> Self {
        Self { responses: agy.responses, agy, ..Default::default() }
    }

    /// Calls of a source whose cost is an API estimate with its coverage (Codex, agy): the totals
    /// are then shown as one, marked when some calls are unpriced. Claude's alone keep their
    /// old display (`$` of the priced calls, the unpriced ones counted beside).
    pub fn estimated(self) -> bool {
        self.codex.responses > 0 || self.agy.responses > 0
    }

    pub fn input(self) -> u64 {
        self.uncached() + self.cache_read() + self.cache_write()
    }

    pub fn uncached(self) -> u64 { self.claude.tokens.input + self.codex.input + self.agy.tokens.input }
    pub fn cache_read(self) -> u64 { self.claude.tokens.cache_read + self.codex.cache_read + self.agy.tokens.cache_read }
    pub fn cache_write(self) -> u64 {
        let agy = self.agy.tokens.cache_write_5m + self.agy.tokens.cache_write_1h;
        self.claude.tokens.cache_write_5m + self.claude.tokens.cache_write_1h + self.codex.cache_write + agy
    }
    pub fn output(self) -> u64 { self.claude.tokens.output + self.codex.output + self.agy.tokens.output }
    pub fn hit_rate(self) -> Option<f64> {
        let input = self.input();
        (self.codex.unsplit == 0 && input > 0).then(|| self.cache_read() as f64 / input as f64)
    }

    pub fn coverage(self) -> CostCoverage {
        let mut cost = self.codex.cost;
        cost.add(totals_coverage(&self.claude));
        if self.agy.responses > 0 {
            cost.add(totals_coverage(&self.agy));
        }
        cost
    }

    pub fn known_cost(self) -> f64 {
        self.claude.cost.total() + self.codex.cost.estimated_usd.unwrap_or_default() + self.agy.cost.total()
    }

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

    /// What its cost's shares are of: a call priced in part leaves none known, calls without any
    /// price leave the priced subtotal.
    pub fn shares(self) -> Shares {
        let coverage = self.coverage();
        if coverage.partial > 0 {
            Shares::Unknown
        } else if coverage.unknown > 0 {
            Shares::Priced
        } else {
            Shares::Whole
        }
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

/// `call` for one, else `calls`.
pub fn calls_word(n: u64) -> &'static str {
    if n == 1 { "call" } else { "calls" }
}

/// `1 call`, `1,200 calls`.
pub fn count_calls(n: u64) -> String {
    format!("{} {}", thousands(n), calls_word(n))
}

pub fn codex_tokens_line(responses: u64, input: u64, output: u64, cache_read: u64, unsplit: u64) -> String {
    let read = cache_bucket_tokens(cache_read, unsplit);
    let mut line = format!("{responses} {} · In {} · Cache read {read} · Out {}", calls_word(responses), fmt_tokens(input), fmt_tokens(output));
    if unsplit > 0 {
        line.push_str(&format!(" · {} missing input split", count_calls(unsplit)));
    }
    line
}

pub fn coverage_note(coverage: CostCoverage) -> String {
    let mut notes = Vec::new();
    if positive_estimate(coverage).is_some() && coverage.partial + coverage.unknown > 0 {
        notes.push("estimated subtotal".into());
    }
    if coverage.partial > 0 {
        notes.push(format!("{} partly priced", count_calls(coverage.partial)));
    }
    if coverage.unknown > 0 {
        notes.push(format!("{} unpriced", count_calls(coverage.unknown)));
    }
    notes.join(" · ")
}

/// Global Today ignores all view filters and includes the current UTC hour's bucket. agy's
/// calls are priced at agy's rates (its ledger is in Claude's format, `UsageData`).
pub fn today_totals<T: TimeZone>(claude: &UsageData, codex: &CodexUsageData, agy: &UsageData, day: NaiveDate, now_ms: i64, tz: &T) -> UsageTotals {
    let from_ms = usage::day_start_ms(day, tz);
    let until_ms = (now_ms.div_euclid(3_600_000) + 1) * 3_600_000;
    let totals = usage::source_totals(claude, codex, Span { from_ms, until_ms });
    let agy = agy.totals_with(from_ms, until_ms, pricing::agy_price);
    UsageTotals {
        responses: totals.claude.responses + totals.codex.responses + agy.responses,
        claude: totals.claude,
        codex: totals.codex,
        agy,
        ..Default::default()
    }
}

/// A model of the Usage view: Claude's normalized, Codex's as it ran, agy's base name
/// (`pricing::agy_base_model`: its effort levels together).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct UsageModel(pub Provider, pub String);

impl UsageModel {
    pub fn label(&self) -> String {
        match self.0 {
            _ if self.1.is_empty() => "Unknown model".into(),
            Provider::Codex => self.1.clone(),
            // Claude's names as Claude's (`Opus 5.5`), Gemini's as they are
            Provider::Claude | Provider::Agy => pricing::display_name(&self.1),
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
    /// agy's ledger (`Db::agy_ledger_usage`), keyed by row key (`agy:<owner>`).
    pub agy: &'a UsageData,
    pub query: &'a UsageQuery,
}

fn has_agy_calls(session: &agent_session_core::model::SessionUsage) -> bool {
    session.hours.iter().any(|hour| hour.responses > 0)
}

/// The native id of an agy owner of the ledger (`agy:<owner>`).
fn agy_native(session: &agent_session_core::model::SessionUsage) -> &str {
    session.session.id.strip_prefix("agy:").unwrap_or(&session.session.id)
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
            || (self.query.source.matches(Provider::Agy) && self.has_agy_calls())
    }

    pub fn has_codex_calls(&self) -> bool { self.codex.sessions.values().any(has_calls) }

    pub fn has_agy_calls(&self) -> bool { self.agy.sessions.values().any(has_agy_calls) }

    /// The chart stacks the models that ran instead of Claude's five families once another
    /// source is in view.
    pub fn dynamic_models(&self) -> bool {
        match self.query.source {
            Source::Codex | Source::Agy => true,
            Source::All => self.has_codex_calls() || self.has_agy_calls(),
            Source::Claude => false,
        }
    }

    /// The project of an agy owner and the names a filter may know it by (`codex_aliases`).
    fn agy_project<'s>(&self, session: &'s agent_session_core::model::SessionUsage) -> (&'s str, BTreeSet<String>) {
        let project = usage::project_key(&session.session);
        (project, self.codex_aliases(project))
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
        if self.query.source.matches(Provider::Agy) && self.query.model_source.is_none_or(|p| p == Provider::Agy) {
            // agy's owners are its main conversations: CLI ones (`SessionKind::of`)
            if !self.query.kinds.contains(Kind::Cli) {
                return;
            }
            for session in self.agy.sessions.values().filter(|s| has_agy_calls(s)) {
                let (project, aliases) = self.agy_project(session);
                if filter.project.as_deref().is_some_and(|p| p != project && !aliases.contains(p)) {
                    continue;
                }
                let owner = Owner {
                    id: agy_native(session), project, project_name: codex_project_name(project).into(), aliases,
                    title: &session.session.title,
                };
                for h in &session.hours {
                    let model = pricing::agy_base_model(&h.model);
                    if h.responses > 0 && filter.model.as_deref().is_none_or(|m| m == model) && accepts_hour(h.hour) {
                        visit(Provider::Agy, &owner, model, h.hour, UsageTotals::of_agy(usage::hour_totals(h, &pricing::agy_price)));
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
                    Provider::Agy => SessionId::agy(owner.id),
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
        if self.query.source.matches(Provider::Agy) {
            for s in self.agy.sessions.values().filter(|s| has_agy_calls(s)) {
                let (key, aliases) = self.agy_project(s);
                let entry = projects.entry(key.into()).or_insert_with(|| ProjectEntry {
                    key: key.into(), name: codex_project_name(key).into(), sessions: 0, aliases: BTreeSet::new(),
                });
                entry.sessions += 1;
                entry.aliases.extend(aliases);
                kinds[Kind::Cli as usize] += 1;
                for h in s.hours.iter().filter(|h| h.responses > 0 && !h.model.is_empty()) {
                    *models.entry((Provider::Agy, pricing::agy_base_model(&h.model).to_string())).or_default() += h.responses;
                }
            }
        }
        let mut models: Vec<_> = models.into_iter().map(|((source, model), count)| ModelEntry::new(source, &model, count as usize)).collect();
        ModelEntry::sort(&mut models);
        (projects.into_values().collect(), models, kinds)
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    /// Decision 33 (agy-p3-app r1): one call is `1 call`, in the notes of Codex's and agy's
    /// estimates and in their token lines.
    #[test]
    fn one_call_is_one_call() {
        let note = |partial, unknown| coverage_note(CostCoverage { estimated_usd: Some(1.0), complete: 1, partial, unknown });
        assert_eq!(note(1, 1), "estimated subtotal · 1 call partly priced · 1 call unpriced");
        assert_eq!(note(2, 1_200), "estimated subtotal · 2 calls partly priced · 1,200 calls unpriced");
        assert_eq!(coverage_note(CostCoverage { unknown: 1, ..Default::default() }), "1 call unpriced");
        assert_eq!(codex_tokens_line(1, 110_000, 1_000, 100_000, 0), "1 call · In 110k · Cache read 100k · Out 1k");
        assert_eq!(codex_tokens_line(74, 22_900_000, 200_000, 22_400_000, 1), "74 calls · In 22.9M · Cache read ≥22.4M · Out 200k · 1 call missing input split");
        assert_eq!(codex_tokens_line(3, 1_000, 10, 0, 2).rsplit(" · ").next(), Some("2 calls missing input split"));
    }
}
