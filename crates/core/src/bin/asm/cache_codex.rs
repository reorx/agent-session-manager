//! Codex statistics use rollout calls and P3's continuity observations.
use std::collections::{BTreeMap, HashMap};

use agent_session_core::codex::cache::{CacheCall, CacheContext};
use agent_session_core::cost::codex_call_cost;
use agent_session_core::index::Db;
use agent_session_core::model::{CodexCall, CostCoverage, SessionId};
use chrono::{Local, TimeZone};

use super::*;

#[derive(Default)]
pub(super) struct CodexCache {
    pub totals: CodexStats,
    pub sessions: HashMap<SessionId, CodexStats>,
    groups: BTreeMap<Option<String>, CodexStats>,
    details: Vec<CacheCall>,
}

#[derive(Default)]
pub(super) struct CodexStats {
    pub calls: u64,
    complete_inputs: u64,
    pub input: Option<u64>,
    cached: Option<u64>,
    comparable_pairs: u64,
    read_drops: u64,
    /// What these calls cost at OpenAI prices (`asm cache --sort cost`).
    pub cost: CostCoverage,
}

impl CodexStats {
    fn add(&mut self, call: &CodexCall, comparable: bool, dropped: bool) {
        let add = |total: &mut Option<u64>, tokens: Option<u64>| {
            if let Some(tokens) = tokens {
                let known = total.get_or_insert(0);
                *known = known.saturating_add(tokens);
            }
        };
        self.calls += 1;
        self.cost.record(codex_call_cost(call).1);
        self.complete_inputs += u64::from(call.tokens.input_splits());
        add(&mut self.input, call.tokens.input);
        add(&mut self.cached, call.tokens.cache_read_tokens());
        self.comparable_pairs += u64::from(comparable);
        self.read_drops += u64::from(dropped);
    }

    pub fn hit_rate(&self) -> Option<f64> {
        if self.complete_inputs != self.calls {
            return None;
        }
        Some(self.cached? as f64 / self.input.filter(|n| *n > 0)? as f64)
    }

    pub fn json(&self) -> Value {
        json!({"calls":self.calls,"complete_inputs":self.complete_inputs,"input_tokens":self.input,
            "cached_tokens":self.cached,"hit_rate":self.hit_rate(),"comparable_pairs":self.comparable_pairs,
            "read_drops":(self.comparable_pairs > 0).then_some(self.read_drops)})
    }
}

impl CodexCache {
    pub fn query(db: &Db, q: &CacheQuery, sessions: &[SessionSummary], detail: bool) -> Result<Self> {
        let mut data = Self::default();
        for s in sessions.iter().filter(|s| s.id.provider() == Provider::Codex) {
            let calls = db.codex_cache(&s.id)?;
            for c in &calls {
                data.visit(q, s, &c.call, c.comparable, c.dropped.is_some());
            }
            if detail {
                data.details = calls;
            } else {
                for call in db.codex_retained_child_calls(&s.id)? {
                    data.visit(q, s, &call, false, false);
                }
            }
        }
        Ok(data)
    }

    fn visit(&mut self, q: &CacheQuery, s: &SessionSummary, call: &CodexCall, comparable: bool, dropped: bool) {
        let ts = (call.ts != 0).then_some(call.ts);
        let model = call.model.as_deref().map(normalize);
        if !q.since_ms.is_none_or(|since| ts.is_some_and(|ts| ts >= since))
            || !q.until_ms.is_none_or(|until| ts.is_some_and(|ts| ts < until))
            || !q.model.as_deref().is_none_or(|want| model == Some(want))
        {
            return;
        }
        self.totals.add(call, comparable, dropped);
        self.sessions.entry(s.id.clone()).or_default().add(call, comparable, dropped);
        if let Some(by) = q.group {
            let key = match by {
                CacheGroup::Day => ts.and_then(|ts| Local.timestamp_millis_opt(ts).single()).map(|dt| dt.format("%Y-%m-%d").to_string()),
                CacheGroup::Project => Some(s.project_path.as_deref().unwrap_or(&s.project_key).to_owned()),
                CacheGroup::Model => model.map(str::to_owned),
            };
            self.groups.entry(key).or_default().add(call, comparable, dropped);
        }
    }

    pub fn json(&self, show_calls: bool) -> Value {
        let groups: Vec<_> = self.groups.range(Some(String::new())..).chain(self.groups.get_key_value(&None))
            .map(|(key, stats)| json!({"key":key,"stats":stats.json()})).collect();
        let drops: Vec<_> = self.details.iter().enumerate().filter(|(_, c)| c.dropped.is_some())
            .map(|(i, c)| {
                let nearby: Vec<_> = i.checked_sub(1).into_iter().chain([i + 1])
                    .filter_map(|neighbor| self.details.get(neighbor))
                    .filter(|neighbor| neighbor.call.seq.abs_diff(c.call.seq) == 1 && neighbor.context != CacheContext::default())
                    .map(|neighbor| json!({"thread_call":thread_call(neighbor),"context":neighbor.context}))
                    .collect();
                let mut drop = call_json(c);
                drop["nearby_observations"] = json!(nearby);
                drop
            }).collect();
        let calls: Vec<_> = self.details.iter().filter(|_| show_calls).map(call_json).collect();
        json!({"totals":self.totals.json(),"groups":groups,"read_drops":drops,"calls":calls})
    }
}

fn thread_call(c: &CacheCall) -> u64 {
    u64::from(c.call.seq) + 1
}

fn call_json(c: &CacheCall) -> Value {
    let call = &c.call;
    json!({"thread_id":call.thread_id,"response_id":call.response_id,"seq":call.seq,"thread_call":thread_call(c),"turn_id":call.turn_id,
        "time":(call.ts != 0).then(|| rfc3339(call.ts)).flatten(),"model":call.model,"tokens":call.tokens,
        "comparable":c.comparable,"dropped":c.dropped,"context":c.context})
}

fn context_labels(context: &Value) -> impl Iterator<Item = &'static str> + '_ {
    [("compacted", "context compacted"), ("model_changed", "model changed"), ("rolled_back", "thread rolled back")]
        .into_iter().filter_map(|(key, label)| (context[key] == true).then_some(label))
}

fn known_tokens(v: &Value, partial: bool) -> String {
    match v.as_u64() {
        Some(n) if partial => format!("≥{}", commas(n)),
        Some(n) => commas(n),
        None => "—".into(),
    }
}

pub(super) fn metrics(s: &Value) -> String {
    let partial = s["complete_inputs"] != s["calls"];
    format!("hit {} · {} read / {} input · {} complete inputs / {} calls · read drops {} ({} comparable pairs)",
        percent(s["hit_rate"].as_f64()), known_tokens(&s["cached_tokens"], partial), known_tokens(&s["input_tokens"], partial),
        count(&s["complete_inputs"]), count(&s["calls"]), count(&s["read_drops"]), count(&s["comparable_pairs"]))
}

impl App {
    pub(super) fn codex_cache_text(&mut self, value: &Value) -> Result<()> {
        writeln!(self.out, "Codex · {}", metrics(&value["totals"]))?;
        for g in value["groups"].as_array().unwrap() {
            writeln!(self.out, "Codex · {} · {}", string(&g["key"]), metrics(&g["stats"]))?;
        }
        for c in value["read_drops"].as_array().unwrap() {
            writeln!(self.out, "thread call {} · turn {} · {} · {} · cache read drop · {} fewer tokens · cause unknown",
                c["thread_call"], string(&c["turn_id"]), time(&c["time"]), string(&c["model"]), count(&c["dropped"]))?;
            for observation in c["nearby_observations"].as_array().unwrap() {
                let labels = context_labels(&observation["context"]).collect::<Vec<_>>().join(" · ");
                writeln!(self.out, "  before thread call {} · {labels}", observation["thread_call"])?;
            }
        }
        for c in value["calls"].as_array().unwrap() {
            write!(self.out, "thread call {} · {} · turn {} · {} · {} · prompt {} · read {} · written {}",
                c["thread_call"], time(&c["time"]), string(&c["turn_id"]), string(&c["model"]), string(&c["response_id"]),
                count(&c["tokens"]["input"]), count(&c["tokens"]["cached"]), count(&c["tokens"]["cache_write"]))?;
            for label in context_labels(&c["context"]) {
                write!(self.out, " · {label} before this call")?;
            }
            writeln!(self.out)?;
        }
        Ok(())
    }
}
