//! What keep-warm turns did: the `[asm keep-warm]` prompts of the week, each matched to the
//! first main-thread response that came within 120 seconds. Net saving is the 1-hour cache write
//! of what that response read, which the user's next turn did not have to make, less what the
//! response cost.

use std::collections::{HashMap, HashSet};

use super::load::{ClaudeResponse, KEEP_WARM_REACH_MS};
use crate::model::Tokens;
use crate::pricing::{self, LONG_PROMPT};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Found {
    pub calls: u64,
    pub cost: f64,
    pub saved: f64,
    /// Answers by a model without a price: not in `cost` or `saved`.
    pub unpriced: u64,
}

pub(crate) fn find(prompts: &[(String, i64)], responses: &HashMap<String, Vec<ClaudeResponse>>) -> Found {
    let mut found = Found::default();
    // two prompts answered by one response count it once
    let mut counted: HashSet<(&str, i64)> = HashSet::new();
    for (session, asked) in prompts {
        let Some(answer) = responses.get(session).and_then(|list| {
            list.iter().filter(|r| r.ts >= *asked && r.ts <= asked + KEEP_WARM_REACH_MS).min_by_key(|r| r.ts)
        }) else {
            continue;
        };
        if !counted.insert((session, answer.ts)) {
            continue;
        }
        found.calls += 1;
        let Some(price) = pricing::price(&answer.model).and_then(|p| p.for_speed(answer.fast)) else {
            found.unpriced += 1;
            continue;
        };
        let long = answer.tokens.input_total() > LONG_PROMPT;
        let cost = pricing::price_tokens(&price, &answer.tokens, answer.fast, long).total();
        let rewrite = Tokens { cache_write_1h: answer.tokens.cache_read, ..Default::default() };
        found.cost += cost;
        found.saved += pricing::price_tokens(&price, &rewrite, answer.fast, long).cache_write_1h - cost;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(ts: i64, read: u64) -> ClaudeResponse {
        let tokens = Tokens { cache_read: read, output: 10, ..Default::default() };
        ClaudeResponse { ts, model: "claude-opus-5-5".into(), tokens, fast: false }
    }

    #[test]
    fn a_prompt_takes_the_first_response_within_two_minutes_once() {
        let responses = HashMap::from([("s".to_string(), vec![response(200_000, 1), response(1_000, 100_000)])]);
        let prompts = |ts: &[i64]| ts.iter().map(|&t| ("s".to_string(), t)).collect::<Vec<_>>();
        let one = find(&prompts(&[0]), &responses);
        assert_eq!(one.calls, 1);
        // 100k read × $0.20 + 10 out × $20, against writing 100k for an hour at $8
        let cost = 100_000.0 * 0.20 / 1e6 + 10.0 * 20.0 / 1e6;
        assert!((one.cost - cost).abs() < 1e-12);
        assert!((one.saved - (0.8 - cost)).abs() < 1e-12);
        assert_eq!(find(&prompts(&[0, 500]), &responses).calls, 1);
        // a response before the prompt, or more than 120 s after it, is not its answer
        assert_eq!(find(&prompts(&[1_001]), &responses).calls, 0);
        assert_eq!(find(&prompts(&[80_000]), &responses).calls, 1);
        assert_eq!(find(&[("other".to_string(), 0)], &responses), Found::default());
    }
}
