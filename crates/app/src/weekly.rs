//! The weekly report in the app (`kb/plans/2026-12-04-weekly-report.md`, Stage 2): the Usage
//! toolbar's `Weekly Report` menu, the menu bar's `Open Weekly Report`, and what the reader
//! thread's answer does (the browser, or a notice of what went wrong). The Friday evening
//! reminder is decided here (`reminder_due`) and sent from the live thread's beat (`live_ui.rs`).
//!
//! The report itself is core's (`report::build_weekly_report`), made on the `asm-reader` thread
//! from the ledgers and the index, read-only (`Store::weekly_report`).

use std::path::PathBuf;

use agent_session_core::report::time::{iso_week_label, monday_of};
use agent_session_core::usage::usage_day;
use chrono::{Datelike, Duration, NaiveDate, TimeZone, Timelike, Weekday};
use gpui_kit::{Context, SharedString, Window};

use crate::reminder::weekly_failed_notification;
use crate::AppRoot;

/// The reminder goes out on Friday from this local time on.
pub const REMINDER_HOUR: u32 = 17;
pub const REMINDER_MINUTE: u32 = 30;

/// The ISO week the Friday reminder is due for at `now_ms`: local Friday at 17:30 or later, the
/// reminder on, at least one call this week so far (priced or not: the PRD's「本周有活动」) and
/// no reminder sent for this week yet. `week_calls` is only counted when the rest holds (the live
/// thread beats every 15 seconds).
pub fn reminder_due<T: TimeZone>(now_ms: i64, tz: &T, enabled: bool, last_week: Option<&str>, week_calls: impl FnOnce() -> u64) -> Option<String> {
    if !enabled {
        return None;
    }
    let local = tz.timestamp_millis_opt(now_ms).single()?.naive_local();
    let evening = local.weekday() == Weekday::Fri && (local.hour(), local.minute()) >= (REMINDER_HOUR, REMINDER_MINUTE);
    if !evening {
        return None;
    }
    let week = iso_week_label(local.date());
    (last_week != Some(week.as_str()) && week_calls() > 0).then_some(week)
}

/// The Monday of the week under way at `now_ms` (by usage day: Monday before 4:00 is still the
/// week before, as everywhere else in the app).
pub fn current_monday<T: TimeZone>(now_ms: i64, tz: &T) -> NaiveDate {
    monday_of(usage_day(now_ms, tz))
}

/// The weeks the Usage toolbar's menu offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeekChoice {
    ThisWeek,
    LastWeek,
    WeekBefore,
}

impl WeekChoice {
    pub const ALL: [WeekChoice; 3] = [WeekChoice::ThisWeek, WeekChoice::LastWeek, WeekChoice::WeekBefore];

    pub fn label(self) -> &'static str {
        match self {
            WeekChoice::ThisWeek => "This Week So Far",
            WeekChoice::LastWeek => "Last Week",
            WeekChoice::WeekBefore => "Week Before Last",
        }
    }

    /// `weekly-this`, … : the menu item's debug selector.
    pub fn selector(self) -> &'static str {
        match self {
            WeekChoice::ThisWeek => "weekly-this",
            WeekChoice::LastWeek => "weekly-last",
            WeekChoice::WeekBefore => "weekly-before",
        }
    }

    /// `2026-W49`, given the Monday of the week under way.
    pub fn iso_week(self, this_monday: NaiveDate) -> String {
        let back = match self {
            WeekChoice::ThisWeek => 0,
            WeekChoice::LastWeek => 1,
            WeekChoice::WeekBefore => 2,
        };
        iso_week_label(this_monday - Duration::weeks(back))
    }
}

/// The debug selector of the Redact item.
pub const REDACT_SELECTOR: &str = "weekly-redact";

/// A report the reader thread made: where it is and its one-line summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeeklyReportMade {
    pub path: PathBuf,
    pub headline: String,
}

/// The id of the「生成中」notices in the window, one per week and redaction (`making_key`).
struct MakingNotice;

/// `2026-W49`, `2026-W49-redacted`.
fn making_key(week: &str, redact: bool) -> String {
    if redact { format!("{week}-redacted") } else { week.to_owned() }
}

/// What the app keeps of the weekly report besides `ViewState`'s three fields.
pub struct WeeklyState {
    /// The clock the reports and the Usage menu's weeks are reckoned by (Unix ms): the real one,
    /// a fixed one in tests.
    pub clock: fn() -> i64,
    /// The Friday reminder (the user's switch, saved).
    pub reminder: bool,
    /// The week the reminder was last sent for (saved).
    pub last_week: Option<String>,
    /// Reports are made redacted (saved).
    pub redact: bool,
    /// This launch may send the reminder: not under tests or a scripted tour (`LiveConfig`).
    pub allowed: bool,
    /// Reports asked for and not answered yet, in order: the week and whether it is redacted.
    pub making: Vec<(String, bool)>,
    /// The reports a test asked the browser to open (the test platform opens nothing).
    #[cfg(test)]
    pub opened: Vec<PathBuf>,
    /// The「生成中」notices withdrawn, by their key (the test can't read the window's toasts).
    #[cfg(test)]
    pub withdrawn: Vec<String>,
}

impl Default for WeeklyState {
    fn default() -> Self {
        WeeklyState {
            clock: crate::now_ms,
            reminder: false,
            last_week: None,
            redact: false,
            allowed: false,
            making: Vec::new(),
            #[cfg(test)]
            opened: Vec::new(),
            #[cfg(test)]
            withdrawn: Vec::new(),
        }
    }
}

impl AppRoot {
    /// Makes the report of `week` (`None`: the week under way) on the reader thread; it opens in
    /// the default browser when made. The window is not brought forward.
    /// The user sees at once that it is under way (the first report of a launch took 6.6 s in
    /// acceptance): a notice in the window while it is on screen, which the answer replaces; the
    /// menu bar item's title in any case (`sync_resident`), and no notification. The same week,
    /// asked for again while it is being made, is not made twice.
    pub(crate) fn weekly_report(&mut self, week: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let now = (self.weekly.clock)();
        let week = week.unwrap_or_else(|| iso_week_label(current_monday(now, &chrono::Local)));
        let redact = self.weekly.redact;
        let marked = if redact { " (redacted)" } else { "" };
        let asked = (week.clone(), redact);
        if self.weekly.making.contains(&asked) {
            println!("weekly report: {week}{marked} is being made already");
            return;
        }
        println!("weekly report: {week} asked for{marked}");
        self.weekly.making.push(asked);
        self.store.weekly_report(week.clone(), redact, now);
        if !self.window_hidden {
            self.say_making(&week, redact, window, cx);
        }
        self.sync_resident(cx);
        cx.notify();
    }

    /// `2026-W49 周报生成中…`, kept until the answer withdraws it.
    fn say_making(&mut self, week: &str, redact: bool, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::component::{WindowExt, notification::Notification};
        let message: SharedString = format!("{week} 周报生成中…{}", if redact { "（脱敏）" } else { "" }).into();
        println!("notice: {message}");
        #[cfg(test)]
        self.notices.push(message.clone());
        window.push_notification(Notification::info(message).id1::<MakingNotice>(making_key(week, redact)).autohide(false), cx);
    }

    /// The reader thread's answer: the browser, or what went wrong, where the user can see it.
    pub(crate) fn on_weekly_report(&mut self, week: String, redact: bool, result: Result<WeeklyReportMade, String>, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::component::WindowExt;
        if let Some(ix) = self.weekly.making.iter().position(|(w, r)| *w == week && *r == redact) {
            self.weekly.making.remove(ix);
        }
        // whether or not the window is still on screen: it may have been when this was asked for
        let key = making_key(&week, redact);
        window.remove_notification1::<MakingNotice>(key.clone(), cx);
        #[cfg(test)]
        self.weekly.withdrawn.push(key);
        self.sync_resident(cx);
        match result {
            Ok(made) => {
                println!("weekly report: {week} → {} · {}", made.path.display(), made.headline);
                self.open_in_browser(&made.path, cx);
                if !self.window_hidden {
                    self.say(format!("{week} 周报已在浏览器打开：{}", made.path.display()), window, cx);
                }
            }
            Err(error) => {
                eprintln!("weekly report: {week} failed: {error}");
                let message: SharedString = format!("{week} 周报生成失败：{error}").into();
                if self.window_hidden {
                    cx.show_system_notification(weekly_failed_notification(&week, &error));
                    #[cfg(test)]
                    self.notices.push(message);
                } else {
                    self.say(message, window, cx);
                }
            }
        }
        cx.notify();
    }

    fn open_in_browser(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        #[cfg(test)]
        {
            let _ = cx;
            self.weekly.opened.push(path.to_path_buf());
        }
        // `open` on a background thread: the default app for .html, our window stays where it is
        #[cfg(not(test))]
        cx.open_with_system(path);
    }

    /// The menu bar's switch.
    pub(crate) fn toggle_weekly_reminder(&mut self, cx: &mut Context<Self>) {
        self.weekly.reminder = !self.weekly.reminder;
        println!("weekly report: Friday reminder {}", if self.weekly.reminder { "on" } else { "off" });
        self.persist(cx);
        self.sync_resident(cx);
        cx.notify();
    }

    /// The Usage menu's Redact item.
    pub(crate) fn toggle_weekly_redact(&mut self, cx: &mut Context<Self>) {
        self.weekly.redact = !self.weekly.redact;
        self.persist(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use chrono::{FixedOffset, NaiveDateTime};

    use super::*;

    fn at<T: TimeZone>(tz: &T, text: &str) -> i64 {
        let local = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap();
        tz.from_local_datetime(&local).single().unwrap().timestamp_millis()
    }

    fn east8() -> FixedOffset {
        FixedOffset::east_opt(8 * 3600).unwrap()
    }

    #[test]
    fn the_reminder_is_due_on_friday_from_half_past_five() {
        let tz = east8();
        // 2026-12-11 is the Friday of 2026-W50
        assert_eq!(reminder_due(at(&tz, "2026-12-11 17:30"), &tz, true, None, || 12), Some("2026-W50".into()));
        assert_eq!(reminder_due(at(&tz, "2026-12-11 23:59"), &tz, true, None, || 12), Some("2026-W50".into()));
        assert_eq!(reminder_due(at(&tz, "2026-12-11 17:29"), &tz, true, None, || 12), None, "not before 17:30");
        assert_eq!(reminder_due(at(&tz, "2026-12-10 18:00"), &tz, true, None, || 12), None, "Thursday");
        assert_eq!(reminder_due(at(&tz, "2026-12-12 18:00"), &tz, true, None, || 12), None, "Saturday: missed is missed");
    }

    #[test]
    fn the_reminder_needs_the_switch_a_cost_and_a_new_week() {
        let tz = east8();
        let friday = at(&tz, "2026-12-11 18:00");
        assert_eq!(reminder_due(friday, &tz, false, None, || 12), None, "switched off");
        assert_eq!(reminder_due(friday, &tz, true, None, || 0), None, "no call this week");
        assert_eq!(reminder_due(friday, &tz, true, Some("2026-W50"), || 12), None, "sent this week already");
        assert_eq!(reminder_due(friday, &tz, true, Some("2026-W49"), || 12), Some("2026-W50".into()), "last week's does not count");
        // the week's calls are counted only when they decide
        let never = || -> u64 { panic!("the calls were counted") };
        assert_eq!(reminder_due(at(&tz, "2026-12-10 18:00"), &tz, true, None, never), None);
        assert_eq!(reminder_due(friday, &tz, true, Some("2026-W50"), never), None);
        assert_eq!(reminder_due(friday, &tz, false, None, never), None);
    }

    #[test]
    fn a_friday_at_the_turn_of_the_year_is_in_its_iso_week() {
        let tz = east8();
        // 2027-01-01 is a Friday in 2026-W53; 2027-12-31 a Friday in 2027-W52
        assert_eq!(reminder_due(at(&tz, "2027-01-01 18:00"), &tz, true, None, || 1), Some("2026-W53".into()));
        assert_eq!(reminder_due(at(&tz, "2027-12-31 18:00"), &tz, true, None, || 1), Some("2027-W52".into()));
    }

    /// For any moment in a span of weeks, in any of a few time zones: due exactly when it is local
    /// Friday 17:30 or later, the week is the ISO week of that local day, and once that week is
    /// the last one sent nothing is due again that week.
    #[test]
    fn over_many_weeks_it_is_due_once_a_week_on_friday_evening() {
        let mut seed: u64 = 0x5eed_2026_1207;
        let mut next = move |n: i64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as i64).rem_euclid(n)
        };
        for hours in [-10, -5, 0, 1, 8, 9, 14] {
            let tz = FixedOffset::east_opt(hours * 3600).unwrap();
            let start = at(&tz, "2026-11-30 00:00");
            let mut last: Option<String> = None;
            let mut sent = Vec::new();
            let mut now = start;
            while now < start + 60 * 86_400_000 {
                let local = tz.timestamp_millis_opt(now).unwrap().naive_local();
                let evening = local.weekday() == Weekday::Fri && local.time() >= chrono::NaiveTime::from_hms_opt(17, 30, 0).unwrap();
                let due = reminder_due(now, &tz, true, last.as_deref(), || 3);
                if let Some(week) = &due {
                    assert!(evening, "{local} is not Friday evening");
                    assert_eq!(week, &iso_week_label(local.date()));
                    sent.push(week.clone());
                    last = due;
                } else if evening {
                    assert_eq!(last.as_deref(), Some(iso_week_label(local.date()).as_str()), "{local}: due but not sent");
                }
                now += 60_000 + next(40) * 60_000;
            }
            let mut unique = sent.clone();
            unique.dedup();
            assert_eq!(unique, sent, "one a week");
            assert!((8..=9).contains(&sent.len()), "{hours}: {sent:?}");
        }
    }

    #[test]
    fn the_menu_offers_this_week_and_the_two_before() {
        let monday = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let weeks: Vec<String> = WeekChoice::ALL.iter().map(|c| c.iso_week(monday)).collect();
        assert_eq!(weeks, ["2026-W50", "2026-W49", "2026-W48"]);
        // across the turn of the year
        let monday = NaiveDate::from_ymd_opt(2027, 1, 11).unwrap();
        let weeks: Vec<String> = WeekChoice::ALL.iter().map(|c| c.iso_week(monday)).collect();
        assert_eq!(weeks, ["2027-W02", "2027-W01", "2026-W53"]);
    }

    #[test]
    fn the_week_under_way_turns_on_monday_at_four() {
        let tz = east8();
        let w50 = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        assert_eq!(current_monday(at(&tz, "2026-12-07 03:59"), &tz), w50 - Duration::weeks(1), "still last week's usage day");
        assert_eq!(current_monday(at(&tz, "2026-12-07 04:00"), &tz), w50);
        assert_eq!(current_monday(at(&tz, "2026-12-13 23:00"), &tz), w50);
    }
}
