//! Source-aware cost output. The original Claude text format is in cost.rs.
use std::collections::BTreeMap;

use serde_json::{Value, json};

use agent_session_core::claude::paths::home_dir;
use agent_session_core::cost::{agy_coverage, compare_agy, compare_codex, session_model};
use agent_session_core::format::partial_cost;
use agent_session_core::model::CostCoverage;
use agent_session_core::pricing::{agy_base_model, agy_price, openai_price, price};
use agent_session_core::search::sessions::{ProjectMatcher, SessionFilter, select_sessions};

use super::*;
use crate::agent::{SourceScope, current_dir_for, rfc3339, title};
use crate::old::ProjectNotFound;

impl App {
    pub(super) fn cost_sources(&mut self, db: &Db, catalog: &ModelCatalog, args: &CostArgs, scope: SourceScope) -> Result<()> {
        let agy = scope.agy_in_scope();
        let mut sessions = self.cost_sessions(db, args, scope)?;
        if args.windows {
            let codex = sessions.iter().filter(|s| s.id.provider() == Provider::Codex).count();
            let agy_rows = sessions.iter().filter(|s| s.id.provider() == Provider::Agy).count();
            sessions.retain(|s| s.id.provider() == Provider::Claude);
            let other = scope.provider.is_some_and(|p| p != Provider::Claude);
            if agy {
                if codex + agy_rows > 0 || other {
                    // Codex's part only with Codex in scope, as in `cache` and `stats`
                    let codex = if scope.codex_in_scope() { format!("{codex} Codex sessions and ") } else { String::new() };
                    writeln!(self.out, "{codex}{agy_rows} agy sessions skipped (window comparison is available for Claude)")?;
                }
            } else if codex > 0 || other {
                writeln!(self.out, "{codex} Codex sessions skipped (window comparison is available for Claude)")?;
            }
            if !other {
                self.compare_windows(&sessions, catalog, args.limit)?;
            }
            return Ok(());
        }
        let target = args.as_model.as_deref().map(|name| {
            resolve(name).or_else(|| openai_price(Some("openai"), name).map(|_| name.to_owned()))
                // a Gemini model agy runs: a target only with agy in scope
                .or_else(|| (agy && agy_price(name).is_some()).then(|| agy_base_model(name).to_owned()))
                .ok_or_else(|| anyhow!("no price for model `{name}`"))
        }).transpose()?;
        let key = |s: &SessionSummary| match args.sort {
            CostSort::Cost => s.cost_usd,
            CostSort::Context => s.context_ratio(catalog),
        };
        sessions.sort_by(|a, b| key(b).unwrap_or(f64::NEG_INFINITY).total_cmp(&key(a).unwrap_or(f64::NEG_INFINITY))
            .then_with(|| b.updated_at.cmp(&a.updated_at)).then_with(|| a.id.cmp(&b.id)));

        if args.compare {
            return self.cost_compare_sources(&sessions, catalog, scope, args);
        }
        let mut totals = EstimateTotal::default();
        let mut predicted_totals = EstimateTotal::default();
        let mut unpriced = Unpriced::default();
        let mut results = Vec::new();
        for (i, s) in sessions.iter().enumerate() {
            let actual = Estimate::actual(s);
            let predicted = match &target {
                Some(target) => Estimate::predicted(db, s, target)?,
                None => Estimate::default(),
            };
            let included = args.id.is_some() || s.usage_owner.is_none();
            if included {
                totals.add(actual);
                if target.is_some() {
                    predicted_totals.add(predicted);
                }
                if s.id.provider() == Provider::Agy {
                    unpriced.add(s);
                }
            }
            if i < args.limit {
                let mut row = cost_row(s, catalog, actual, predicted, included);
                if agy && s.id.provider() == Provider::Agy {
                    row["agy_coverage"] = json!(actual.agy);
                    row["as_agy_coverage"] = json!(predicted.agy);
                    row["unpriced_models"] = Unpriced::of(s).json();
                }
                results.push(row);
            }
        }
        if args.json {
            let mut totals_json = json!({
                "estimated_usd":totals.usd, "as_estimated_usd":predicted_totals.usd,
                "codex_coverage":totals.codex, "as_codex_coverage":predicted_totals.codex,
                "partial":totals.partial, "as_partial":predicted_totals.partial,
                "sessions_without_estimate":totals.missing,
                "as_sessions_without_estimate":target.as_ref().map(|_| predicted_totals.missing),
            });
            if agy {
                totals_json["agy_coverage"] = json!(totals.agy);
                totals_json["as_agy_coverage"] = json!(predicted_totals.agy);
                totals_json["agy_unpriced_models"] = unpriced.json();
            }
            return self.write_json(&json!({
                "meta":cost_meta(args, scope, sessions.len(), results.len(), target.as_deref()),
                "totals":totals_json,
                "results":results
            }));
        }
        self.cost_sources_text(&results, &totals, &predicted_totals, target.as_deref(), sessions.len(), agy.then_some(&unpriced))
    }

    fn cost_sessions(&self, db: &Db, args: &CostArgs, scope: SourceScope) -> Result<Vec<SessionSummary>> {
        let since = args.since.and_then(local_midnight);
        let until = args.until.and_then(|d| d.succ_opt()).and_then(local_midnight);
        let project = args.project.as_deref();
        let mut sessions = if let Some(id) = &args.id {
            vec![resolve_id(id, db.find_by_prefix_in(scope.provider, id)?, scope.show_provider, scope.show_agy)?]
        } else {
            db.list_sessions(&ListFilter { provider: scope.provider, since_ms: since, until_ms: until, ..Default::default() })?
        };
        if let Some(project) = project {
            // Codex's and agy's projects as `asm search` matches them, Claude's as `asm list`
            let matched = |provider: Provider| -> Result<std::collections::HashSet<_>> {
                if !scope.provider.is_none_or(|p| p == provider) || provider == Provider::Agy && !scope.agy_in_scope() {
                    return Ok(Default::default());
                }
                let cwd = current_dir_for(&[project.to_owned()])?;
                Ok(select_sessions(db, &SessionFilter {
                    provider: Some(provider),
                    projects: vec![ProjectMatcher::parse(project, &cwd, &home_dir())],
                    ..Default::default()
                })?.into_iter().map(|s| s.id).collect())
            };
            let codex_ids = matched(Provider::Codex)?;
            let agy_ids = matched(Provider::Agy)?;
            let claude_keys = match scope.provider {
                None | Some(Provider::Claude) => match self.resolve_project_keys(project, db) {
                    Ok(keys) => keys,
                    Err(error) if error.is::<ProjectNotFound>() && (!codex_ids.is_empty() || !agy_ids.is_empty()) => Vec::new(),
                    Err(error) => return Err(error),
                },
                Some(Provider::Codex) => {
                    anyhow::ensure!(!codex_ids.is_empty(), "no Codex project matches '{project}'");
                    Vec::new()
                }
                Some(Provider::Agy) => {
                    anyhow::ensure!(!agy_ids.is_empty(), "no agy project matches '{project}'");
                    Vec::new()
                }
            };
            sessions.retain(|s| match s.id.provider() {
                Provider::Claude => s.encoded_dir.as_ref().is_some_and(|key| claude_keys.contains(key)),
                Provider::Codex => codex_ids.contains(&s.id),
                Provider::Agy => agy_ids.contains(&s.id),
            });
        }
        let claude_model = args.model.as_deref().map(claude_id);
        sessions.retain(|s| {
            let model = match s.id.provider() {
                Provider::Claude => claude_model.as_deref(),
                Provider::Codex => args.model.as_deref(),
                // an effort level of agy's names is the same model (`asm search --model`)
                Provider::Agy => args.model.as_deref().map(agy_base_model),
            };
            let model_matches = model.is_none_or(|want| session_model(s).is_some_and(|m| normalize(m) == normalize(want)));
            let has_date = s.id.provider() == Provider::Claude || s.updated_at > 0 || (since.is_none() && until.is_none());
            model_matches && has_date && since.is_none_or(|ts| s.updated_at >= ts) && until.is_none_or(|ts| s.updated_at < ts)
        });
        Ok(sessions)
    }

    fn cost_sources_text(&mut self, rows: &[Value], totals: &EstimateTotal, predicted: &EstimateTotal, target: Option<&str>, count: usize,
        agy: Option<&Unpriced>) -> Result<()> {
        writeln!(self.out, "API-equivalent estimates (USD)")?;
        let mut starred = false;
        let mut estimate = |usd, partial| {
            let amount = estimate_text(usd, partial);
            starred |= amount.ends_with('*');
            amount
        };
        for row in rows {
            let label = |name: &str| row[name].as_str().unwrap_or("—");
            let actual = estimate(row["estimated_usd"].as_f64(), row["partial"] == true);
            let alternate = target.map(|target| {
                let amount = estimate(row["as_estimated_usd"].as_f64(), row["as_partial"] == true);
                format!(" · as {target} {amount}")
            }).unwrap_or_default();
            let ctx = row["context_ratio"].as_f64().map_or_else(|| "—".into(), |r| {
                if r < 0.01 { "<1%".into() } else { format!("{:.0}%", r * 100.0) }
            });
            let coverage = row["codex_coverage"].get("complete").map(|_| {
                let c = &row["codex_coverage"];
                format!(" · responses {} complete / {} partial / {} unknown", c["complete"], c["partial"], c["unknown"])
            }).unwrap_or_default();
            let owner = if row["included_in_totals"] == false { " · attributed to parent" } else { "" };
            let unavailable = if row["provider"] == "codex" && row["estimated_usd"].is_null() { " · no priceable calls" } else { "" };
            let agy_calls = if row.get("agy_coverage").is_some() { agy_row_text(row) } else { String::new() };
            let recorded = row["client_recorded_usd"].as_f64().map(|usd| format!(" · CC {}", fmt_usd(usd))).unwrap_or_default();
            writeln!(self.out, "{actual}{alternate}{recorded} · Ctx {ctx} · {} · {} · {} · {} · {} · {}{coverage}{unavailable}{agy_calls}{owner}",
                label("provider"), label("session_id"), label("updated_at"), label("model"), label("project"), label("title"))?;
        }
        let shown = if rows.len() < count { format!(" (top {} shown)", rows.len()) } else { String::new() };
        let with_agy = agy.is_some();
        writeln!(self.out, "\n{count} sessions · estimated {}{shown}", totals.text(&estimate(totals.usd, totals.partial), with_agy))?;
        if let Some(target) = target {
            writeln!(self.out, "as {target}: {}", predicted.text(&estimate(predicted.usd, predicted.partial), with_agy))?;
        }
        if let Some(unpriced) = agy.filter(|u| !u.0.is_empty()) {
            writeln!(self.out, "agy not priced: {}", unpriced.text())?;
        }
        if starred {
            writeln!(self.out, "* Partial estimate")?;
        }
        Ok(())
    }

    fn cost_compare_sources(&mut self, sessions: &[SessionSummary], catalog: &ModelCatalog, scope: SourceScope, args: &CostArgs) -> Result<()> {
        let missing_recorded = sessions.iter().filter(|s| s.total_cost_usd.is_none()).count();
        let zero_recorded = sessions.iter().filter(|s| s.total_cost_usd == Some(0.0)).count();
        let missing_estimate = sessions.iter().filter(|s| s.cost_usd.is_none()).count();
        let mut pairs: Vec<_> = sessions.iter().filter_map(|s| Some((s, s.cost_usd?, s.total_cost_usd.filter(|c| *c > 0.0)?))).collect();
        pairs.sort_by(|a, b| (b.1 - b.2).abs().total_cmp(&(a.1 - a.2).abs()));
        let matched = pairs.len();
        let estimated = (matched > 0).then(|| sum(pairs.iter().map(|(_, e, _)| *e)));
        let recorded = (matched > 0).then(|| sum(pairs.iter().map(|(_, _, c)| *c)));
        if args.json {
            let results: Vec<_> = pairs.iter().take(args.limit).map(|(s, _, _)| cost_row(s, catalog, Estimate::actual(s), Estimate::default(), true)).collect();
            return self.write_json(&json!({
                "meta":cost_meta(args, scope, sessions.len(), results.len(), None),
                "comparison":{"matched":matched,"missing_recorded":missing_recorded,"zero_recorded":zero_recorded,"missing_estimate":missing_estimate,
                    "estimated_usd":estimated,"recorded_usd":recorded},
                "results":results
            }));
        }
        let none = if scope.agy_in_scope() { "Codex and agy supply none" } else { "Codex supplies none" };
        writeln!(self.out, "{matched} sessions with both an API estimate and a recorded cost")?;
        writeln!(self.out, "{missing_recorded} without a recorded cost ({none}) · {zero_recorded} with a recorded cost of $0.00 · {missing_estimate} without an API estimate")?;
        writeln!(self.out, "total: {} API estimate vs {} recorded", estimate_text(estimated, false), estimate_text(recorded, false))?;
        for (s, e, c) in pairs.into_iter().take(args.limit) {
            writeln!(self.out, "  {} vs {}  {}  {}", fmt_usd(e), fmt_usd(c), scope.id_line(&s.id), project_name(s))?;
        }
        Ok(())
    }
}

/// An agy row's calls in text: how many are priced, the unpriced models, or that none could be.
fn agy_row_text(row: &Value) -> String {
    let c = &row["agy_coverage"];
    if c.is_null() {
        return " · no calls".into();
    }
    let mut text = format!(" · calls {} priced / {} unpriced", c["complete"], c["unknown"]);
    let unpriced: Vec<_> = row["unpriced_models"].as_array().into_iter().flatten()
        .map(|m| model_calls(m["model"].as_str(), m["calls"].as_u64().unwrap_or(0))).collect();
    if !unpriced.is_empty() {
        text.push_str(&format!(" · unpriced: {}", unpriced.join(", ")));
    }
    if row["estimated_usd"].is_null() {
        text.push_str(" · no priceable calls");
    }
    text
}

fn model_calls(model: Option<&str>, calls: u64) -> String {
    format!("{} ({calls} {})", model.unwrap_or("unknown model"), if calls == 1 { "call" } else { "calls" })
}

/// agy's calls without a price by model as agy names it (`""`: not named): more calls first,
/// then by name, an unnamed model last.
#[derive(Default)]
struct Unpriced(BTreeMap<String, u64>);

impl Unpriced {
    fn of(s: &SessionSummary) -> Self {
        let mut unpriced = Self::default();
        unpriced.add(s);
        unpriced
    }

    fn add(&mut self, s: &SessionSummary) {
        for group in s.model_usage.iter().filter(|g| g.cost_usd.is_none() && g.responses > 0) {
            *self.0.entry(group.model.clone()).or_default() += group.responses;
        }
    }

    fn sorted(&self) -> Vec<(Option<&str>, u64)> {
        let mut models: Vec<_> = self.0.iter().map(|(m, n)| ((!m.is_empty()).then_some(m.as_str()), *n)).collect();
        models.sort_by(|a, b| a.0.is_none().cmp(&b.0.is_none()).then(b.1.cmp(&a.1)).then(a.0.cmp(&b.0)));
        models
    }

    fn json(&self) -> Value {
        json!(self.sorted().into_iter().map(|(model, calls)| json!({"model":model,"calls":calls})).collect::<Vec<_>>())
    }

    fn text(&self) -> String {
        self.sorted().into_iter().map(|(model, calls)| model_calls(model, calls)).collect::<Vec<_>>().join(", ")
    }
}

#[derive(Clone, Copy, Default)]
struct Estimate {
    usd: Option<f64>,
    codex: Option<CostCoverage>,
    /// agy's calls (`None`: no call counted); a call is priced whole or not at all.
    agy: Option<CostCoverage>,
    partial: bool,
}

impl Estimate {
    fn actual(s: &SessionSummary) -> Self {
        match s.id.provider() {
            Provider::Codex => Self::from_codex(s, s.codex_usage.as_ref().map(|u| u.cost)),
            Provider::Agy => {
                let coverage = agy_coverage(&s.model_usage);
                Self::from_agy((coverage.complete + coverage.unknown > 0).then_some(coverage))
            }
            Provider::Claude => Self { usd: s.cost_usd, partial: !s.unpriced_models.is_empty(), ..Default::default() },
        }
    }

    fn predicted(db: &Db, s: &SessionSummary, target: &str) -> Result<Self> {
        // a target this source cannot price (a Gemini model for Claude's and Codex's calls, an
        // OpenAI one for agy's) leaves the amount unavailable
        let gemini = price(target).is_none() && openai_price(Some("openai"), target).is_none();
        match s.id.provider() {
            Provider::Claude => Ok(compare(&s.model_usage, target).map_or_else(Self::default, |c| Self {
                usd: Some(c.predicted_total()), partial: c.others.iter().any(|m| m.cost_usd.is_none()), ..Default::default()
            })),
            Provider::Codex if gemini => Ok(Self::default()),
            Provider::Codex if s.codex_usage.as_ref().is_some_and(|u| u.primary_model().is_some()) => {
                Ok(Self::from_codex(s, compare_codex(&db.codex_counted_calls(&s.id)?, target).map(|c| c.predicted)))
            }
            Provider::Codex => {
                Ok(Self::from_codex(s, s.codex_usage.as_ref().map(|usage| CostCoverage {
                    unknown: usage.cost.complete + usage.cost.partial + usage.cost.unknown, ..Default::default()
                })))
            }
            Provider::Agy if agy_price(target).is_none() => Ok(Self::default()),
            Provider::Agy => {
                let calls = db.agy_counted_calls(&s.id)?;
                if calls.is_empty() {
                    return Ok(Self::default());
                }
                // no priced call: no main model to switch, the calls stay unknown
                let none = CostCoverage { unknown: calls.len() as u64, ..Default::default() };
                Ok(Self::from_agy(Some(compare_agy(&calls, target).map_or(none, |c| c.predicted))))
            }
        }
    }

    fn from_codex(s: &SessionSummary, coverage: Option<CostCoverage>) -> Self {
        Self { usd: coverage.and_then(|c| c.estimated_usd), codex: coverage,
            partial: s.has_codex_client_total() || coverage.is_some_and(|c| c.partial > 0 || c.unknown > 0), agy: None }
    }

    fn from_agy(coverage: Option<CostCoverage>) -> Self {
        Self { usd: coverage.and_then(|c| c.estimated_usd), agy: coverage, partial: coverage.is_some_and(|c| c.unknown > 0), codex: None }
    }
}

#[derive(Default)]
struct EstimateTotal {
    usd: Option<f64>,
    codex: Option<CostCoverage>,
    agy: Option<CostCoverage>,
    missing: usize,
    partial: bool,
}

impl EstimateTotal {
    fn add(&mut self, estimate: Estimate) {
        if let Some(usd) = estimate.usd {
            *self.usd.get_or_insert(0.0) += usd;
        } else {
            self.missing += 1;
        }
        if let Some(codex) = estimate.codex {
            self.codex.get_or_insert_with(CostCoverage::default).add(codex);
        }
        if let Some(agy) = estimate.agy {
            self.agy.get_or_insert_with(CostCoverage::default).add(agy);
        }
        self.partial |= estimate.partial;
    }

    /// `with_agy`: agy is in scope, its calls are counted (none counted: no part).
    fn text(&self, amount: &str, with_agy: bool) -> String {
        let coverage = self.codex.map(|c| format!(" · Codex responses: {} complete / {} partial / {} unknown", c.complete, c.partial, c.unknown)).unwrap_or_default();
        let agy = self.agy.filter(|_| with_agy).map(|c| format!(" · agy calls: {} priced / {} unpriced", c.complete, c.unknown)).unwrap_or_default();
        format!("{amount} · {} sessions without an estimate{coverage}{agy}", self.missing)
    }
}

pub(crate) fn estimate_text(usd: Option<f64>, partial: bool) -> String {
    match usd {
        Some(usd) if partial => partial_cost(usd, 0.01, fmt_usd),
        Some(usd) => fmt_usd(usd),
        None => "—".into(),
    }
}

fn cost_meta(args: &CostArgs, scope: SourceScope, total: usize, shown: usize, target: Option<&str>) -> Value {
    json!({"command":"cost","query":args.id,"provider":scope.provider.map(Provider::as_str),
        "total":total,"shown":shown,"target_model":target})
}

fn cost_row(s: &SessionSummary, catalog: &ModelCatalog, actual: Estimate, predicted: Estimate, included: bool) -> Value {
    json!({
        "session_id":s.id.native(), "provider":s.id.provider().as_str(), "title":title(s),
        "project":project_name(s), "project_path":s.project_path, "model":session_model(s),
        "context_ratio":s.context_ratio(catalog), "updated_at":(s.updated_at != 0).then(|| rfc3339(s.updated_at)).flatten(),
        "estimated_usd":actual.usd, "client_recorded_usd":s.total_cost_usd, "codex_coverage":actual.codex,
        "as_estimated_usd":predicted.usd, "as_codex_coverage":predicted.codex, "included_in_totals":included,
        "partial":actual.partial,"as_partial":predicted.partial,
    })
}
