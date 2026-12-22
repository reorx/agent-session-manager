//! Cost analysis: what a session would have cost had its main model been another one. The
//! session's grouped usage (`SessionSummary::model_usage`) is re-priced with the same token
//! counts; only the main model's calls switch, every other model keeps its own price.

use std::collections::BTreeMap;

use crate::model::{AgyCall, CodexCall, CodexModelUsage, CodexSessionCost, CostCoverage, ModelUsage, Provider, SessionSummary, Tokens};
use crate::pricing::{
    CodexCostLines, CostLines, PromptTier, agy_base_model, agy_long_prompt, agy_price, openai_price, price, price_codex_as_claude,
    price_openai_tokens, price_tokens,
};

/// A model of the session other than the main one, priced as it ran.
#[derive(Clone, Debug, PartialEq)]
pub struct OtherModel {
    pub model: String,
    pub responses: u64,
    /// `None` when the model has no price.
    pub cost_usd: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Comparison {
    /// The main model (`primary_model`).
    pub source: String,
    pub target: String,
    /// Calls of the main model, and how many of them ran in fast mode or had a long prompt.
    pub responses: u64,
    pub fast_responses: u64,
    pub long_prompt_responses: u64,
    /// Tokens of the main model's calls.
    pub tokens: Tokens,
    /// The main model's calls at its own price; `None` when it has no price.
    pub actual: Option<CostLines>,
    /// The same calls at the target's price.
    pub predicted: CostLines,
    pub others: Vec<OtherModel>,
    /// What the other models cost, in both totals.
    pub others_usd: f64,
}

impl Comparison {
    pub fn actual_total(&self) -> Option<f64> {
        Some(self.actual?.total() + self.others_usd)
    }

    pub fn predicted_total(&self) -> f64 {
        self.predicted.total() + self.others_usd
    }
}

/// The model that cost the most (one without a price counts as free); a tie goes to the one
/// with more calls.
pub fn primary_model(usage: &[ModelUsage]) -> Option<&str> {
    let mut by_model: Vec<(&str, f64, u64)> = Vec::new();
    for group in usage {
        match by_model.iter_mut().find(|(model, ..)| *model == group.model) {
            Some((_, usd, calls)) => {
                *usd += group_cost(group).unwrap_or(0.0);
                *calls += group.responses;
            }
            None => by_model.push((&group.model, group_cost(group).unwrap_or(0.0), group.responses)),
        }
    }
    by_model.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(a.2.cmp(&b.2))).map(|(model, ..)| model)
}

/// The session priced as it ran next to the same calls with `target` as the main model.
/// `None` when the session made no API call or `target` has no price.
pub fn compare(usage: &[ModelUsage], target: &str) -> Option<Comparison> {
    let target_price = price(target)?;
    let source = primary_model(usage)?.to_string();
    let source_price = price(&source);
    let mut c = Comparison {
        source,
        target: target.to_string(),
        responses: 0,
        fast_responses: 0,
        long_prompt_responses: 0,
        tokens: Tokens::default(),
        actual: source_price.map(|_| CostLines::default()),
        predicted: CostLines::default(),
        others: Vec::new(),
        others_usd: 0.0,
    };
    for group in usage {
        if group.model != c.source {
            add_other(&mut c, group);
            continue;
        }
        c.responses += group.responses;
        c.fast_responses += if group.fast { group.responses } else { 0 };
        c.long_prompt_responses += if group.long_prompt { group.responses } else { 0 };
        c.tokens.add(&group.tokens);
        if let (Some(actual), Some(price)) = (&mut c.actual, source_price.and_then(|p| p.for_speed(group.fast))) {
            actual.add(&price_tokens(&price, &group.tokens, group.fast, group.long_prompt));
        } else { c.actual = None; }
        c.predicted.add(&price_tokens(&target_price.for_speed(group.fast)?, &group.tokens, group.fast, group.long_prompt));
    }
    Some(c)
}

/// A group at its own model's price, from its tokens (equal to the stored cost).
fn group_cost(group: &ModelUsage) -> Option<f64> {
    Some(price_tokens(&price(&group.model)?.for_speed(group.fast)?, &group.tokens, group.fast, group.long_prompt).total())
}

fn add_other(c: &mut Comparison, group: &ModelUsage) {
    let usd = group_cost(group);
    c.others_usd += usd.unwrap_or(0.0);
    match c.others.iter_mut().find(|o| o.model == group.model) {
        Some(other) => {
            other.responses += group.responses;
            if let Some(usd) = usd {
                *other.cost_usd.get_or_insert(0.0) += usd;
            }
        }
        None => c.others.push(OtherModel { model: group.model.clone(), responses: group.responses, cost_usd: usd }),
    }
}

/// What one agy call costs at its model's API price (`pricing::agy_price`, by the base name, at
/// the model's own long-prompt tier); `None` when its model has none or is not known, never $0
/// for that. The one place agy's usage is priced (`index::agy_usage` sums it into the rows and
/// their groups).
pub fn agy_call_cost(call: &AgyCall) -> Option<f64> {
    agy_cost_as(call, call.model.as_deref()?)
}

/// An agy call at `model`'s price and tier (its own model's, or a comparison's target's).
fn agy_cost_as(call: &AgyCall, model: &str) -> Option<f64> {
    let price = agy_price(model)?;
    let tokens = Tokens { input: call.input, cache_read: call.cache_read, output: call.output, ..Default::default() };
    Some(price_tokens(&price, &tokens, false, agy_long_prompt(model, call.input_total())).total())
}

/// An agy call's share of a coverage: a priced model prices all of it (its three counts are all
/// there: a missing one is 0), so a call is complete or unknown, never partly priced.
pub(crate) fn agy_call_coverage(usd: Option<f64>) -> CostCoverage {
    CostCoverage { estimated_usd: usd, complete: u64::from(usd.is_some()), partial: 0, unknown: u64::from(usd.is_none()) }
}

/// What an agy row's groups (`SessionSummary::model_usage`, each one model's calls, its cost
/// `None` when the model has no price) cover: the estimate of the priced calls and how many calls
/// have no price. `complete_usd` is the whole cost only when every call is priced.
pub fn agy_coverage(groups: &[ModelUsage]) -> CostCoverage {
    let mut coverage = CostCoverage::default();
    for group in groups {
        let (priced, n) = (group.cost_usd.is_some(), group.responses);
        coverage.add(CostCoverage {
            estimated_usd: group.cost_usd,
            complete: if priced { n } else { 0 },
            partial: 0,
            unknown: if priced { 0 } else { n },
        });
    }
    coverage
}

/// An agy comparison: the main model (a base name) as `target`, as Codex's (`CodexComparison`).
pub type AgyComparison = CodexComparison;

/// Reprice the main model's calls of an agy session as `target` (a Claude id, a Gemini base name
/// of `pricing::GEMINI_MODELS`; an effort suffix comes off). Pass the counted calls
/// (`Db::agy_counted_calls`: the row's own and its subagents'). The main model is the base model
/// with the largest known cost (its effort levels together), more calls breaking a tie; each of
/// its calls is priced at the target's own tier (a Neon prompt past 100,000 pays Haiku 5.5's long
/// rates). A target without a price leaves those calls unknown; every other call keeps its price,
/// or stays unknown, on both sides, so either side can be an estimated subtotal (Codex's rule).
/// `None` when no call has a price.
pub fn compare_agy(calls: &[AgyCall], target: &str) -> Option<AgyComparison> {
    let mut by_model: Vec<(&str, f64, u64)> = Vec::new();
    for call in calls {
        let (Some(model), Some(usd)) = (call.model.as_deref(), agy_call_cost(call)) else { continue };
        let base = agy_base_model(model);
        match by_model.iter_mut().find(|(m, ..)| *m == base) {
            Some((_, total, n)) => (*total, *n) = (*total + usd, *n + 1),
            None => by_model.push((base, usd, 1)),
        }
    }
    let (source, ..) = by_model.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(a.2.cmp(&b.2)))?;
    let (mut actual, mut predicted, mut switched) = (CostCoverage::default(), CostCoverage::default(), 0);
    for call in calls {
        let own = agy_call_cost(call);
        actual.add(agy_call_coverage(own));
        let main = call.model.as_deref().is_some_and(|m| agy_base_model(m) == source);
        switched += u64::from(main);
        predicted.add(agy_call_coverage(if main { agy_cost_as(call, target) } else { own }));
    }
    Some(AgyComparison { source: source.to_string(), target: target.to_string(), switched_responses: switched, actual, predicted })
}

/// The price and tier of one observed Codex call under its own model provider.
pub fn codex_call_cost(call: &CodexCall) -> (PromptTier, CodexCostLines) {
    let Some(price) = call.model.as_deref().and_then(|model| openai_price(call.model_provider.as_deref(), model)) else {
        return (PromptTier::Unknown, CodexCostLines::default());
    };
    (price.tier(call.tokens.input), price_openai_tokens(price, &call.tokens, None))
}

pub fn codex_session_cost(calls: &[CodexCall]) -> CodexSessionCost {
    let mut session = CodexSessionCost::default();
    let mut models = BTreeMap::new();
    for call in calls {
        let key = (call.model.as_deref(), call.model_provider.as_deref());
        let model = models.entry(key).or_insert_with(|| CodexModelUsage {
            model: call.model.clone(),
            model_provider: call.model_provider.clone(),
            ..Default::default()
        });
        let (tier, lines) = codex_call_cost(call);
        model.totals.record(&call.tokens, lines);
        model.tiers.entry(tier).or_default().record(&call.tokens, lines);
        session.cost.record(lines);
    }
    session.models = models.into_values().collect();
    session
}

impl CodexSessionCost {
    /// The model with the largest known cost, with response count breaking ties.
    pub fn primary_model(&self) -> Option<&CodexModelUsage> {
        self.models.iter().filter(|m| m.totals.cost.estimated_usd.is_some()).max_by(|a, b| {
            a.totals.cost.estimated_usd.unwrap_or_default().total_cmp(&b.totals.cost.estimated_usd.unwrap_or_default())
                .then(a.totals.responses.cmp(&b.totals.responses))
        })
    }

    /// Also gives a named model to show when every cost is unknown.
    pub fn display_model(&self) -> Option<&CodexModelUsage> {
        self.primary_model().or_else(|| self.models.iter().filter(|m| m.model.is_some()).max_by_key(|m| m.totals.responses))
    }
}

/// The main model's calls of a session priced as `target`, over its calls (Codex's,
/// `compare_codex`, and agy's, `compare_agy`): both sides with how many calls they cover.
#[derive(Clone, Debug, PartialEq)]
pub struct CodexComparison {
    pub source: String,
    pub target: String,
    pub switched_responses: u64,
    pub actual: CostCoverage,
    pub predicted: CostCoverage,
}

/// Reprice just the primary model's calls. Pass the counted calls (including the owner's
/// subagents) so each prompt is classified against the target's threshold. An unknown target
/// leaves the switched calls unpriced. Other calls keep their original known amount and coverage.
pub fn compare_codex(calls: &[CodexCall], target: &str) -> Option<CodexComparison> {
    let session = codex_session_cost(calls);
    let main = session.primary_model()?;
    let target_openai = openai_price(Some("openai"), target);
    let target_claude = price(target);
    let mut predicted = CostCoverage::default();
    for call in calls {
        let lines = if call.model == main.model && call.model_provider == main.model_provider {
            match (target_openai, target_claude) {
                (Some(rate), _) => price_openai_tokens(rate, &call.tokens, None),
                (None, Some(rate)) => price_codex_as_claude(rate, &call.tokens),
                _ => CodexCostLines::default(),
            }
        } else {
            codex_call_cost(call).1
        };
        predicted.record(lines);
    }
    Some(CodexComparison {
        source: main.model.clone()?,
        target: target.to_string(),
        switched_responses: main.totals.responses,
        actual: session.cost,
        predicted,
    })
}

/// An agy row's main model: the base name (`pricing::agy_base_model`, its effort levels
/// together) with the largest known cost, more calls breaking a tie (`compare_agy`'s rule); the
/// one `asm` and the app show (through `session_model`), the Cost tab's comparison source
/// whenever a call is priced.
pub fn agy_primary_model(usage: &[ModelUsage]) -> Option<&str> {
    // (base name, known cost, priced, calls): a priced model beats an unpriced one at the same
    // known cost (a $0 call), as `compare_agy`'s source, which counts priced calls only
    let mut by_model: Vec<(&str, f64, bool, u64)> = Vec::new();
    for group in usage.iter().filter(|g| !g.model.is_empty()) {
        let base = agy_base_model(&group.model);
        let usd = group.cost_usd.unwrap_or(0.0);
        match by_model.iter_mut().find(|(m, ..)| *m == base) {
            Some((_, total, priced, n)) => (*total, *priced, *n) = (*total + usd, *priced || group.cost_usd.is_some(), *n + group.responses),
            None => by_model.push((base, usd, group.cost_usd.is_some(), group.responses)),
        }
    }
    by_model.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(a.2.cmp(&b.2)).then(a.3.cmp(&b.3))).map(|(model, ..)| model)
}

/// The model shown for a session, using the best available facts for its provider.
pub fn session_model(s: &SessionSummary) -> Option<&str> {
    match s.id.provider() {
        Provider::Claude => primary_model(&s.model_usage),
        Provider::Codex => s.codex_usage.as_deref().and_then(CodexSessionCost::display_model)
            .and_then(|model| model.model.as_deref())
            .or_else(|| s.models.iter().next().map(String::as_str)),
        Provider::Agy => agy_primary_model(&s.model_usage)
            .or_else(|| s.models.iter().find(|m| !m.is_empty()).map(|m| agy_base_model(m))),
    }
}
