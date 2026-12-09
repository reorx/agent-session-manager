//! The words of the cache reminder: the menu's Warm Caches rows and the system notifications,
//! as pure functions of what `core::live::policy` found. The menu's labels and the notification
//! buttons are English like the rest of the menu; a notification's title and body are Chinese.

use agent_session_core::live::policy::{Outdated, Told, Warm};
use agent_session_core::live::{LiveSession, LiveStatus};
use chrono::TimeZone;
use gpui_kit::{SystemNotification, SystemNotificationAction, SystemNotificationResponse};

use crate::resident::ResidentCommand;

/// The most sessions the menu lists; the rest are `and N more`.
pub const MENU_ROWS: usize = 10;
/// Characters of a title in a menu row or a notification line.
const TITLE_CHARS: usize = 28;
const PROJECT_CHARS: usize = 20;
/// Sessions a combined notification names.
const BODY_LINES: usize = 5;

/// The id of the button that brings the user to the session.
pub const GO_ACTION: &str = "go";
pub const GO_LABEL: &str = "Go to Session";
/// The tag of the banner that says a clicked reminder was out of date. Not under `cache:`: it is
/// not a reminder.
pub const STALE_CLICK_TAG: &str = "cache-stale-click";

/// How a session is called: its project and its title, as the session table shows them (or what
/// the pid file knows for a session the index has not seen yet).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub project: String,
    pub title: String,
}

impl Shown {
    /// The table's row when there is one; else the last segment of the working directory and the
    /// name Claude Code gave the session.
    pub fn of(w: &Warm, row: Option<(&str, &str)>) -> Shown {
        match row {
            Some((project, title)) => Shown { project: project.to_owned(), title: title.to_owned() },
            None => Shown {
                project: w.cwd.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_owned(),
                title: w.name.clone().unwrap_or_default(),
            },
        }
    }

    /// `project · title`, each cut short; whichever is empty is left out.
    pub fn line(&self) -> String {
        let parts = [truncate(&self.project, PROJECT_CHARS), truncate(&self.title, TITLE_CHARS)];
        parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" · ")
    }
}

fn truncate(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max {
        return text;
    }
    let cut: String = text.chars().take(max).collect();
    format!("{}…", cut.trim_end())
}

/// `8m`: whole minutes, rounded up, so that a cache with seconds left is not `0m`.
pub fn remaining_label(remaining_ms: i64) -> String {
    format!("{}m", minutes_up(remaining_ms))
}

pub fn minutes_up(ms: i64) -> i64 {
    (ms.max(0) + 59_999) / 60_000
}

/// `23:47`: the local time of day, seconds dropped, so a cache is never said to last longer.
pub fn clock_label<Tz: TimeZone>(ms: i64, tz: &Tz) -> String {
    tz.timestamp_millis_opt(ms).earliest().map(|t| t.naive_local().format("%H:%M").to_string()).unwrap_or_default()
}

/// `152k`
pub fn context_label(tokens: u64) -> String {
    agent_session_core::format::fmt_tokens(tokens)
}

/// `15 万`, `5.2 万`: the context as a person reads it in a notification.
pub fn context_cn(tokens: u64) -> String {
    let wan = tokens as f64 / 10_000.0;
    if wan >= 10.0 {
        return format!("{} 万", wan.round() as u64);
    }
    let text = format!("{wan:.1}");
    format!("{} 万", text.strip_suffix(".0").unwrap_or(&text))
}

/// One line of the menu's Warm Caches group: `⏳ cw_edge · Fix login flow…  8m · 152k`. The
/// hourglass marks a cache in its last ten minutes, `waiting` a session stopped at a prompt.
pub fn menu_row(w: &Warm, shown: &Shown) -> String {
    let mark = if w.expiring { "⏳ " } else { "" };
    let waiting = if w.status == LiveStatus::Waiting { " · waiting" } else { "" };
    format!("{mark}{}  {} · {}{waiting}", shown.line(), remaining_label(w.remaining_ms), context_label(w.context))
}

/// What the menu's Warm Caches group shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WarmMenu {
    pub rows: Vec<MenuRow>,
    /// Sessions beyond the rows.
    pub more: usize,
    /// The user turned notifications off for the app: say so (`Notifications Off…`).
    pub notifications_off: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuRow {
    pub session_id: String,
    pub text: String,
    /// Herdr has a pane for it: a click goes there, and no window of ours comes forward.
    pub in_herdr: bool,
}

impl WarmMenu {
    /// `warm` is soonest-first; `describe` gives a session's names and whether herdr has its pane.
    pub fn new(warm: &[Warm], notifications_off: bool, describe: impl Fn(&Warm) -> (Shown, bool)) -> WarmMenu {
        let rows = warm
            .iter()
            .take(MENU_ROWS)
            .map(|w| {
                let (shown, in_herdr) = describe(w);
                MenuRow { session_id: w.session_id.clone(), text: menu_row(w, &shown), in_herdr }
            })
            .collect();
        WarmMenu { rows, more: warm.len().saturating_sub(MENU_ROWS), notifications_off }
    }

    /// The line after the rows when there are more sessions than rows.
    pub fn more_label(&self) -> String {
        format!("and {} more", self.more)
    }
}

/// `⏳2`, appended to the menu bar title (after a space when there is one).
pub fn title_with_expiring(title: &str, expiring: usize) -> String {
    match (title.is_empty(), expiring) {
        (_, 0) => title.to_owned(),
        (true, n) => format!("⏳{n}"),
        (false, n) => format!("{title} ⏳{n}"),
    }
}

/// What a notification tag names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tag {
    /// One session's cache, from the request that started it. v1.4.0 and before did not write
    /// when it ends.
    Session { id: String, request_ms: i64, expires_ms: Option<i64> },
    /// Several at once, noticed at this time.
    Many { at_ms: i64 },
}

pub fn tag_session(id: &str, request_ms: i64, expires_ms: i64) -> String {
    format!("cache:{id}:{request_ms}:{expires_ms}")
}

pub fn tag_many(at_ms: i64) -> String {
    format!("cache:many:{at_ms}")
}

/// `cache:<id>:<request>:<expires>` or `cache:many:<at>`; anything further is for later versions.
pub fn parse_tag(tag: &str) -> Option<Tag> {
    let mut parts = tag.splitn(3, ':');
    (parts.next()? == "cache").then_some(())?;
    let id = parts.next()?;
    let mut numbers = parts.next()?.split(':').map(|n| n.parse::<i64>().ok());
    let first = numbers.next()??;
    Some(if id == "many" { Tag::Many { at_ms: first } } else { Tag::Session { id: id.to_owned(), request_ms: first, expires_ms: numbers.next().flatten() } })
}

/// The cache a one-session reminder told about; a combined one's tag does not say.
pub fn told_by(tag: &str) -> Option<Told> {
    match parse_tag(tag)? {
        Tag::Session { id, request_ms, expires_ms } => Some(Told { session_id: id, request_ms, expires_ms }),
        Tag::Many { .. } => None,
    }
}

/// The cache reminders an earlier run left in the notification center.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct LeftOvers {
    /// Out of date, or not able to be judged ever: take them away.
    pub withdraw: Vec<String>,
    /// Still true: to be watched like this run's own.
    pub keep: Vec<(String, Told)>,
}

/// Sorts the delivered notifications' identifiers; what is not a cache reminder is in neither
/// list. A combined one does not say which caches it told about, so it goes (a cache still about
/// to expire is told about again). One of an earlier version stays only while its session shows
/// the same cache.
pub fn left_overs(identifiers: &[String], sessions: &[LiveSession], now_ms: i64) -> LeftOvers {
    let mut left = LeftOvers::default();
    for tag in identifiers {
        match parse_tag(tag) {
            None => {}
            Some(Tag::Many { .. }) => left.withdraw.push(tag.clone()),
            Some(Tag::Session { .. }) => {
                let Some(told) = told_by(tag).map(|t| t.completed(sessions)) else { continue };
                if told.expires_ms.is_none() || told.outdated(sessions, now_ms).is_some() {
                    left.withdraw.push(tag.clone());
                } else {
                    left.keep.push((tag.clone(), told));
                }
            }
        }
    }
    left
}

/// What is said to a user who clicked a reminder that is out of date.
pub fn outdated_notice(why: Outdated) -> &'static str {
    match why {
        Outdated::Expired => "这个缓存已经过期",
        Outdated::Renewed => "这条提醒已经过时：会话之后又发过请求，缓存已经续上",
    }
}

/// The same, as a banner: for a click that went to a terminal, where our window is not in sight.
pub fn outdated_notification(why: Outdated) -> SystemNotification {
    SystemNotification { tag: STALE_CLICK_TAG.into(), title: outdated_notice(why).into(), body: "".into(), actions: Vec::new() }
}

/// The notification for caches that are about to expire; `None` for none. It gives the time of
/// day they end, so that one left on screen shows its age, and the minutes left now.
pub fn notification<Tz: TimeZone>(due: &[(Warm, Shown)], at_ms: i64, tz: &Tz) -> Option<SystemNotification> {
    match due {
        [] => None,
        [(w, shown)] => {
            let waiting = if w.status == LiveStatus::Waiting { "（在等你确认）" } else { "" };
            let line = shown.line();
            let sep = if line.is_empty() { "" } else { " · " };
            Some(SystemNotification {
                tag: tag_session(&w.session_id, w.request_ms, w.expires_ms).into(),
                title: format!("缓存 {} 过期（还剩 {} 分钟）", clock_label(w.expires_ms, tz), minutes_up(w.remaining_ms)).into(),
                body: format!("{line}{sep}{} token{waiting}", context_cn(w.context)).into(),
                actions: vec![SystemNotificationAction { id: GO_ACTION.into(), label: GO_LABEL.into() }],
            })
        }
        many => {
            // the last of them to expire: by then all have
            let last = many.iter().map(|(w, _)| w).max_by_key(|w| w.expires_ms)?;
            let mut lines: Vec<String> = many.iter().take(BODY_LINES).map(|(_, shown)| shown.line()).collect();
            if many.len() > BODY_LINES {
                lines.push(format!("…共 {} 个", many.len()));
            }
            Some(SystemNotification {
                tag: tag_many(at_ms).into(),
                title: format!("{} 个会话的缓存 {} 前过期（{} 分钟内）", many.len(), clock_label(last.expires_ms, tz), minutes_up(last.remaining_ms)).into(),
                body: lines.join("\n").into(),
                actions: Vec::new(),
            })
        }
    }
}

/// The tag of the Friday notification: `weekly-report:<ISO week>`; anything after another colon
/// is for later versions.
const WEEKLY_TAG: &str = "weekly-report";
/// The tag of the notice that a report made from the menu bar failed (no window to say it in).
pub const WEEKLY_FAILED_TAG: &str = "weekly-report-failed";
const FAILURE_CHARS: usize = 200;

/// The Friday evening notification: the week's report can be looked at. `calls` are the week's
/// calls so far (what makes it due), `cost` its cost as the menu bar writes it (`$4,591.82`,
/// `$12.30*`, `—` when none of them has a public price).
pub fn weekly_notification(iso_week: &str, calls: u64, cost: &str) -> SystemNotification {
    SystemNotification {
        tag: format!("{WEEKLY_TAG}:{iso_week}").into(),
        title: format!("{iso_week} 周报已就绪").into(),
        body: format!("本周 {} 次调用 · API 等值花费 {cost} · 点按生成并在浏览器打开", crate::resident::thousands(calls)).into(),
        actions: Vec::new(),
    }
}

/// A report asked for while the window was off screen could not be made.
pub fn weekly_failed_notification(iso_week: &str, error: &str) -> SystemNotification {
    SystemNotification { tag: WEEKLY_FAILED_TAG.into(), title: format!("{iso_week} 周报生成失败").into(), body: truncate(error, FAILURE_CHARS).into(), actions: Vec::new() }
}

/// The week a Friday notification is about.
fn parse_weekly_tag(tag: &str) -> Option<String> {
    let rest = tag.strip_prefix(WEEKLY_TAG)?.strip_prefix(':')?;
    let week = rest.split(':').next()?;
    agent_session_core::report::time::parse_iso_week(week).map(|_| week.to_owned())
}

/// The notification itself or its button was clicked (not dismissed). macOS names its default
/// action `com.apple.UNNotificationDefaultActionIdentifier`.
fn clicked(response: &SystemNotificationResponse) -> bool {
    match response.action_id.as_deref() {
        None => true,
        Some(id) => id == GO_ACTION || id == "default" || id.ends_with("DefaultActionIdentifier"),
    }
}

/// A click on the notice that a report failed, or on the out-of-date banner: it asks for nothing, but macOS activates the app
/// and asks it to reopen right after, which must leave the window where it was (`live_ui.rs`).
pub fn is_click_without_command(response: &SystemNotificationResponse) -> bool {
    clicked(response) && [WEEKLY_FAILED_TAG, STALE_CLICK_TAG].contains(&response.tag.as_ref())
}

/// What a click on a notification (its body or a button) asks for. A single session goes to the
/// session; a combined one opens the menu bar menu, which lists them all; the Friday one makes
/// the week's report and opens it in the browser.
pub fn command_for(response: &SystemNotificationResponse) -> Option<ResidentCommand> {
    if !clicked(response) {
        return None;
    }
    if let Some(week) = parse_weekly_tag(&response.tag) {
        return Some(ResidentCommand::OpenWeeklyReport(Some(week)));
    }
    Some(match parse_tag(&response.tag)? {
        Tag::Session { id, .. } => ResidentCommand::GoToSession(id),
        Tag::Many { .. } => ResidentCommand::ShowMenu,
    })
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use agent_session_core::live::tail::CacheWindow;
    use chrono::FixedOffset;

    use super::*;

    fn warm(id: &str, remaining_min: i64, expiring: bool, status: LiveStatus, context: u64) -> Warm {
        Warm {
            session_id: id.into(),
            pid: 1,
            cwd: "/Users/me/Code/cw_edge".into(),
            name: Some("Fix login flow".into()),
            status,
            request_ms: 1_000,
            ttl_ms: 3_600_000,
            expires_ms: 1_000 + 3_600_000,
            context,
            remaining_ms: remaining_min * 60_000,
            expiring,
        }
    }

    fn shown() -> Shown {
        Shown { project: "cw_edge".into(), title: "Fix login flow".into() }
    }

    #[test]
    fn the_remaining_time_rounds_up_to_whole_minutes() {
        assert_eq!(remaining_label(8 * 60_000), "8m");
        assert_eq!(remaining_label(7 * 60_000 + 1), "8m");
        assert_eq!(remaining_label(1), "1m", "seconds left are not 0m");
        assert_eq!(remaining_label(60 * 60_000), "60m");
    }

    #[test]
    fn a_row_has_project_title_time_and_context() {
        let w = warm("a", 8, false, LiveStatus::Idle, 152_000);
        assert_eq!(menu_row(&w, &shown()), "cw_edge · Fix login flow  8m · 152k");
    }

    #[test]
    fn the_last_ten_minutes_get_an_hourglass_and_a_prompt_gets_waiting() {
        let w = warm("a", 8, true, LiveStatus::Waiting, 152_000);
        assert_eq!(menu_row(&w, &shown()), "⏳ cw_edge · Fix login flow  8m · 152k · waiting");
    }

    #[test]
    fn long_names_are_cut_and_empty_ones_left_out() {
        let long = Shown { project: "p".repeat(40), title: "A very long title that goes on and on and on".into() };
        let line = long.line();
        assert_eq!(line, format!("{} · A very long title that goes…", "p".repeat(20) + "…"));
        assert_eq!(Shown { project: "cw".into(), title: String::new() }.line(), "cw");
        assert_eq!(Shown { project: String::new(), title: "t".into() }.line(), "t");
        assert_eq!(Shown { project: "a".into(), title: "line one\n  line two".into() }.line(), "a · line one line two");
    }

    #[test]
    fn a_session_the_table_does_not_have_is_named_by_its_directory_and_pid_file() {
        let w = warm("a", 8, false, LiveStatus::Idle, 152_000);
        assert_eq!(Shown::of(&w, None), shown());
        assert_eq!(Shown::of(&w, Some(("proj", "Title"))), Shown { project: "proj".into(), title: "Title".into() });
        let nameless = Warm { name: None, cwd: "/Users/me/Code/x/".into(), ..w };
        assert_eq!(Shown::of(&nameless, None), Shown { project: "x".into(), title: String::new() });
    }

    #[test]
    fn the_menu_lists_ten_rows_and_counts_the_rest() {
        let list: Vec<Warm> = (0..13).map(|n| warm(&format!("s{n}"), 5 + n, false, LiveStatus::Idle, 90_000)).collect();
        let menu = WarmMenu::new(&list, false, |_| (shown(), n_in_herdr()));
        assert_eq!(menu.rows.len(), MENU_ROWS);
        assert_eq!(menu.more, 3);
        assert_eq!(menu.more_label(), "and 3 more");
        assert_eq!(menu.rows[0].session_id, "s0");
        let few = WarmMenu::new(&list[..2], true, |_| (shown(), false));
        assert_eq!((few.rows.len(), few.more, few.notifications_off), (2, 0, true));
    }

    fn n_in_herdr() -> bool {
        true
    }

    #[test]
    fn the_title_gets_the_count_after_the_cost() {
        assert_eq!(title_with_expiring("$204", 2), "$204 ⏳2");
        assert_eq!(title_with_expiring("", 2), "⏳2");
        assert_eq!(title_with_expiring("$204*", 0), "$204*");
        assert_eq!(title_with_expiring("<$1*", 1), "<$1* ⏳1");
        assert_eq!(title_with_expiring("—", 3), "— ⏳3");
        assert_eq!(title_with_expiring("", 0), "");
    }

    /// Unix ms of a time of day in the zone the tests read the clock in (UTC+8).
    fn at(day: u32, hour: u32, min: u32, sec: u32) -> i64 {
        zone().with_ymd_and_hms(2026, 12, day, hour, min, sec).unwrap().timestamp_millis()
    }

    fn zone() -> FixedOffset {
        FixedOffset::east_opt(8 * 3600).unwrap()
    }

    /// A warm cache that ends at `expires_ms`, seen at `now_ms`.
    fn ending(id: &str, expires_ms: i64, now_ms: i64) -> Warm {
        Warm { request_ms: expires_ms - 3_600_000, expires_ms, remaining_ms: expires_ms - now_ms, ..warm(id, 0, true, LiveStatus::Idle, 152_000) }
    }

    #[test]
    fn the_time_of_day_is_local_hours_and_minutes_with_the_seconds_dropped() {
        assert_eq!(clock_label(at(9, 23, 47, 0), &zone()), "23:47");
        assert_eq!(clock_label(at(9, 23, 47, 59), &zone()), "23:47", "never later than it is");
        assert_eq!(clock_label(at(10, 0, 7, 30), &zone()), "00:07");
        assert_eq!(clock_label(at(9, 23, 47, 0), &chrono::Utc), "15:47", "the zone's clock");
    }

    #[test]
    fn one_session_gets_a_notification_with_the_time_and_a_button() {
        let expires = at(9, 23, 47, 20);
        let due = [(ending("abc", expires, expires - 10 * 60_000), shown())];
        let n = notification(&due, 5, &zone()).unwrap();
        assert_eq!(n.title, "缓存 23:47 过期（还剩 10 分钟）");
        assert_eq!(n.body, "cw_edge · Fix login flow · 15 万 token");
        assert_eq!(n.tag, format!("cache:abc:{}:{expires}", expires - 3_600_000));
        assert_eq!(n.actions, [SystemNotificationAction { id: "go".into(), label: "Go to Session".into() }]);
    }

    #[test]
    fn the_minutes_are_what_is_left_rounded_up_and_a_prompt_is_said() {
        let expires = at(10, 0, 5, 0);
        // 8 minutes and 1 second left, sent before midnight
        let w = Warm { status: LiveStatus::Waiting, context: 52_000, ..ending("abc", expires, expires - 8 * 60_000 - 1_000) };
        let n = notification(&[(w, shown())], 5, &zone()).unwrap();
        assert_eq!(n.title, "缓存 00:05 过期（还剩 9 分钟）");
        assert_eq!(n.body, "cw_edge · Fix login flow · 5.2 万 token（在等你确认）");
    }

    #[test]
    fn several_sessions_are_one_notification_without_a_button_titled_by_the_last_to_expire() {
        let now = at(9, 23, 37, 0);
        let due: Vec<_> = (0..3)
            .map(|n| (ending(&format!("s{n}"), at(9, 23, 45 + n, 0), now), Shown { project: format!("p{n}"), title: format!("t{n}") }))
            .collect();
        let n = notification(&due, 777, &zone()).unwrap();
        assert_eq!(n.title, "3 个会话的缓存 23:47 前过期（10 分钟内）");
        assert_eq!(n.body, "p0 · t0\np1 · t1\np2 · t2");
        assert_eq!(n.tag, "cache:many:777");
        assert!(n.actions.is_empty());
        let many: Vec<_> = (0..7).map(|n| (warm(&format!("s{n}"), 9, true, LiveStatus::Idle, 90_000), shown())).collect();
        assert!(notification(&many, 1, &zone()).unwrap().body.ends_with("\n…共 7 个"));
        assert_eq!(notification(&[], 1, &zone()), None);
    }

    fn live(id: &str, request_ms: i64) -> LiveSession {
        LiveSession {
            session_id: id.into(),
            pid: 1,
            cwd: String::new(),
            name: None,
            status: LiveStatus::Idle,
            transcript: None,
            cache: Some(CacheWindow { request_ms, ttl_ms: 3_600_000, expires_ms: request_ms + 3_600_000, context: 152_000, model: None }),
        }
    }

    fn kept(tag: &str, id: &str, request_ms: i64) -> (String, Told) {
        (tag.to_owned(), Told { session_id: id.into(), request_ms, expires_ms: Some(request_ms + 3_600_000) })
    }

    #[test]
    fn of_what_an_earlier_run_left_the_outdated_go_and_the_rest_are_kept_track_of() {
        const NOW: i64 = 10_000_000;
        let request = NOW - 3_000_000;
        let old = NOW - 4_000_000;
        let running = tag_session("run", request, request + 3_600_000);
        // its process ended, but the cache has time left: a resumed session would still read it
        let exited = tag_session("exited", request, request + 3_600_000);
        let expired = tag_session("exp", old, old + 3_600_000);
        let renewed = tag_session("new", request - 1, request - 1 + 3_600_000);
        let identifiers: Vec<String> = [&running, &exited, &expired, &renewed, "cache:many:5"].iter().map(|s| s.to_string()).collect();
        let left = left_overs(&identifiers, &[live("run", request), live("new", request)], NOW);
        assert_eq!(left.withdraw, [expired, renewed, "cache:many:5".to_owned()]);
        assert_eq!(left.keep, [kept(&running, "run", request), kept(&exited, "exited", request)]);
    }

    #[test]
    fn a_reminder_of_an_earlier_version_stays_only_for_the_same_cache_still_running() {
        const NOW: i64 = 10_000_000;
        let request = NOW - 3_000_000;
        let bare = |id: &str, request_ms: i64| format!("cache:{id}:{request_ms}");
        let identifiers = [bare("run", request), bare("gone", request), bare("new", request - 1), bare("exp", NOW - 3_600_000)];
        let sessions = [live("run", request), live("new", request), live("exp", NOW - 3_600_000)];
        let left = left_overs(&identifiers, &sessions, NOW);
        assert_eq!(left.keep, [kept(&identifiers[0], "run", request)]);
        assert_eq!(left.withdraw, identifiers[1..]);
    }

    #[test]
    fn what_is_not_a_cache_reminder_is_left_alone() {
        let identifiers: Vec<String> = ["weekly-report:2026-W49", WEEKLY_FAILED_TAG, "other", "cache", "cache:abc", "cache:abc:x"].iter().map(|s| s.to_string()).collect();
        let left = left_overs(&identifiers, &[], i64::MAX);
        assert!(left.withdraw.is_empty() && left.keep.is_empty(), "{left:?}");
    }

    #[test]
    fn a_session_tag_says_which_cache_it_told_about() {
        assert_eq!(told_by("cache:abc:42:99"), Some(Told { session_id: "abc".into(), request_ms: 42, expires_ms: Some(99) }));
        assert_eq!(told_by("cache:abc:42"), Some(Told { session_id: "abc".into(), request_ms: 42, expires_ms: None }));
        assert_eq!(told_by("cache:many:42"), None);
        assert_eq!(told_by("weekly-report:2026-W49"), None);
    }

    #[test]
    fn a_click_on_an_outdated_reminder_is_told_why() {
        assert_eq!(outdated_notice(Outdated::Expired), "这个缓存已经过期");
        assert_eq!(outdated_notice(Outdated::Renewed), "这条提醒已经过时：会话之后又发过请求，缓存已经续上");
        let n = outdated_notification(Outdated::Expired);
        assert_eq!((n.tag.as_ref(), n.title.as_ref()), (STALE_CLICK_TAG, "这个缓存已经过期"));
        assert!(n.actions.is_empty());
        // clicking the banner asks for nothing, and is not mistaken for a cache reminder
        let click = SystemNotificationResponse { tag: STALE_CLICK_TAG.into(), action_id: None };
        assert_eq!(command_for(&click), None);
        assert!(is_click_without_command(&click));
        assert_eq!(parse_tag(STALE_CLICK_TAG), None);
    }

    #[test]
    fn context_in_notifications_is_in_wan() {
        assert_eq!(context_cn(152_000), "15 万");
        assert_eq!(context_cn(50_000), "5 万");
        assert_eq!(context_cn(52_000), "5.2 万");
        assert_eq!(context_cn(623_593), "62 万");
    }

    #[test]
    fn tags_round_trip_and_leave_room_for_more_fields() {
        let session = |id: &str, request_ms, expires_ms| Some(Tag::Session { id: id.into(), request_ms, expires_ms });
        assert_eq!(parse_tag(&tag_session("abc-1", 42, 99)), session("abc-1", 42, Some(99)));
        assert_eq!(parse_tag(&tag_many(9)), Some(Tag::Many { at_ms: 9 }));
        assert_eq!(parse_tag("cache:abc:42"), session("abc", 42, None), "as v1.4.0 and before wrote it");
        assert_eq!(parse_tag("cache:abc:42:99:more"), session("abc", 42, Some(99)));
        assert_eq!(parse_tag("cache:abc:42:extra"), session("abc", 42, None));
        for bad in ["", "cache", "cache:abc", "cache:abc:x", "other:abc:1"] {
            assert_eq!(parse_tag(bad), None, "{bad}");
        }
    }

    #[test]
    fn any_session_tag_reads_back_and_no_string_breaks_the_parser() {
        let mut seed: u64 = 0x5eed_2026_1209;
        let mut next = move |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        const ID: &[char] = &['a', 'f', '0', '9', '-', '_'];
        const ANY: &[char] = &['c', 'a', 'h', 'e', 'm', 'n', 'y', ':', ':', ':', '1', '-', '中'];
        for _ in 0..2_000 {
            let id: String = (0..1 + next(36)).map(|_| ID[next(ID.len() as u64) as usize]).collect();
            let (request_ms, expires_ms) = (next(1 << 31) as i64, next(1 << 31) as i64);
            assert_eq!(parse_tag(&tag_session(&id, request_ms, expires_ms)), Some(Tag::Session { id, request_ms, expires_ms: Some(expires_ms) }));
            let junk: String = (0..next(24)).map(|_| ANY[next(ANY.len() as u64) as usize]).collect();
            let _ = parse_tag(&format!("cache:{junk}"));
            let _ = parse_tag(&junk);
        }
    }

    #[test]
    fn a_click_goes_to_the_session_or_opens_the_menu() {
        let response = |tag: String, action: Option<&str>| SystemNotificationResponse { tag: tag.into(), action_id: action.map(Into::into) };
        let one = tag_session("abc", 1, 2);
        for action in [None, Some("go"), Some("default"), Some("com.apple.UNNotificationDefaultActionIdentifier")] {
            assert_eq!(command_for(&response(one.clone(), action)), Some(ResidentCommand::GoToSession("abc".into())), "{action:?}");
            assert_eq!(command_for(&response(tag_many(5), action)), Some(ResidentCommand::ShowMenu), "{action:?}");
        }
        assert_eq!(command_for(&response(one, Some("dismiss-all"))), None);
        assert_eq!(command_for(&response("something-else".into(), None)), None);
    }

    #[test]
    fn the_weekly_notification_names_its_week_calls_and_cost() {
        let n = weekly_notification("2026-W49", 73_709, "$4,591.82");
        assert_eq!(n.tag, "weekly-report:2026-W49");
        assert_eq!(n.title, "2026-W49 周报已就绪");
        assert_eq!(n.body, "本周 73,709 次调用 · API 等值花费 $4,591.82 · 点按生成并在浏览器打开");
        assert!(n.actions.is_empty());
        assert_eq!(parse_tag(&n.tag), None, "not a cache tag");
        // a week whose calls have no public price: the calls say there was activity
        assert_eq!(weekly_notification("2026-W49", 12, "—").body, "本周 12 次调用 · API 等值花费 — · 点按生成并在浏览器打开");
    }

    /// S1: a click on the failure notice asks for nothing, but it is still a click: the reopen
    /// macOS sends after it must not bring the window out (`live_ui.rs`). A dismissal is not one.
    #[test]
    fn a_click_on_the_failure_notice_is_a_click_without_a_command() {
        let response = |tag: &str, action: Option<&str>| SystemNotificationResponse { tag: tag.to_owned().into(), action_id: action.map(Into::into) };
        for action in [None, Some("com.apple.UNNotificationDefaultActionIdentifier")] {
            let click = response(WEEKLY_FAILED_TAG, action);
            assert_eq!(command_for(&click), None);
            assert!(is_click_without_command(&click), "{action:?}");
        }
        assert!(!is_click_without_command(&response(WEEKLY_FAILED_TAG, Some("com.apple.UNNotificationDismissActionIdentifier"))));
        // the others carry a command (or are not ours)
        assert!(!is_click_without_command(&response("weekly-report:2026-W49", None)));
        assert!(!is_click_without_command(&response(&tag_session("abc", 1, 2), None)));
        assert!(!is_click_without_command(&response("something-else", None)));
    }

    #[test]
    fn a_click_on_the_weekly_notification_opens_that_weeks_report() {
        let response = |tag: &str, action: Option<&str>| SystemNotificationResponse { tag: tag.to_owned().into(), action_id: action.map(Into::into) };
        let tag = weekly_notification("2026-W49", 1, "$1.00").tag.to_string();
        for action in [None, Some("default"), Some("com.apple.UNNotificationDefaultActionIdentifier")] {
            assert_eq!(command_for(&response(&tag, action)), Some(ResidentCommand::OpenWeeklyReport(Some("2026-W49".into()))), "{action:?}");
        }
        assert_eq!(command_for(&response(&tag, Some("com.apple.UNNotificationDismissActionIdentifier"))), None);
        // a week that is not one, a failure notice and a tag of a later version do nothing
        for tag in ["weekly-report:", "weekly-report:2026-W99", "weekly-report:soon", WEEKLY_FAILED_TAG] {
            assert_eq!(command_for(&response(tag, None)), None, "{tag}");
        }
        assert_eq!(command_for(&response("weekly-report:2026-W01:extra", None)), Some(ResidentCommand::OpenWeeklyReport(Some("2026-W01".into()))));
    }

    #[test]
    fn a_failed_report_is_a_notification_that_says_why() {
        let n = weekly_failed_notification("2026-W49", "open index: no such file\nmore");
        assert_eq!(n.tag, WEEKLY_FAILED_TAG);
        assert_eq!(n.title, "2026-W49 周报生成失败");
        assert_eq!(n.body, "open index: no such file more");
        let long = weekly_failed_notification("2026-W49", &"x".repeat(400));
        assert!(long.body.chars().count() <= 201, "{}", long.body.len());
    }
}
