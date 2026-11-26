//! Source-aware cost output. The original Claude text format is in cost.rs.
use serde_json::{Value, json};

use agent_session_core::claude::paths::home_dir;
use agent_session_core::cost::{compare_codex, session_model};
use agent_session_core::format::partial_cost;
use agent_session_core::model::CostCoverage;
use agent_session_core::pricing::openai_price;
use agent_session_core::search::sessions::{ProjectMatcher, SessionFilter, select_sessions};

use super::*;
use crate::agent::{SourceScope, current_dir_for, rfc3339, title};
use crate::old::ProjectNotFound;

impl App {
    pub(super) fn cost_sources(&mut self, db: &Db, catalog: &ModelCatalog, args: &CostArgs, scope: SourceScope) -> Result<()> {
        let mut sessions = self.cost_sessions(db, args, scope)?;
        if args.windows {
            let before = sessions.len();
            sessions.retain(|s| s.id.provider() == Provider::Claude);
            if before != sessions.len() || scope.provider == Some(Provider::Codex) {
                writeln!(self.out, "{} Codex sessions skipped (window comparison is available for Claude)", before - sessions.len())?;
            }
            if scope.provider != Some(Provider::Codex) {
                self.compare_windows(&sessions, catalog, args.limit)?;
            }
            return Ok(());
        }
        let target = args.as_model.as_deref().map(|name| {
            resolve(name).or_else(|| openai_price(Some("openai"), name).map(|_| name.to_owned()))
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
            }
            if i < args.limit {
                results.push(cost_row(s, catalog, actual, predicted, included));
            }
        }
        if args.json {
            return self.write_json(&json!({
                "meta":cost_meta(args, scope, sessions.len(), results.len(), target.as_deref()),
                "totals":{
                    "estimated_usd":totals.usd, "as_estimated_usd":predicted_totals.usd,
                    "codex_coverage":totals.codex, "as_codex_coverage":predicted_totals.codex,
                    "partial":totals.partial, "as_partial":predicted_totals.partial,
                    "sessions_without_estimate":totals.missing,
                    "as_sessions_without_estimate":target.as_ref().map(|_| predicted_totals.missing),
                },
                "results":results
            }));
        }
        self.cost_sources_text(&results, &totals, &predicted_totals, target.as_deref(), sessions.len())
    }

    fn cost_sessions(&self, db: &Db, args: &CostArgs, scope: SourceScope) -> Result<Vec<SessionSummary>> {
        let since = args.since.and_then(local_midnight);
        let until = args.until.and_then(|d| d.succ_opt()).and_then(local_midnight);
        let project = args.project.as_deref();
        let mut sessions = if let Some(id) = &args.id {
            let candidates: Vec<_> = db.find_by_prefix_in(scope.provider, id)?.into_iter().filter(|s| s.id.provider() != Provider::Agy).collect();
            vec![resolve_id(id, candidates, scope.show_provider, false)?]
        } else {
            db.list_sessions(&ListFilter { provider: scope.provider, since_ms: since, until_ms: until, ..Default::default() })?
                .into_iter()
                .filter(|s| s.id.provider() != Provider::Agy)
                .collect()
        };
        if let Some(project) = project {
            let codex_ids = if scope.provider != Some(Provider::Claude) {
                let cwd = current_dir_for(&[project.to_owned()])?;
                select_sessions(db, &SessionFilter {
                    provider: Some(Provider::Codex),
                    projects: vec![ProjectMatcher::parse(project, &cwd, &home_dir())],
                    ..Default::default()
                })?.into_iter().map(|s| s.id).collect::<std::collections::HashSet<_>>()
            } else {
                Default::default()
            };
            let claude_keys = if scope.provider != Some(Provider::Codex) {
                match self.resolve_project_keys(project, db) {
                    Ok(keys) => keys,
                    Err(error) if error.is::<ProjectNotFound>() && !codex_ids.is_empty() => Vec::new(),
                    Err(error) => return Err(error),
                }
            } else {
                anyhow::ensure!(!codex_ids.is_empty(), "no Codex project matches '{project}'");
                Vec::new()
            };
            sessions.retain(|s| match s.id.provider() {
                Provider::Claude => s.encoded_dir.as_ref().is_some_and(|key| claude_keys.contains(key)),
                Provider::Codex => codex_ids.contains(&s.id),
                Provider::Agy => false,
            });
        }
        let claude_model = args.model.as_deref().map(claude_id);
        sessions.retain(|s| {
            let model = match s.id.provider() {
                Provider::Claude => claude_model.as_deref(),
                Provider::Codex | Provider::Agy => args.model.as_deref(),
            };
            let model_matches = model.is_none_or(|want| session_model(s).is_some_and(|m| normalize(m) == normalize(want)));
            let has_date = s.id.provider() == Provider::Claude || s.updated_at > 0 || (since.is_none() && until.is_none());
            model_matches && has_date && since.is_none_or(|ts| s.updated_at >= ts) && until.is_none_or(|ts| s.updated_at < ts)
        });
        Ok(sessions)
    }

    fn cost_sources_text(&mut self, rows: &[Value], totals: &EstimateTotal, predicted: &EstimateTotal, target: Option<&str>, count: usize) -> Result<()> {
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
            let recorded = row["client_recorded_usd"].as_f64().map(|usd| format!(" · CC {}", fmt_usd(usd))).unwrap_or_default();
            writeln!(self.out, "{actual}{alternate}{recorded} · Ctx {ctx} · {} · {} · {} · {} · {} · {}{coverage}{unavailable}{owner}",
                label("provider"), label("session_id"), label("updated_at"), label("model"), label("project"), label("title"))?;
        }
        let shown = if rows.len() < count { format!(" (top {} shown)", rows.len()) } else { String::new() };
        writeln!(self.out, "\n{count} sessions · estimated {}{shown}", totals.text(&estimate(totals.usd, totals.partial)))?;
        if let Some(target) = target {
            writeln!(self.out, "as {target}: {}", predicted.text(&estimate(predicted.usd, predicted.partial)))?;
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
        writeln!(self.out, "{matched} sessions with both an API estimate and a recorded cost")?;
        writeln!(self.out, "{missing_recorded} without a recorded cost (Codex supplies none) · {zero_recorded} with a recorded cost of $0.00 · {missing_estimate} without an API estimate")?;
        writeln!(self.out, "total: {} API estimate vs {} recorded", estimate_text(estimated, false), estimate_text(recorded, false))?;
        for (s, e, c) in pairs.into_iter().take(args.limit) {
            writeln!(self.out, "  {} vs {}  {}  {}", fmt_usd(e), fmt_usd(c), scope.id_line(&s.id), project_name(s))?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct Estimate {
    usd: Option<f64>,
    codex: Option<CostCoverage>,
    partial: bool,
}

impl Estimate {
    fn actual(s: &SessionSummary) -> Self {
        if s.id.provider() == Provider::Codex {
            return Self::from_codex(s, s.codex_usage.as_ref().map(|u| u.cost));
        }
        Self { usd: s.cost_usd, partial: !s.unpriced_models.is_empty(), codex: None }
    }

    fn predicted(db: &Db, s: &SessionSummary, target: &str) -> Result<Self> {
        match s.id.provider() {
            Provider::Claude => Ok(compare(&s.model_usage, target).map_or_else(Self::default, |c| Self {
                usd: Some(c.predicted_total()), codex: None, partial: c.others.iter().any(|m| m.cost_usd.is_none()),
            })),
            Provider::Codex if s.codex_usage.as_ref().is_some_and(|u| u.primary_model().is_some()) => {
                Ok(Self::from_codex(s, compare_codex(&db.codex_counted_calls(&s.id)?, target).map(|c| c.predicted)))
            }
            Provider::Codex => {
                Ok(Self::from_codex(s, s.codex_usage.as_ref().map(|usage| CostCoverage {
                    unknown: usage.cost.complete + usage.cost.partial + usage.cost.unknown, ..Default::default()
                })))
            }
            Provider::Agy => Ok(Self::default()),
        }
    }

    fn from_codex(s: &SessionSummary, coverage: Option<CostCoverage>) -> Self {
        Self { usd: coverage.and_then(|c| c.estimated_usd), codex: coverage,
            partial: s.has_codex_client_total() || coverage.is_some_and(|c| c.partial > 0 || c.unknown > 0) }
    }
}

#[derive(Default)]
struct EstimateTotal {
    usd: Option<f64>,
    codex: Option<CostCoverage>,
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
        self.partial |= estimate.partial;
    }

    fn text(&self, amount: &str) -> String {
        let coverage = self.codex.map(|c| format!(" · Codex responses: {} complete / {} partial / {} unknown", c.complete, c.partial, c.unknown)).unwrap_or_default();
        format!("{amount} · {} sessions without an estimate{coverage}", self.missing)
    }
}

fn estimate_text(usd: Option<f64>, partial: bool) -> String {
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
