//! `session`: one session's card, for agents: what it was about, where it ran, how big it got,
//! and how to resume it.

use std::collections::BTreeMap;
use std::io::Write;
use std::time::Instant;

use agent_session_core::claude::clean::one_line;
use agent_session_core::claude::model_catalog::ModelCatalog;
use agent_session_core::codex::conversation;
use agent_session_core::cost::session_model;
use agent_session_core::format::{fmt_datetime, fmt_tokens, fmt_usd};
use agent_session_core::model::{CodexCall, CodexTokens, Provider, Reader, SessionSummary};
use agent_session_core::pricing::{agy_window, context_window};
use agent_session_core::search::sessions::{last_prompt, turn_count};
use agent_session_core::session::{SessionKind, files_touched};
use anyhow::Result;
use clap::Args;
use serde_json::{Map, Value, json};

use crate::agent::{ProviderArgs, SourceScope, favorite_copy_only, json_prompt, plural, project_name, resolve_id, rfc3339, session_cost_text, title, transcript_path, usage};
use crate::App;

/// Characters of a prompt in text output.
const PROMPT_LEN: usize = 300;
const TOOLS_SHOWN: usize = 8;
const FILES_SHOWN: usize = 10;
const NONE: &str = "—";

#[derive(Args)]
pub struct SessionArgs {
    #[command(flatten)]
    source: ProviderArgs,
    /// Full session ID or a unique prefix
    #[arg(value_name = "ID")]
    id: String,
    /// JSON output
    #[arg(long)]
    json: bool,
    /// Do not refresh the index first
    #[arg(long)]
    no_scan: bool,
}

/// What the card shows beyond the index row.
struct Card {
    turns: u32,
    /// The last prompt with text (see `last_prompt`); from `history.jsonl` for a history-only
    /// session, which has no prompt rows.
    last_prompt: Option<String>,
    /// Context window of the model of the last main-thread call.
    window: Option<u64>,
    favorite_copy: bool,
    codex_tokens: Option<CodexCardTokens>,
    codex_tools: Option<BTreeMap<String, u32>>,
}

impl App {
    pub(crate) fn session_card(&mut self, args: SessionArgs) -> Result<()> {
        let json = args.json;
        let result = self.session_card_inner(&args);
        self.fail_as_json(json, result)
    }

    fn session_card_inner(&mut self, args: &SessionArgs) -> Result<()> {
        let started = Instant::now();
        // an empty prefix would match every session (an unset shell variable, say)
        if args.id.trim().is_empty() {
            return Err(usage("ID is empty"));
        }
        let (db, refresh) = self.open_db_refreshed(!args.no_scan)?;
        let scope = args.source.scope(&db)?;
        let candidates = db.find_by_prefix_in(scope.provider, &args.id)?;
        let s = resolve_id(&args.id, candidates, scope.show_provider, scope.show_agy)?;
        let codex = s.id.provider() == Provider::Codex;
        let card = Card {
            turns: turn_count(&db, &s.id)?,
            last_prompt: match s.id.provider() {
                Provider::Agy => last_prompt(&db, &s.id)?.or_else(|| s.last_prompt.clone()),
                _ if s.history_only() => s.last_prompt.clone(),
                _ => last_prompt(&db, &s.id)?,
            },
            window: match s.id.provider() {
                Provider::Codex => s.codex_context_window,
                Provider::Agy => s.context_model.as_deref().and_then(agy_window),
                Provider::Claude => {
                    let catalog = ModelCatalog::load(&self.claude);
                    s.context_model.as_deref().and_then(|m| context_window(&catalog, m))
                }
            },
            favorite_copy: match s.id.provider() {
                Provider::Codex => s.locator().snapshot().is_some() && s.history_view().is_some_and(|view| {
                    !agent_session_core::codex::snapshot::original_exists(&self.codex, &view)
                }),
                Provider::Agy => s.locator().snapshot().is_some_and(|snap| {
                    !agent_session_core::agy::snapshot::original_exists(&self.agy, snap, &s.id)
                }),
                Provider::Claude => favorite_copy_only(&s, &self.claude),
            },
            codex_tokens: if codex { Some(CodexCardTokens::from_calls(&db.codex_counted_calls(&s.id)?)) } else { None },
            codex_tools: s.history_view().and_then(|view| conversation::tool_counts(&self.codex, &view).ok()),
        };
        match args.json {
            true => {
                let mut meta = json!({ "command": "session", "query": args.id, "index_refresh": refresh.as_str(), "elapsed_ms": started.elapsed().as_millis() });
                scope.json_meta(&mut meta, None);
                let session = self.card_json(&s, &card, scope);
                self.write_json(&json!({ "meta": meta, "session": session }))
            }
            false => self.card_text(&s, &card, scope),
        }
    }

    fn card_text(&mut self, s: &SessionSummary, card: &Card, scope: SourceScope) -> Result<()> {
        let prompt = |p: Option<&str>| p.map(str::trim).filter(|p| !p.is_empty()).map_or(NONE.to_string(), |p| one_line(p, PROMPT_LEN));
        let or_none = |v: Option<&str>| v.filter(|v| !v.is_empty()).unwrap_or(NONE).to_string();
        let mut rows: Vec<(&str, String)> = vec![
            ("title", title(s).unwrap_or_else(|| NONE.into())),
            ("first prompt", prompt(Some(&s.first_prompt))),
            ("last prompt", prompt(card.last_prompt.as_deref())),
            ("project", or_none(s.project_path.as_deref())),
            ("cwd", or_none(s.cwd.as_deref())),
            ("branch", or_none(s.git_branch.as_deref())),
            ("kind", SessionKind::of(s).as_str().into()),
            ("favorite", if s.favorite { "yes" } else { "no" }.into()),
            ("started", s.started_at.map_or(NONE.into(), |ms| fmt_datetime(Some(ms)))),
            ("updated", updated_at(s).map_or(NONE.into(), |ms| fmt_datetime(Some(ms)))),
            ("turns", format!("{} ({})", card.turns, plural(s.user_msg_count as usize, "prompt", "prompts"))),
            ("tools", tools_text(s, card)),
            ("files", files_text(s)),
            ("cost", cost_text(s)),
            ("tokens", card.codex_tokens.as_ref().map_or_else(|| tokens_text(s), CodexCardTokens::text)),
            ("context", context_text(s, card.window)),
            ("models", models_text(s)),
            ("subagents", s.subagent_count.to_string()),
        ];
        let transcript = match transcript_path(s) {
            Some(path) => {
                let size = transcript_bytes(s).map(|b| format!(" ({})", byte_size(b))).unwrap_or_default();
                let copy = if card.favorite_copy { " (favorite copy)" } else { "" };
                format!("{}{size}{copy}", path.display())
            }
            None if s.history_view().is_some() => "Codex history database".into(),
            None if s.locator().reader() == Reader::AgyHistory => {
                let why = s.locator().unreadable_reason().unwrap_or_else(|| "no transcript log".into());
                format!("none ({why}; only follow-up prompts in history.jsonl)")
            }
            None if let Some(why) = s.locator().unreadable_reason() => format!("none ({why})"),
            None => "none (history only)".into(),
        };
        rows.push(("transcript", transcript));
        rows.push(("resume", self.resume_text(s)));
        writeln!(self.out, "{}{}{}", self.pal.bold, scope.id_line(&s.id), self.pal.reset)?;
        for (label, value) in rows {
            writeln!(self.out, "  {:<14}{value}", format!("{label}:"))?;
        }
        Ok(())
    }

    fn card_json(&self, s: &SessionSummary, card: &Card, scope: SourceScope) -> Value {
        let tools = tools_by_use(s, card).map(|tools| {
            tools.into_iter().map(|(name, count)| (name.to_string(), count.into())).collect::<Map<_, _>>()
        });
        let mut value = json!({
            "session_id": s.id.native(),
            "title": title(s),
            "first_prompt": json_prompt(Some(&s.first_prompt)),
            "last_prompt": json_prompt(card.last_prompt.as_deref()),
            "project": project_name(s),
            "project_path": s.project_path,
            "cwd": s.cwd,
            "branch": s.git_branch.as_deref().filter(|b| !b.is_empty()),
            "kind": SessionKind::of(s).as_str(),
            "favorite": s.favorite,
            "started_at": s.started_at.and_then(rfc3339),
            "updated_at": updated_at(s).and_then(rfc3339),
            "turns": card.turns,
            "prompts": s.user_msg_count,
            "tools": tools,
            "files": files_touched(s),
            "cost_usd": s.cost_usd,
            "recorded_cost_usd": s.total_cost_usd,
            "tokens": card.codex_tokens.as_ref().map_or_else(|| tokens_json(s), CodexCardTokens::json),
            "context": { "last": s.context_tokens, "peak": s.context_peak, "window": card.window },
            "main_model": session_model(s),
            "models": models(s),
            "subagents": s.subagent_count,
            "transcript": transcript_path(s).map(|p| p.display().to_string()),
            "transcript_bytes": transcript_bytes(s),
            "favorite_copy": card.favorite_copy,
            "resume": self.resume(s).ok(),
        });
        scope.json_provider(&mut value, &s.id);
        match s.id.provider() {
            Provider::Codex => {
                value["cost_coverage"] = json!(s.codex_usage.as_ref().map(|u| u.cost));
                value["client_total_tokens"] = json!(s.codex.as_ref().and_then(|thread| thread.tokens_used));
            }
            Provider::Agy => {
                let coverage = (!s.model_usage.is_empty()).then(|| agent_session_core::cost::agy_coverage(&s.model_usage));
                value["cost_coverage"] = json!(coverage);
            }
            Provider::Claude => {}
        }
        value
    }
}

fn transcript_bytes(s: &SessionSummary) -> Option<u64> {
    s.file_size.filter(|_| (!s.history_only() || s.locator().agy_log().is_some()) && s.locator().snapshot().is_none())
}

fn updated_at(s: &SessionSummary) -> Option<i64> {
    (s.id.provider() == Provider::Claude || s.updated_at > 0).then_some(s.updated_at)
}

fn tokens_json(s: &SessionSummary) -> Value {
    if s.id.provider() == Provider::Agy && s.model_usage.is_empty() && s.input_tokens_total() == 0 && s.tokens_out == 0 {
        return json!({
            "input": Value::Null,
            "output": Value::Null,
            "cache_read": Value::Null,
            "cache_write": Value::Null,
            "hit_rate": Value::Null,
        });
    }
    json!({
        "input": s.tokens_in,
        "output": s.tokens_out,
        "cache_read": s.tokens_cache_read,
        "cache_write": s.tokens_cache_write,
        "hit_rate": s.cache_hit_ratio(),
    })
}

/// Totals whose components were reported by every counted Codex response.
#[derive(Default)]
struct CodexCardTokens {
    input: Option<u64>,
    output: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
    input_total: Option<u64>,
    input_split: bool,
}

impl CodexCardTokens {
    fn from_calls(calls: &[CodexCall]) -> Self {
        if calls.is_empty() {
            return Self::default();
        }
        let sum = |field: fn(&CodexTokens) -> Option<u64>| {
            calls.iter().try_fold(0_u64, |total, call| total.checked_add(field(&call.tokens)?))
        };
        let input_split = calls.iter().all(|call| call.tokens.input_splits());
        let input_total = sum(|t| t.input);
        Self {
            input: if input_split { sum(CodexTokens::normal_input) } else { input_total },
            output: sum(|t| t.output),
            cache_read: if input_split { sum(|t| t.cached) } else { None },
            cache_write: if input_split { sum(|t| t.cache_write) } else { None },
            input_total,
            input_split,
        }
    }

    fn json(&self) -> Value {
        let hit_rate = self.cache_read.zip(self.input_total.filter(|n| *n > 0)).map(|(read, total)| read as f64 / total as f64);
        json!({ "input": self.input, "output": self.output, "cache_read": self.cache_read, "cache_write": self.cache_write, "hit_rate": hit_rate })
    }

    fn text(&self) -> String {
        let tokens = |n: Option<u64>| n.map_or_else(|| NONE.into(), fmt_tokens);
        if self.input.is_none() && self.output.is_none() && self.cache_read.is_none() && self.cache_write.is_none() {
            return NONE.into();
        }
        if !self.input_split {
            return format!("input total {} · out {} · cache split {NONE}", tokens(self.input), tokens(self.output));
        }
        let mut text = format!("in {} · out {} · cache read {} · cache write {}",
            tokens(self.input), tokens(self.output), tokens(self.cache_read), tokens(self.cache_write));
        if let Some((read, total)) = self.cache_read.zip(self.input_total.filter(|n| *n > 0)) {
            let pm = (u128::from(read) * 1000 / u128::from(total)) as u64;
            text.push_str(&format!(" · hit {}", crate::agent::percent_text(pm)));
        }
        text
    }
}

/// Calls per tool, most used first, then by name.
fn tools_by_use<'a>(s: &'a SessionSummary, card: &'a Card) -> Option<Vec<(&'a str, u32)>> {
    let counts = match s.id.provider() {
        Provider::Claude => &s.tool_counts,
        Provider::Codex => card.codex_tools.as_ref()?,
        Provider::Agy if s.locator().agy_log().is_some() => &s.tool_counts,
        Provider::Agy => return None,
    };
    let mut tools: Vec<_> = counts.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    tools.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    Some(tools)
}

fn tools_text(s: &SessionSummary, card: &Card) -> String {
    let Some(tools) = tools_by_use(s, card) else { return NONE.into() };
    if tools.is_empty() {
        return if matches!(s.id.provider(), Provider::Codex | Provider::Agy) { "0 calls" } else { NONE }.into();
    }
    let named: Vec<String> = tools.iter().take(TOOLS_SHOWN).map(|(name, n)| format!("{name} {n}")).collect();
    let mut text = named.join(" · ");
    if tools.len() > TOOLS_SHOWN {
        text.push_str(&format!(" (+{} more)", tools.len() - TOOLS_SHOWN));
    }
    text
}

fn files_text(s: &SessionSummary) -> String {
    let files = files_touched(s);
    if files.is_empty() {
        return NONE.into();
    }
    let mut text = format!("{} changed: {}", files.len(), files.iter().take(FILES_SHOWN).cloned().collect::<Vec<_>>().join(", "));
    if files.len() > FILES_SHOWN {
        text.push_str(&format!(" (+{} more)", files.len() - FILES_SHOWN));
    }
    text
}

fn cost_text(s: &SessionSummary) -> String {
    let mut text = session_cost_text(s).unwrap_or_else(|| NONE.into());
    if let Some(recorded) = s.total_cost_usd {
        text.push_str(&format!(" (Claude Code recorded {})", fmt_usd(recorded)));
    }
    text
}

/// Cache reads over all input, per mille rounded down, as the app's detail panel.
fn tokens_text(s: &SessionSummary) -> String {
    let total = s.input_tokens_total();
    if total == 0 && s.tokens_out == 0 {
        return NONE.into();
    }
    let t = fmt_tokens;
    let mut text = if s.id.provider() == Provider::Agy {
        format!("in {} · out {} · cache read {}", t(s.tokens_in), t(s.tokens_out), t(s.tokens_cache_read))
    } else {
        format!(
            "in {} · out {} · cache read {} · cache write {}",
            t(s.tokens_in),
            t(s.tokens_out),
            t(s.tokens_cache_read),
            t(s.tokens_cache_write)
        )
    };
    if total > 0 {
        let pm = s.tokens_cache_read * 1000 / total;
        text.push_str(&format!(" · hit {}", crate::agent::percent_text(pm)));
    }
    text
}

fn context_text(s: &SessionSummary, window: Option<u64>) -> String {
    let Some(last) = s.context_tokens else { return NONE.into() };
    let mut text = fmt_tokens(last);
    if let Some(window) = window.filter(|w| *w > 0) {
        let ratio = last as f64 / window as f64;
        let pct = if ratio < 0.01 { "<1%".to_string() } else { format!("{:.0}%", ratio * 100.0) };
        text.push_str(&format!(" / {} ({pct})", fmt_tokens(window)));
    }
    text.push_str(" at the end");
    if let Some(peak) = s.context_peak {
        text.push_str(&format!(" · peak {}", fmt_tokens(peak)));
    }
    text
}

/// Every model the session used, sorted, the main one included.
fn models(s: &SessionSummary) -> Vec<String> {
    let mut models: Vec<String> = s.models.iter().cloned().collect();
    models.extend(s.model_usage.iter().map(|u| u.model.clone()));
    if let Some(usage) = &s.codex_usage {
        models.extend(usage.models.iter().filter_map(|u| u.model.clone()));
    }
    models.retain(|m| !m.is_empty());
    models.sort();
    models.dedup();
    models
}

/// The main model first, marked, then the others.
fn models_text(s: &SessionSummary) -> String {
    let main = session_model(s);
    let mut parts: Vec<String> = main.map(|m| format!("{m} (main)")).into_iter().collect();
    parts.extend(models(s).into_iter().filter(|m| Some(m.as_str()) != main));
    if parts.is_empty() { NONE.into() } else { parts.join(", ") }
}

/// `185 B`, `11.9 KB`, `2.1 MB`, `1.0 GB` (powers of 1024).
fn byte_size(bytes: u64) -> String {
    let mut n = bytes as f64;
    for unit in ["B", "KB", "MB"] {
        if n < 1024.0 {
            return if unit == "B" { format!("{bytes} B") } else { format!("{n:.1} {unit}") };
        }
        n /= 1024.0;
    }
    format!("{n:.1} GB")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_sizes_use_powers_of_1024() {
        assert_eq!(byte_size(185), "185 B");
        assert_eq!(byte_size(12_186), "11.9 KB");
        assert_eq!(byte_size(2_202_009), "2.1 MB");
        assert_eq!(byte_size(1 << 30), "1.0 GB");
    }
}
