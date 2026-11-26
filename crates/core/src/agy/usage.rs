//! What an agy log tells of usage (plan `2026-11-24-agy-integration`, P3 `usage-cache.md` §1;
//! documented in `kb/docs/agy-session-data-format.md` §7): each `PLANNER_RESPONSE` is one model
//! response, `(conversation, step_index)` its key, `created_at` its time.
//!
//! - `input_tokens` is the input not read from the cache, `cache_read_tokens` what was read from
//!   it (the call's whole input is their sum), `output_tokens` the output; agy writes no cache
//!   write. A field the record lacks (or of another type, or a count past 2^40: Codex's cap,
//!   `transcript::MAX_COUNT`) is 0.
//! - A response with none of the three fields tells no usage, one without a `step_index` has no
//!   key to count it once by: neither is a call. Both are counted (`CallCounts`).
//! - `"model": null` and no `model` key keep the tokens; the model is not known.
//!
//! The index reads the calls in the same pass over the log as its message rows
//! (`index::agy_transcript`); `index::agy_usage` writes them.

use serde::{Deserialize, Serialize};

use super::transcript::{Line, LineKind};
use crate::model::AgyCall;

/// The responses of a log that are no call, as far as it was read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallCounts {
    /// Calls read.
    pub calls: u32,
    /// `PLANNER_RESPONSE`s without a `step_index` (with usage).
    pub unkeyed: u32,
    /// `PLANNER_RESPONSE`s with none of the token fields.
    pub without_usage: u32,
}

impl CallCounts {
    /// Read `line` of `conversation`'s log, after `turns` `USER_INPUT`s: its call, if it is one.
    pub fn line(&mut self, line: &Line, conversation: &str, turns: u32) -> Option<AgyCall> {
        let call = call(line, conversation, turns);
        match (&line.kind, &call) {
            (_, Some(_)) => self.calls += 1,
            (LineKind::Planner, None) if !has_usage(line) => self.without_usage += 1,
            (LineKind::Planner, None) => self.unkeyed += 1,
            _ => {}
        }
        call
    }
}

/// The call `line` is (a `PLANNER_RESPONSE` with a step and usage), after `turns` inputs.
pub fn call(line: &Line, conversation: &str, turns: u32) -> Option<AgyCall> {
    if line.kind != LineKind::Planner || !has_usage(line) {
        return None;
    }
    Some(AgyCall {
        conversation_id: conversation.to_string(),
        step_index: line.step?,
        turn: (turns > 0).then_some(turns),
        ts: line.ts.unwrap_or(0),
        model: line.model.clone(),
        input: line.input_tokens.unwrap_or(0),
        cache_read: line.cache_read_tokens.unwrap_or(0),
        output: line.output_tokens.unwrap_or(0),
    })
}

fn has_usage(line: &Line) -> bool {
    line.input_tokens.is_some() || line.cache_read_tokens.is_some() || line.output_tokens.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Line {
        Line::parse(json.as_bytes()).unwrap()
    }

    #[test]
    fn a_response_s_usage_is_its_uncached_input_cache_read_and_output() {
        let line = parse(
            r#"{"step_index":5,"type":"PLANNER_RESPONSE","created_at":"2026-11-20T04:10:30Z","model":"claude-opus-5-5-high","input_tokens":300,"cache_read_tokens":1700,"output_tokens":80}"#,
        );
        let call = call(&line, "c", 2).unwrap();
        assert_eq!(
            call,
            AgyCall {
                conversation_id: "c".into(),
                step_index: 5,
                turn: Some(2),
                ts: 1_795_147_830_000,
                model: Some("claude-opus-5-5-high".into()),
                input: 300,
                cache_read: 1700,
                output: 80,
            }
        );
        assert_eq!(call.input_total(), 2000);
    }

    #[test]
    fn an_unknown_model_keeps_the_tokens_and_a_missing_field_is_zero() {
        for json in [
            r#"{"step_index":7,"type":"PLANNER_RESPONSE","model":null,"input_tokens":50,"output_tokens":20}"#,
            r#"{"step_index":7,"type":"PLANNER_RESPONSE","input_tokens":50,"cache_read_tokens":"many","output_tokens":20}"#,
        ] {
            let call = call(&parse(json), "c", 0).unwrap();
            assert_eq!((call.model, call.turn, call.ts), (None, None, 0), "{json}");
            assert_eq!((call.input, call.cache_read, call.output), (50, 0, 20), "{json}");
        }
    }

    #[test]
    fn a_response_without_usage_or_a_step_is_no_call_and_is_counted() {
        let mut counts = CallCounts::default();
        for json in [
            r#"{"step_index":8,"type":"PLANNER_RESPONSE","model":"m","content":"x"}"#,
            r#"{"type":"PLANNER_RESPONSE","model":"m","input_tokens":1}"#,
            r#"{"step_index":9,"type":"GENERIC","input_tokens":1}"#,
            r#"{"step_index":10,"type":"PLANNER_RESPONSE","output_tokens":0}"#,
        ] {
            counts.line(&parse(json), "c", 1);
        }
        assert_eq!(counts, CallCounts { calls: 1, unkeyed: 1, without_usage: 1 });
    }

    /// Codex's cap: a count past 2^40 is the field missing (2^40 itself is a count); a response
    /// with no count left tells no usage.
    #[test]
    fn a_count_past_two_to_the_forty_is_the_field_missing() {
        let max = 1u64 << 40;
        let kept = parse(&format!(
            r#"{{"step_index":5,"type":"PLANNER_RESPONSE","input_tokens":{max},"cache_read_tokens":{},"output_tokens":{}}}"#,
            max + 1,
            i64::MAX
        ));
        let mut counts = CallCounts::default();
        let c = counts.line(&kept, "c", 1).unwrap();
        assert_eq!((c.input, c.cache_read, c.output), (max, 0, 0));
        let none = parse(&format!(r#"{{"step_index":6,"type":"PLANNER_RESPONSE","input_tokens":{},"output_tokens":{}}}"#, max + 1, u64::MAX));
        assert_eq!(counts.line(&none, "c", 1), None);
        assert_eq!(counts, CallCounts { calls: 1, unkeyed: 0, without_usage: 1 });
    }
}
