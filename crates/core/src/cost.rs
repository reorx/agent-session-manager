//! Cost analysis: what a session would have cost had its main model been another one. The
//! session's grouped usage (`SessionSummary::model_usage`) is re-priced with the same token
//! counts; only the main model's calls switch, every other model keeps its own price.

use std::collections::BTreeMap;

use crate::model::{CodexCall, CodexModelUsage, CodexSessionCost, CostCoverage, ModelUsage, Provider, SessionSummary, Tokens};
use crate::pricing::{CodexCostLines, CostLines, PromptTier, openai_price, price, price_codex_as_claude, price_openai_tokens, price_tokens};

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
        if let (Some(actual), Some(price)) = (&mut c.actual, &source_price) {
            actual.add(&price_tokens(price, &group.tokens, group.fast, group.long_prompt));
        }
        c.predicted.add(&price_tokens(&target_price, &group.tokens, group.fast, group.long_prompt));
    }
    Some(c)
}

/// A group at its own model's price, from its tokens (equal to the stored cost).
fn group_cost(group: &ModelUsage) -> Option<f64> {
    Some(price_tokens(&price(&group.model)?, &group.tokens, group.fast, group.long_prompt).total())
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

/// What one agy call costs at its model's API price; `None` when its model has none or is not
/// known. The one place agy's usage is priced (`index::agy_usage`): P3 prices no agy model yet
/// (agy names carry an effort suffix `pricing::price` does not take off), so every agy call is
/// unpriced until agy-p3-price.
pub fn agy_call_cost(call: &crate::model::AgyCall) -> Option<f64> {
    let model = call.model.as_deref()?;
    let tokens = Tokens { input: call.input, cache_read: call.cache_read, output: call.output, ..Default::default() };
    let price = price(model)?;
    Some(price_tokens(&price, &tokens, false, call.input_total() > crate::pricing::LONG_PROMPT).total())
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

/// The model shown for a session, using the best available facts for its provider.
pub fn session_model(s: &SessionSummary) -> Option<&str> {
    match s.id.provider() {
        Provider::Claude => primary_model(&s.model_usage),
        Provider::Codex => s.codex_usage.as_deref().and_then(CodexSessionCost::display_model)
            .and_then(|model| model.model.as_deref())
            .or_else(|| s.models.iter().next().map(String::as_str)),
        Provider::Agy => s.models.iter().next().map(String::as_str),
    }
}
