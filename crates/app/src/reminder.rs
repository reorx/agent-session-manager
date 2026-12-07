//! The words of the cache reminder: the menu's Warm Caches rows and the system notifications,
//! as pure functions of what `core::live::policy` found. The menu's labels and the notification
//! buttons are English like the rest of the menu; a notification's title and body are Chinese.

use agent_session_core::live::{LiveStatus, policy::Warm};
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
    /// One session's cache, from the request that started it.
    Session { id: String, request_ms: i64 },
    /// Several at once, noticed at this time.
    Many { at_ms: i64 },
}

pub fn tag_session(id: &str, request_ms: i64) -> String {
    format!("cache:{id}:{request_ms}")
}

pub fn tag_many(at_ms: i64) -> String {
    format!("cache:many:{at_ms}")
}

/// `cache:<id>:<request>` or `cache:many:<at>`; anything after the second number is for later versions.
pub fn parse_tag(tag: &str) -> Option<Tag> {
    let mut parts = tag.splitn(3, ':');
    (parts.next()? == "cache").then_some(())?;
    let id = parts.next()?;
    let number = parts.next()?.split(':').next()?.parse::<i64>().ok()?;
    Some(if id == "many" { Tag::Many { at_ms: number } } else { Tag::Session { id: id.to_owned(), request_ms: number } })
}

/// The notification for caches that are about to expire; `None` for none.
pub fn notification(due: &[(Warm, Shown)], at_ms: i64) -> Option<SystemNotification> {
    match due {
        [] => None,
        [(w, shown)] => {
            let waiting = if w.status == LiveStatus::Waiting { "（在等你确认）" } else { "" };
            let line = shown.line();
            let sep = if line.is_empty() { "" } else { " · " };
            Some(SystemNotification {
                tag: tag_session(&w.session_id, w.request_ms).into(),
                title: format!("缓存 {} 分钟后过期", minutes_up(w.remaining_ms)).into(),
                body: format!("{line}{sep}{} token{waiting}", context_cn(w.context)).into(),
                actions: vec![SystemNotificationAction { id: GO_ACTION.into(), label: GO_LABEL.into() }],
            })
        }
        many => {
            let soonest_last = many.iter().map(|(w, _)| w.remaining_ms).max().unwrap_or(0);
            let mut lines: Vec<String> = many.iter().take(BODY_LINES).map(|(_, shown)| shown.line()).collect();
            if many.len() > BODY_LINES {
                lines.push(format!("…共 {} 个", many.len()));
            }
            Some(SystemNotification {
                tag: tag_many(at_ms).into(),
                title: format!("{} 个会话的缓存 {} 分钟内过期", many.len(), minutes_up(soonest_last)).into(),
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

/// A click on the notice that a report failed: it asks for nothing, but macOS activates the app
/// and asks it to reopen right after, which must leave the window where it was (`live_ui.rs`).
pub fn is_click_without_command(response: &SystemNotificationResponse) -> bool {
    clicked(response) && response.tag.as_ref() == WEEKLY_FAILED_TAG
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

    #[test]
    fn one_session_gets_a_notification_with_a_button() {
        let due = [(warm("abc", 10, true, LiveStatus::Idle, 152_000), shown())];
        let n = notification(&due, 5).unwrap();
        assert_eq!(n.title, "缓存 10 分钟后过期");
        assert_eq!(n.body, "cw_edge · Fix login flow · 15 万 token");
        assert_eq!(n.tag, "cache:abc:1000");
        assert_eq!(n.actions, [SystemNotificationAction { id: "go".into(), label: "Go to Session".into() }]);
    }

    #[test]
    fn the_minutes_are_what_is_left_and_a_prompt_is_said() {
        let due = [(warm("abc", 4, true, LiveStatus::Waiting, 52_000), shown())];
        let n = notification(&due, 5).unwrap();
        assert_eq!(n.title, "缓存 4 分钟后过期");
        assert_eq!(n.body, "cw_edge · Fix login flow · 5.2 万 token（在等你确认）");
    }

    #[test]
    fn several_sessions_are_one_notification_without_a_button() {
        let due: Vec<_> = (0..3).map(|n| (warm(&format!("s{n}"), 10 - n, true, LiveStatus::Idle, 90_000), Shown { project: format!("p{n}"), title: format!("t{n}") })).collect();
        let n = notification(&due, 777).unwrap();
        assert_eq!(n.title, "3 个会话的缓存 10 分钟内过期");
        assert_eq!(n.body, "p0 · t0\np1 · t1\np2 · t2");
        assert_eq!(n.tag, "cache:many:777");
        assert!(n.actions.is_empty());
        let many: Vec<_> = (0..7).map(|n| (warm(&format!("s{n}"), 9, true, LiveStatus::Idle, 90_000), shown())).collect();
        assert!(notification(&many, 1).unwrap().body.ends_with("\n…共 7 个"));
        assert_eq!(notification(&[], 1), None);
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
        assert_eq!(parse_tag(&tag_session("abc-1", 42)), Some(Tag::Session { id: "abc-1".into(), request_ms: 42 }));
        assert_eq!(parse_tag(&tag_many(9)), Some(Tag::Many { at_ms: 9 }));
        assert_eq!(parse_tag("cache:abc:42:extra"), Some(Tag::Session { id: "abc".into(), request_ms: 42 }));
        for bad in ["", "cache", "cache:abc", "cache:abc:x", "other:abc:1"] {
            assert_eq!(parse_tag(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_click_goes_to_the_session_or_opens_the_menu() {
        let response = |tag: String, action: Option<&str>| SystemNotificationResponse { tag: tag.into(), action_id: action.map(Into::into) };
        let one = tag_session("abc", 1);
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
        assert!(!is_click_without_command(&response(&tag_session("abc", 1), None)));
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
