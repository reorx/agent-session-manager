//! The weekly report (`kb/plans/2026-12-04-weekly-report.md`): one ISO week's usage over Claude
//! Code, Codex and Antigravity CLI, read from the three usage ledgers and the index (read-only,
//! never scanning), as data (`types`) and as one self-contained HTML file (`render`).
//! `asm report` and the app are its front ends.

mod aggregate;
mod keep_warm;
mod load;
mod redact;
mod render;
mod summary;
pub mod time;
mod types;

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use chrono::{Local, NaiveDate, TimeZone};

pub use redact::apply_redaction;
pub use render::{DATA_ELEMENT_ID, DATA_MARKER, DEFAULT_TEMPLATE, FONT_CSS, FONT_MARKER, render_html, write_file, write_weekly_report};
pub use types::*;

use crate::usage::{Span, usage_day};

#[derive(Clone, Debug, Default)]
pub struct WeeklyReportOptions {
    /// `2026-W49`; wins over `date`.
    pub week: Option<String>,
    /// The ISO week holding this date; with neither, the week of the current usage day.
    pub date: Option<NaiveDate>,
    /// "Now": where a week in progress ends.
    pub now_ms: i64,
    pub redact: bool,
    pub hide_cost: bool,
}

/// The report of a week in the local time zone, from the ledgers beside `index_path` and the
/// index itself.
pub fn build_weekly_report(index_path: &Path, opts: &WeeklyReportOptions) -> Result<WeeklyReport> {
    build_weekly_report_in(index_path, opts, &Local)
}

/// The Monday of the week `opts` ask for. Fails when `week` names no ISO week, or the week has
/// not started: there is nothing to report before its Monday 04:00.
pub fn report_week<T: TimeZone>(opts: &WeeklyReportOptions, tz: &T) -> Result<NaiveDate> {
    let monday = match &opts.week {
        Some(week) => time::parse_iso_week(week).ok_or_else(|| anyhow!("invalid week {week}: expected an ISO week such as 2026-W49"))?,
        None => time::monday_of(opts.date.unwrap_or_else(|| usage_day(opts.now_ms, tz))),
    };
    if time::week_span(monday, tz).from_ms > opts.now_ms {
        bail!("week {} has not started", time::iso_week_label(monday));
    }
    Ok(monday)
}

/// `build_weekly_report` in the time zone `tz`.
pub fn build_weekly_report_in<T: TimeZone>(index_path: &Path, opts: &WeeklyReportOptions, tz: &T) -> Result<WeeklyReport> {
    let monday = report_week(opts, tz)?;
    let week = time::week_span(monday, tz);
    let elapsed = time::elapsed_span(week, opts.now_ms);
    let (previous_same, previous_full) = time::previous_spans(monday, opts.now_ms, tz);
    let loaded = load::load(index_path, Span { from_ms: previous_full.from_ms, until_ms: elapsed.until_ms }, elapsed)?;
    let window = aggregate::Window { monday, now_ms: opts.now_ms, tz: tz.clone(), week, elapsed, previous_same, previous_full };
    let mut report = aggregate::aggregate(&loaded, &window);
    report.persona = summary::persona(&report);
    apply_redaction(&mut report, opts.redact, opts.hide_cost);
    Ok(report)
}

/// The one line `asm report` prints after the path: week, cost, tokens, calls, sessions.
pub fn headline(report: &WeeklyReport) -> String {
    let o = &report.overview;
    let cost = summary::shown(o.total_cost, &o.partial_amounts, "total_cost").map(|c| format!("{c} · ")).unwrap_or_default();
    format!(
        "{} · {cost}{} tokens · {} calls · {} sessions",
        report.meta.iso_week,
        summary::tokens(o.total_tokens),
        summary::thousands(o.total_calls),
        summary::thousands(o.total_sessions)
    )
}

#[cfg(test)]
pub(crate) mod testing {
    /// xorshift64*: the property tests' fixed-seed source.
    pub struct Rng(u64);

    impl Rng {
        pub fn new(seed: u64) -> Self {
            Rng(seed.max(1))
        }

        pub fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) % n.max(1)
        }
    }
}
