//! agy statistics: the totals, groups and ranking from core's `CacheReport::agy`
//! (`Db::query_cache`), one conversation's read drops and calls from `Db::agy_cache`, the same
//! diagnosis its turn cards show. agy logs cache reads only: no rebuild, no rebuild cost, no cause
//! but a model change.
use agent_session_core::agy::cache::{AgyCache, CacheCall, DropCause};

use super::*;

/// `detail`: the conversation asked for by ID (`None` in the overview).
pub(super) fn json(report: &ReadDropReport, detail: Option<&AgyCache>, show_calls: bool) -> Value {
    let groups: Vec<_> = report.groups.range(Some(String::new())..).chain(report.groups.get_key_value(&None))
        .map(|(key, s)| json!({"key":key,"stats":stats_json(s)})).collect();
    let calls = detail.map(|d| d.calls.as_slice()).unwrap_or_default();
    let drops: Vec<_> = calls.iter().enumerate().filter(|(_, c)| c.dropped.is_some()).map(|(i, c)| {
        // the model changes one call away (before the call before it, or before the next one)
        let nearby: Vec<_> = i.checked_sub(1).into_iter().chain([i + 1])
            .filter_map(|n| calls.get(n).map(|neighbor| (n, neighbor)))
            .filter_map(|(n, neighbor)| neighbor.model_changed_from.as_ref().map(|from| {
                json!({"conversation_call":n + 1,"model_changed_from":from,"model":neighbor.call.model})
            }))
            .collect();
        let mut drop = call_json(i, c);
        drop["nearby_observations"] = json!(nearby);
        drop
    }).collect();
    let calls: Vec<_> = calls.iter().enumerate().filter(|_| show_calls).map(|(i, c)| call_json(i, c)).collect();
    json!({"totals":stats_json(&report.totals),"groups":groups,"main":detail.map(|d| d.main),"read_drops":drops,"calls":calls})
}

pub(super) fn stats_json(s: &ReadDropStats) -> Value {
    serde_json::to_value(s).expect("agy cache statistics serialize")
}

/// `i`: its place among the conversation's calls in step order.
fn call_json(i: usize, c: &CacheCall) -> Value {
    let call = &c.call;
    let cause = c.drop_cause().map(|cause| match cause {
        DropCause::ModelSwitch => "model_switch",
        DropCause::Unknown => "unknown",
    });
    json!({"conversation_id":call.conversation_id,"step_index":call.step_index,"conversation_call":i + 1,"turn":call.turn,
        "time":(call.ts != 0).then(|| rfc3339(call.ts)).flatten(),"model":call.model,
        "tokens":{"input":call.input,"cache_read":call.cache_read,"output":call.output},
        "comparable":c.comparable,"dropped":c.dropped,"cause":cause,"model_changed_from":c.model_changed_from})
}

/// Without a call (a `--model` agy never ran), nothing was read or input: `—`, as Codex writes it.
pub(super) fn metrics(s: &Value) -> String {
    let switches = s["model_switch_drops"].as_u64().unwrap_or(0);
    let after = if switches > 0 { format!(" · {} after a model change", commas(switches)) } else { String::new() };
    let calls = s["calls"].as_u64().unwrap_or(0);
    let tokens = |v: &Value| if calls == 0 { "—".into() } else { count(v) };
    format!("hit {} · {} read / {} input · {} · read drops {} ({}){after}",
        percent(s["hit_rate"].as_f64()), tokens(&s["cache_read_tokens"]), tokens(&s["input_tokens"]),
        counted(calls, "call", "calls"), count(&s["read_drops"]),
        counted(s["comparable_pairs"].as_u64().unwrap_or(0), "comparable pair", "comparable pairs"))
}

impl App {
    pub(super) fn agy_cache_text(&mut self, v: &Value) -> Result<()> {
        let label = match v["main"].as_bool() {
            None => "agy",
            Some(true) => "agy · main conversation",
            Some(false) => "agy · subagent conversation, not compared",
        };
        writeln!(self.out, "{label} · {}", metrics(&v["totals"]))?;
        for g in v["groups"].as_array().unwrap() {
            writeln!(self.out, "agy · {} · {}", string(&g["key"]), metrics(&g["stats"]))?;
        }
        for d in v["read_drops"].as_array().unwrap() {
            let cause = match d["cause"].as_str() {
                Some("model_switch") => format!("after a model change from {}", string(&d["model_changed_from"])),
                _ => "cause unknown".into(),
            };
            writeln!(self.out, "conversation call {} · turn {} · step {} · {} · {} · cache read drop · {} fewer tokens · {cause}",
                d["conversation_call"], number(&d["turn"]), d["step_index"], time(&d["time"]), string(&d["model"]), count(&d["dropped"]))?;
            for o in d["nearby_observations"].as_array().unwrap() {
                writeln!(self.out, "  before conversation call {} · model changed from {} to {}",
                    o["conversation_call"], string(&o["model_changed_from"]), string(&o["model"]))?;
            }
        }
        for c in v["calls"].as_array().unwrap() {
            let t = &c["tokens"];
            write!(self.out, "conversation call {} · {} · turn {} · step {} · {} · uncached {} · read {} · output {}",
                c["conversation_call"], time(&c["time"]), number(&c["turn"]), c["step_index"], string(&c["model"]),
                count(&t["input"]), count(&t["cache_read"]), count(&t["output"]))?;
            if !c["model_changed_from"].is_null() {
                write!(self.out, " · model changed from {} before this call", string(&c["model_changed_from"]))?;
            }
            if !c["dropped"].is_null() {
                write!(self.out, " · cache read drop")?;
            }
            writeln!(self.out)?;
        }
        Ok(())
    }
}
