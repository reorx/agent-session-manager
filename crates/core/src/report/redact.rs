//! Making a report safe to hand on: project names and session titles replaced and session ids
//! removed (`redact`), and every dollar amount removed (`hide_cost`). Both change the report's structure, so what is
//! written to a file never holds what they removed.

use std::collections::HashMap;

use super::summary;
use super::types::WeeklyReport;

const UNKNOWN: &str = "Unknown";

/// Apply what is asked for; applying it again changes nothing.
pub fn apply_redaction(report: &mut WeeklyReport, redact: bool, hide_cost: bool) {
    if redact {
        redact_names(report);
        report.redacted = true;
    }
    if hide_cost {
        hide_amounts(report);
        report.hide_cost = true;
    }
    if redact || hide_cost {
        let mut persona = std::mem::take(&mut report.persona);
        summary::fill(&mut persona, report);
        report.persona = persona;
    }
}

/// `A` … `Z`, `AA`, `AB` …
fn letters(mut n: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.push(b'A' + (n % 26) as u8);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    out.reverse();
    String::from_utf8(out).expect("ascii")
}

fn redact_names(report: &mut WeeklyReport) {
    let named: Vec<&String> = report.project_order.iter().filter(|name| *name != UNKNOWN).collect();
    let labels: HashMap<String, String> =
        named.into_iter().enumerate().map(|(i, name)| (name.clone(), format!("Project {}", letters(i)))).collect();
    // a name the order lacks (none should be) gets a label that says nothing either
    let project = |name: &mut String| {
        if name != UNKNOWN {
            *name = labels.get(name.as_str()).cloned().unwrap_or_else(|| "Project".into());
        }
    };
    // one number per session, wherever it is listed: its title, and an id that still tells it
    // apart from the others
    let mut numbers: HashMap<(String, String), usize> = HashMap::new();
    let mut session = |provider: &str, id: &mut String, short_id: &mut String, title: &mut String| {
        let next = numbers.len() + 1;
        let n = *numbers.entry((provider.to_string(), id.clone())).or_insert(next);
        *title = format!("会话 {n}");
        *id = format!("session-{n}");
        short_id.clear();
    };

    for p in &mut report.projects {
        project(&mut p.name);
    }
    let lists = &mut report.sessions;
    for list in [
        &mut lists.most_expensive,
        &mut lists.longest_span,
        &mut lists.deepest_grind,
        &mut lists.lowest_hit_rate,
        &mut lists.highest_non_cache,
    ] {
        for s in list {
            project(&mut s.project);
            session(&s.provider, &mut s.id, &mut s.short_id, &mut s.title);
        }
    }
    for s in &mut lists.top_rebuild_bleeders {
        project(&mut s.project);
        session(&s.provider, &mut s.id, &mut s.short_id, &mut s.title);
    }
    if let Some(night) = &mut report.rhythm.latest_night {
        project(&mut night.project);
        session(&night.provider, &mut night.id, &mut night.short_id, &mut night.title);
    }
    for name in &mut report.project_order {
        project(name);
    }
}

fn hide_amounts(report: &mut WeeklyReport) {
    let o = &mut report.overview;
    (o.total_cost, o.total_saved, o.prev_same_cost, o.prev_full_cost) = (None, None, None, None);
    o.partial_amounts.clear();
    for p in &mut report.providers {
        (p.cost, p.saved) = (None, None);
        p.partial_amounts.clear();
    }
    for d in &mut report.days {
        (d.cost, d.claude, d.codex, d.agy) = (None, None, None, None);
        d.partial_amounts.clear();
    }
    for p in &mut report.projects {
        (p.cost, p.claude, p.codex, p.agy) = (None, None, None, None);
        for s in &mut p.model_segments {
            s.cost = None;
            s.partial_amounts.clear();
        }
        p.partial_amounts.clear();
    }
    for m in &mut report.models {
        m.cost = None;
        m.partial_amounts.clear();
    }
    let lists = &mut report.sessions;
    for list in [
        &mut lists.most_expensive,
        &mut lists.longest_span,
        &mut lists.deepest_grind,
        &mut lists.lowest_hit_rate,
        &mut lists.highest_non_cache,
    ] {
        for s in list {
            (s.cost, s.uncached_cost, s.saved) = (None, None, None);
            s.partial_amounts.clear();
        }
    }
    for s in &mut lists.top_rebuild_bleeders {
        (s.rebuild_cost, s.session_cost) = (None, None);
        s.partial_amounts.clear();
    }
    let cache = &mut report.cache_anatomy;
    cache.rebuild_cost = None;
    cache.partial_amounts.clear();
    for c in &mut cache.causes {
        c.cost = None;
        c.partial_amounts.clear();
    }
    let warm = &mut cache.keep_warm;
    (warm.cost_usd, warm.saved_usd, warm.idle_bleed_cost) = (None, None, None);
    warm.partial_amounts.clear();
    let r = &mut report.rhythm;
    (r.peak_cost, r.morning_peak_cost, r.evening_peak_cost, r.quiet_cost, r.late_night_cost) = (None, None, None, None, None);
    r.partial_amounts.clear();
    for h in &mut r.hours {
        h.cost = None;
        h.partial_amounts.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::testing::Rng;
    use crate::report::types::*;

    /// Every dollar field of the fixture holds this.
    const MONEY: f64 = 91_234.57;
    const SENTINEL: &str = "91234.57";

    struct Names {
        projects: Vec<String>,
        titles: Vec<String>,
    }

    /// A report with every list filled and every money field set; every struct is written out in
    /// full so that a new field cannot be added without deciding what redaction does with it.
    fn report(names: &Names) -> WeeklyReport {
        let money = Some(MONEY);
        let session = |i: usize| SessionRecord { partial_amounts: vec!["cost"],
            provider: "claude".into(),
            provider_name: "Claude Code".into(),
            id: format!("ZQID-{i}-full"),
            short_id: format!("ZQID-{i}"),
            project: names.projects[i % names.projects.len()].clone(),
            title: names.titles[i % names.titles.len()].clone(),
            cost: money,
            uncached_cost: money,
            uncached_share: Some(1.0),
            saved: money,
            calls: 3,
            hit_rate: Some(2.0),
            span_hours: 1.0,
            active_mins: 9,
            main_model: Some("Opus 5.5".into()),
            tools: Some(1),
            lines_added: Some(2),
            lines_removed: Some(3),
            start_str: "12/02 06:45".into(),
            end_str: "12/03 06:45".into(),
        };
        let list = || (0..4).map(session).collect::<Vec<_>>();
        let mut report = WeeklyReport {
            schema_version: SCHEMA_VERSION,
            meta: Meta { iso_week: "2026-W49".into(), week_start: "2026-11-30".into(), week_end: "2026-12-04".into(), ..Default::default() },
            overview: Overview { partial_amounts: vec!["cost"],
                total_cost: money,
                total_saved: money,
                total_tokens: 1234,
                input_tokens: 1,
                cache_write_tokens: 2,
                cache_read_tokens: 3,
                output_tokens: 4,
                total_calls: 7,
                total_sessions: 4,
                total_projects: names.projects.len() as u64,
                active_providers_count: 1,
                hit_rate: Some(97.9),
                prev_same_cost: money,
                prev_full_cost: money,
                wow_cost_pct: Some(17.1),
                wow_calls_pct: Some(1.0),
                wow_tokens_pct: Some(2.0),
                top3_projects_share: Some(77.7),
                unpriced_calls: 0,
                partial_calls: 0,
            },
            time_and_leverage: TimeAndLeverage {
                leverage: 4.49,
                wall_longest_provider: Some("Claude Code".into()),
                agent_hours_longest_provider: Some("Claude Code".into()),
                ..Default::default()
            },
            providers: vec![ProviderStats { partial_amounts: vec!["cost"],
                key: "claude".into(),
                name: "Claude Code".into(),
                cost: money,
                cost_share: Some(100.0),
                calls: 7,
                calls_share: 100.0,
                sessions: 4,
                sessions_share: 100.0,
                wall_hours: 1.0,
                agent_hours: 2.0,
                hit_rate: Some(97.9),
                saved: money,
                tokens: 1234,
                output_tokens: 4,
            }],
            days: vec![DayStats { partial_amounts: vec!["cost"],
                date: "2026-11-30".into(),
                label: "11/30".into(),
                weekday: "周一".into(),
                cost: money,
                claude: money,
                codex: money,
                agy: money,
                calls: 7,
                cost_share: Some(100.0),
                claude_share: Some(100.0),
                codex_share: Some(0.0),
                agy_share: Some(0.0),
                future: false,
            }],
            projects: names
                .projects
                .iter()
                .map(|name| ProjectStats { partial_amounts: vec!["cost"],
                    name: name.clone(),
                    cost: money,
                    share: Some(50.0),
                    calls: 1,
                    sessions: 1,
                    tokens: 1,
                    claude: money,
                    codex: money,
                    agy: money,
                    model_segments: vec![Segment { partial_amounts: vec!["cost"], label: "Opus 5.5".into(), color: "#000".into(), cost: money, pct: 100.0 }],
                })
                .collect(),
            project_model_legend: vec![],
            other_models: vec![],
            models: vec![ModelStats { partial_amounts: vec!["cost"],
                provider: "claude".into(),
                provider_name: "Claude Code".into(),
                model_key: "claude-opus-5-5".into(),
                label: "Opus 5.5".into(),
                cost: money,
                cost_share: Some(100.0),
                calls: 7,
                calls_share: 100.0,
                tokens: 1,
                output_tokens: 1,
            }],
            sessions: SessionLists {
                most_expensive: list(),
                longest_span: list(),
                deepest_grind: list(),
                lowest_hit_rate: list(),
                highest_non_cache: list(),
                top_rebuild_bleeders: vec![RebuildSession { partial_amounts: vec!["cost"],
                    provider: "claude".into(),
                    provider_name: "Claude Code".into(),
                    id: "ZQID-1-full".into(),
                    short_id: "ZQID-b1".into(),
                    project: names.projects[0].clone(),
                    title: names.titles[1 % names.titles.len()].clone(),
                    rebuild_cost: money,
                    rebuilds: 2,
                    unpriced_rebuilds: 0,
                    dropped: 3,
                    causes: vec!["idle".into()],
                    cause_labels: vec!["超时失温".into()],
                    session_cost: money,
                    hit_rate: Some(1.0),
                }],
            },
            cache_anatomy: CacheAnatomy { partial_amounts: vec!["cost"],
                rebuild_count: 2,
                rebuild_cost: money,
                rebuild_dropped: 3,
                unpriced_rebuilds: 0,
                causes: vec![CauseStats { partial_amounts: vec!["cost"], cause: "idle".into(), label: "超时失温".into(), count: 2, dropped: 3, written: 4, cost: money, cost_share: Some(100.0) }],
                keep_warm: KeepWarm { partial_amounts: vec!["cost"], calls: 1, cost_usd: money, saved_usd: money, idle_bleed_count: 2, idle_bleed_cost: money },
            },
            rhythm: Rhythm { partial_amounts: vec!["cost"],
                hours: vec![HourStats { partial_amounts: vec!["cost"], hour: 10, calls: 7, cost: money, cost_share: Some(100.0) }],
                peak_hour: Some("10:00".into()),
                peak_cost: money,
                morning_peak_hour: Some("10:00".into()),
                morning_peak_cost: money,
                evening_peak_hour: None,
                evening_peak_cost: money,
                quiet_hour: Some("03:00".into()),
                quiet_cost: money,
                late_night_calls: 1,
                late_night_cost: money,
                latest_night: Some(LatestNight {
                    time_str: "12/02 03:40".into(),
                    hour_min: "03:40".into(),
                    weekday: "周三".into(),
                    provider: "claude".into(),
                    provider_name: "Claude Code".into(),
                    project: names.projects[names.projects.len() - 1].clone(),
                    title: names.titles[names.titles.len() - 1].clone(),
                    id: "ZQID-night".into(),
                    short_id: "ZQID-n".into(),
                }),
            },
            craft: Craft::default(),
            persona: Persona::default(),
            redacted: false,
            hide_cost: false,
            project_order: names.projects.clone(),
        };
        report.persona = summary::persona(&report);
        report
    }

    fn text(report: &WeeklyReport) -> String {
        serde_json::to_string(report).unwrap()
    }

    #[test]
    fn redacting_names_projects_by_cost_order_and_titles_alike() {
        let names = Names {
            projects: vec!["cw_edge".into(), "Unknown".into(), "vibench".into()],
            titles: vec!["secret title".into(), "/Users/me/x 的路径".into()],
        };
        let mut r = report(&names);
        apply_redaction(&mut r, true, false);
        let projects: Vec<&str> = r.projects.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(projects, ["Project A", "Unknown", "Project B"]);
        assert_eq!(r.persona.top_project.as_deref(), Some("Project A"));
        // the same session has the same title in every list
        assert_eq!(r.sessions.most_expensive[0].title, r.sessions.longest_span[0].title);
        assert_ne!(r.sessions.most_expensive[0].title, r.sessions.most_expensive[1].title);
        assert_eq!(r.sessions.top_rebuild_bleeders[0].title, r.sessions.most_expensive[1].title);
        assert!(r.redacted && !r.hide_cost);
        assert!(r.persona.summary_markdown.contains("Project A") && r.persona.summary_markdown.contains("会话 1"));
        for leaked in ["cw_edge", "vibench", "secret", "/Users"] {
            assert!(!text(&r).contains(leaked), "{leaked}");
        }
        assert!(r.persona.summary_markdown.contains("$91,234.57"), "amounts stay without hide_cost");
    }

    #[test]
    fn hiding_costs_removes_every_amount_and_keeps_tokens_and_shares() {
        let names = Names { projects: vec!["p".into()], titles: vec!["t".into()] };
        let mut r = report(&names);
        assert!(text(&r).contains(SENTINEL));
        apply_redaction(&mut r, false, true);
        let json = text(&r);
        assert!(!json.contains(SENTINEL), "an amount is left: {json}");
        assert!(!json.contains('$') && !r.persona.summary_markdown.contains('$'));
        assert!(!r.persona.summary_markdown.contains("91,234"));
        assert!(r.persona.summary_markdown.contains("命中率 97.9%"));
        assert!(r.persona.summary_markdown.contains("4.49×"));
        assert_eq!(r.overview.total_tokens, 1234);
        assert_eq!(r.overview.wow_cost_pct, Some(17.1));
        assert!(r.hide_cost && !r.redacted);
    }

    #[test]
    fn nothing_original_survives_redaction_for_any_names_and_it_is_idempotent() {
        let mut rng = Rng::new(0x5eed_4);
        // distinctive pieces: none of them is part of the report's own words
        let pieces = ["zq", "ΞΨ", "秘密", "/Users/zqme/", "..", " ", "<>", "\"", "\n", "项目", "7", "-W49"];
        for round in 0..300 {
            let word = |rng: &mut Rng, tag: String| {
                let tail: String = (0..rng.below(5)).map(|_| pieces[rng.below(pieces.len() as u64) as usize]).collect();
                format!("ZQ{tag}{round}{tail}ΩΩ")
            };
            let projects: Vec<String> = (0..1 + rng.below(4)).map(|i| word(&mut rng, format!("P{i}"))).collect();
            let titles: Vec<String> = (0..1 + rng.below(4)).map(|i| word(&mut rng, format!("T{i}"))).collect();
            let names = Names { projects, titles };
            let (redact, hide) = (rng.below(2) == 0, rng.below(2) == 0);
            let mut once = report(&names);
            apply_redaction(&mut once, redact, hide);
            let mut twice = once.clone();
            apply_redaction(&mut twice, redact, hide);
            assert_eq!(once, twice);
            let (json, markdown) = (text(&once), once.persona.summary_markdown.clone());
            if redact {
                assert!(!json.contains("ZQ") && !markdown.contains("ZQ"), "{json}");
                assert!(!json.contains("ΩΩ"));
            }
            if hide {
                assert!(!json.contains(SENTINEL) && !markdown.contains('$'));
            }
        }
    }

    #[test]
    fn hiding_costs_leaves_no_partial_mark() {
        let names = Names { projects: vec!["p".into()], titles: vec!["t".into()] };
        let mut r = report(&names);
        assert!(text(&r).contains(r#""partial_amounts":["cost"]"#));
        apply_redaction(&mut r, false, true);
        let json = text(&r);
        assert_eq!(json.matches("\"partial_amounts\":[]").count(), json.matches("\"partial_amounts\"").count(), "{json}");
    }

    #[test]
    fn redaction_removes_session_ids_and_still_tells_sessions_apart() {
        let names = Names { projects: vec!["ZQp".into()], titles: vec!["ZQt".into()] };
        let mut r = report(&names);
        apply_redaction(&mut r, true, false);
        assert!(!text(&r).contains("ZQID"), "{}", text(&r));
        let lists = &r.sessions;
        let ids: Vec<&str> = lists.most_expensive.iter().map(|s| s.id.as_str()).collect();
        // the page tells the same session from another by its id
        assert_eq!(ids, lists.longest_span.iter().map(|s| s.id.as_str()).collect::<Vec<_>>());
        assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), ids.len(), "{ids:?}");
        assert!(lists.most_expensive.iter().all(|s| s.short_id.is_empty()));
        // without --redact they stay
        let mut r = report(&names);
        apply_redaction(&mut r, false, true);
        assert_eq!(r.sessions.most_expensive[0].short_id, "ZQID-0");
    }

    #[test]
    fn letters_continue_past_z() {
        assert_eq!((letters(0), letters(25), letters(26), letters(27), letters(52)), ("A".into(), "Z".into(), "AA".into(), "AB".into(), "BA".into()));
    }
}
