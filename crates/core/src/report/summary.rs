//! Page 8: the persona, the Markdown summary, and the number formats the summary uses. They read
//! only the report, so redacting it and writing them again leaves nothing of what it had.

use super::types::{Persona, Usd, WeeklyReport};

const PARALLEL: f64 = 3.5;
const DUAL: f64 = 2.0;

/// The persona of a report whose pages 1–7 are filled in. The rules are fixed; the thresholds
/// compare the leverage as shown (two decimals).
pub(crate) fn persona(report: &WeeklyReport) -> Persona {
    let overview = &report.overview;
    let time = &report.time_and_leverage;
    let leverage = time.leverage;
    let (title, tag, rule) = if overview.total_calls == 0 {
        ("暂无记录", "No Activity", "本周没有任何调用".to_string())
    } else if leverage >= PARALLEL {
        ("多线并行指挥官", "Parallel Swarm Architect", format!("并行杠杆 {leverage:.2}× ≥ {PARALLEL:.1}×"))
    } else if leverage >= DUAL {
        ("双线协奏构建者", "Dual-Track Builder", format!("{DUAL:.1}× ≤ 并行杠杆 {leverage:.2}× < {PARALLEL:.1}×"))
    } else {
        ("深度单线程匠人", "Deep Focus Craftsman", format!("并行杠杆 {leverage:.2}× < {DUAL:.1}×"))
    };
    let desc = match overview.total_calls {
        0 => "本周没有任何调用记录。".to_string(),
        _ => format!(
            "人类专注 {:.1} 小时，撬动 {:.0} Agent-Hours，最高同时驾驶 {} 个会话。",
            time.human_wall_hours, time.total_agent_hours, time.peak_concurrency
        ),
    };
    let mut persona = Persona { title: title.into(), tag: tag.into(), desc, rule, ..Default::default() };
    fill(&mut persona, report);
    persona
}

/// The parts of the persona that name projects, models and amounts.
pub(crate) fn fill(persona: &mut Persona, report: &WeeklyReport) {
    let active = report.overview.total_calls > 0;
    // the provider that cost the most (a tie goes to the first listed); none when no cost is known
    persona.top_provider = active
        .then(|| report.providers.iter().filter(|p| p.calls > 0 && p.cost_share.is_some()))
        .and_then(|providers| {
            providers.fold(None::<&super::types::ProviderStats>, |best, p| match best {
                Some(b) if b.cost_share >= p.cost_share => Some(b),
                _ => Some(p),
            })
        })
        .map(|p| p.name.clone());
    persona.top_project = report.projects.first().map(|p| p.name.clone());
    persona.top_model = report.models.first().map(|m| m.label.clone());
    persona.summary_markdown = summary_markdown(persona, report);
}

fn summary_markdown(persona: &Persona, report: &WeeklyReport) -> String {
    let meta = &report.meta;
    let overview = &report.overview;
    let short = |date: &str| date.get(5..).unwrap_or(date).replace('-', "/");
    let mut lines = vec![format!(
        "# Agent Weekly Wrapped · {} ({}–{})",
        meta.iso_week,
        short(&meta.week_start),
        short(&meta.week_end)
    )];
    if overview.total_calls == 0 {
        lines.push("- 本周没有任何调用记录。".into());
        return lines.join("\n");
    }
    let time = &report.time_and_leverage;
    lines.push(format!("- **人设**: {} ({:.2}× 并行杠杆)", persona.title, time.leverage));
    let marked = &overview.partial_amounts;
    lines.push(format!(
        "- **总算力**: {}{} Tokens · {} API 调用",
        shown(overview.total_cost, marked, "total_cost").map(|c| format!("{c} · ")).unwrap_or_default(),
        tokens(overview.total_tokens),
        thousands(overview.total_calls)
    ));
    let saved = shown(overview.total_saved, marked, "total_saved").map(|s| format!("省下 {s}"));
    let hit = overview.hit_rate.map(|h| format!("命中率 {h:.1}%"));
    let cache: Vec<String> = [hit, saved].into_iter().flatten().collect();
    if !cache.is_empty() {
        lines.push(format!("- **缓存红利**: {}", cache.join("，")));
    }
    if let Some(project) = report.projects.first() {
        let facts: Vec<String> = [shown(project.cost, &project.partial_amounts, "cost"), project.share.map(|s| format!("{s:.1}%"))]
            .into_iter()
            .flatten()
            .collect();
        let facts = if facts.is_empty() { String::new() } else { format!(" ({})", facts.join(", ")) };
        lines.push(format!("- **主力项目**: {}{facts}", project.name));
    }
    if let Some(model) = report.models.first() {
        let cost = shown(model.cost, &model.partial_amounts, "cost").map(|c| format!("{c}, ")).unwrap_or_default();
        lines.push(format!("- **主力模型**: {} ({cost}{} calls)", model.label, thousands(model.calls)));
    }
    let longest = |name: &Option<String>, hours: fn(&super::types::ProviderStats) -> f64| {
        let provider = report.providers.iter().find(|p| Some(&p.name) == name.as_ref())?;
        Some(format!("{} ({:.1}h)", provider.name, hours(provider)))
    };
    if let (Some(agent), Some(wall)) =
        (longest(&time.agent_hours_longest_provider, |p| p.agent_hours), longest(&time.wall_longest_provider, |p| p.wall_hours))
    {
        lines.push(format!("- **时间之王**: 干活时长 {agent} / 陪伴时长 {wall}"));
    }
    if let Some(session) = report.sessions.most_expensive.first() {
        let cost = shown(session.cost, &session.partial_amounts, "cost").map(|c| format!(" ({c})")).unwrap_or_default();
        lines.push(format!("- **最贵会话**: {}{cost}", session.title));
    }
    if let Some(session) = report.sessions.longest_span.first() {
        lines.push(format!(
            "- **最长会话**: {} (跨度 {:.1}h, 活跃 {})",
            session.title,
            session.span_hours,
            duration(session.active_mins)
        ));
    }
    lines.join("\n")
}

/// The amount as text, with `*` when `marked` names `field` (`<$0.01*` when what is known rounds
/// to nothing, as the Usage view writes it); `None` when hidden or unknown.
pub(crate) fn shown(amount: Usd, marked: &[&str], field: &str) -> Option<String> {
    let marked = marked.contains(&field);
    amount.map(|a| match marked {
        true if a == 0.0 => "<$0.01*".into(),
        true => format!("{}*", usd(a)),
        false => usd(a),
    })
}

/// `$4,508.12`.
pub(crate) fn usd(amount: f64) -> String {
    let cents = (amount.abs() * 100.0).round() as u64;
    let sign = if amount < 0.0 && cents > 0 { "-" } else { "" };
    format!("{sign}${}.{:02}", thousands(cents / 100), cents % 100)
}

/// `71,648`.
pub(crate) fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `11.68B`, `56.1M`, `41K`, `512`.
pub(crate) fn tokens(n: u64) -> String {
    match n {
        n if n >= 999_950_000 => format!("{:.2}B", n as f64 / 1e9),
        n if n >= 999_500 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 1_000 => format!("{:.0}K", n as f64 / 1e3),
        n => n.to_string(),
    }
}

/// `45m`, `10h 34m`, `17h`.
pub(crate) fn duration(minutes: u64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m:02}m"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_amount_is_starred_and_under_a_cent_says_so() {
        assert_eq!(shown(Some(1.5), &["cost"], "cost").as_deref(), Some("$1.50*"));
        assert_eq!(shown(Some(0.0), &["cost"], "cost").as_deref(), Some("<$0.01*"));
        assert_eq!(shown(Some(0.0), &[], "cost").as_deref(), Some("$0.00"));
        assert_eq!(shown(Some(1.5), &["saved"], "cost").as_deref(), Some("$1.50"));
        assert_eq!(shown(None, &["cost"], "cost"), None);
    }

    #[test]
    fn numbers_read_as_the_report_shows_them() {
        assert_eq!(usd(4508.12), "$4,508.12");
        assert_eq!(usd(0.0), "$0.00");
        assert_eq!(usd(1_000_000.005), "$1,000,000.01");
        assert_eq!(usd(-3.5), "-$3.50");
        assert_eq!(thousands(71_648), "71,648");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(tokens(11_676_529_305), "11.68B");
        assert_eq!(tokens(56_056_019), "56.1M");
        assert_eq!(tokens(41_200), "41K");
        assert_eq!(tokens(512), "512");
        assert_eq!(duration(634), "10h 34m");
        assert_eq!(duration(45), "45m");
        assert_eq!(duration(120), "2h");
    }

    #[test]
    fn the_persona_follows_the_leverage_thresholds() {
        let mut report = WeeklyReport::default();
        report.overview.total_calls = 1;
        let mut titled = |leverage: f64| {
            report.time_and_leverage.leverage = leverage;
            persona(&report).title
        };
        assert_eq!(titled(3.5), "多线并行指挥官");
        assert_eq!(titled(3.49), "双线协奏构建者");
        assert_eq!(titled(2.0), "双线协奏构建者");
        assert_eq!(titled(1.99), "深度单线程匠人");
        assert_eq!(titled(0.0), "深度单线程匠人");
        report.overview.total_calls = 0;
        let empty = persona(&report);
        assert_eq!(empty.title, "暂无记录");
        assert_eq!(empty.top_project, None);
        assert!(!empty.summary_markdown.contains("NaN"));
    }
}
