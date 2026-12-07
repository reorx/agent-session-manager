//! Behavior: the weekly report in the app, in the headless window. Reports are made for real
//! by the reader thread from the fixture ledgers into the throw-away directory; the browser is
//! not opened (`WeeklyState::opened` records what would have been) and no notification leaves
//! the test platform. The Friday reminder is checked on a clock the test gives
//! (`check_weekly_reminder(now_ms)`), never on the real one.

use chrono::{Local, TimeZone};
use gpui_kit::SystemNotificationResponse;

use super::*;
use crate::live::LiveConfig;
use crate::reminder::WEEKLY_FAILED_TAG;
use crate::resident::ResidentCommand;
use crate::settings::ViewState;
use crate::weekly::{REDACT_SELECTOR, WeekChoice, current_monday};

/// `2026-09-11 17:30` local and so on: the fixture's calls are on 2026-09-01..10, so 2026-W37
/// (Monday 09-07) has some and 2026-W38 none.
fn local_ms(day: u32, hour: u32, minute: u32) -> i64 {
    Local.with_ymd_and_hms(2026, 9, day, hour, minute, 0).single().unwrap().timestamp_millis()
}

/// The app as a person runs it as far as the reminder goes (this launch may send it), without
/// the live thread: the test calls the check itself. `state` is the `state.json` it starts with.
fn launch_allowed(cx: &mut TestAppContext, state: Option<ViewState>) -> Harness {
    let h = start_full(
        cx,
        move |dir| {
            let state = state.unwrap_or(ViewState { resident_notice_shown: true, ..Default::default() });
            state.save(&dir.join("state.json")).unwrap();
        },
        |_| {},
        |dir| dir.join("index.sqlite"),
        default_agy,
        |_| LiveConfig { weekly_reminder: true, ..LiveConfig::default() },
    );
    // notifications are only delivered by an app with an identity
    cx.update(|cx| cx.set_app_identity("com.example.asm-test", "ASM Test"));
    wait_until(cx, &h, "the start-up scan", |app, cx| matches!(app.index_status, IndexStatus::Idle(_)) && shown_rows(app, cx) > 0);
    wait_until(cx, &h, "the ledger", usage_loaded);
    h
}

fn check_reminder(cx: &mut TestAppContext, h: &Harness, now_ms: i64) {
    h.app.update(cx, |app, cx| app.check_weekly_reminder(now_ms, cx));
    cx.run_until_parked();
}

fn weekly_notifications(cx: &mut TestAppContext) -> Vec<gpui_kit::SystemNotification> {
    cx.shown_system_notifications().into_iter().filter(|n| n.tag.starts_with("weekly-report")).collect()
}

fn opened(cx: &mut TestAppContext, h: &Harness) -> Vec<std::path::PathBuf> {
    h.app.read_with(cx, |app, _| app.weekly.opened.clone())
}

fn wait_for_report(cx: &mut TestAppContext, h: &Harness, count: usize) {
    wait_until(cx, h, "the report", |app, _| app.weekly.opened.len() >= count && app.weekly.making.is_empty());
}

fn wait_for_answer(cx: &mut TestAppContext, h: &Harness) {
    wait_until(cx, h, "the reader's answer", |app, _| app.weekly.making.is_empty());
}

/// Asks for a report as the menus do, and returns before the reader's answer can come (no
/// `run_until_parked`): what the user sees at once.
fn ask_for(cx: &mut TestAppContext, h: &Harness, week: Option<&str>) {
    let app = h.app.clone();
    let week = week.map(str::to_owned);
    in_window(cx, h, |window, cx| app.update(cx, |app, cx| app.weekly_report(week, window, cx)));
}

fn dock_icon_offs(cx: &mut TestAppContext, h: &Harness) -> usize {
    h.app.read_with(cx, |app, _| app.live.dock_icon_offs)
}

fn hide(cx: &mut TestAppContext, h: &Harness) {
    close_like_the_red_button(cx, h);
    assert!(hidden(cx, h), "the window is in the menu bar");
}

fn this_week() -> (String, String, String) {
    let monday = current_monday(crate::now_ms(), &Local);
    let [a, b, c] = WeekChoice::ALL.map(|w| w.iso_week(monday));
    (a, b, c)
}

#[gpui_kit::test]
fn the_usage_menu_makes_a_week_and_opens_it_in_the_browser(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    let (_, last, before) = this_week();
    click_on(cx, &h, "toolbar-usage-weekly");
    click_on(cx, &h, "weekly-last");
    wait_for_report(cx, &h, 1);
    let report = h._dir.path().join(format!("reports/weekly-{last}.html"));
    assert_eq!(opened(cx, &h), [report.clone()], "the browser gets the file beside the index");
    let html = std::fs::read_to_string(&report).unwrap();
    assert!(html.contains(&format!(r#""iso_week":"{last}""#)) && html.contains(r#""redacted":false"#) && html.contains(r#""hide_cost":false"#));
    assert!(notices(cx, &h).iter().any(|n| n.starts_with(&format!("{last} 周报已在浏览器打开"))), "{:?}", notices(cx, &h));

    // the week before, and this week so far
    click_on(cx, &h, "toolbar-usage-weekly");
    click_on(cx, &h, "weekly-before");
    wait_for_report(cx, &h, 2);
    click_on(cx, &h, "toolbar-usage-weekly");
    click_on(cx, &h, "weekly-this");
    wait_for_report(cx, &h, 3);
    let names: Vec<String> = opened(cx, &h).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    let (this, _, _) = this_week();
    assert_eq!(names, [format!("weekly-{last}.html"), format!("weekly-{before}.html"), format!("weekly-{this}.html")]);
    // the session table's selection and its reads are untouched by all this
    assert!(h.app.read_with(cx, |app, _| app.selected.is_some()));
}

#[gpui_kit::test]
fn redact_is_a_saved_switch_of_the_usage_menu_and_there_is_no_hide_cost(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    click_on(cx, &h, "toolbar-usage-weekly");
    assert!(gpui_kit::VisualTestContext::from_window(h.window, cx).debug_bounds("weekly-hide-cost").is_none());
    click_on(cx, &h, REDACT_SELECTOR);
    assert!(h.app.read_with(cx, |app, _| app.weekly.redact));
    assert!(saved_state(&h).weekly_report_redact, "saved at once");
    click_on(cx, &h, "toolbar-usage-weekly");
    click_on(cx, &h, "weekly-last");
    wait_for_report(cx, &h, 1);
    let html = std::fs::read_to_string(&opened(cx, &h)[0]).unwrap();
    assert!(html.contains(r#""redacted":true"#) && html.contains(r#""hide_cost":false"#), "redacted, amounts kept");
    // and off again
    click_on(cx, &h, "toolbar-usage-weekly");
    click_on(cx, &h, REDACT_SELECTOR);
    assert!(!saved_state(&h).weekly_report_redact);
}

/// The menu bar's Open Weekly Report makes this week's report and leaves the window off screen.
#[gpui_kit::test]
fn open_weekly_report_from_the_menu_bar_leaves_the_window_hidden(cx: &mut TestAppContext) {
    let h = launch_noticed(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    hide(cx, &h);
    menu_command(cx, &h, ResidentCommand::OpenWeeklyReport(None));
    wait_for_report(cx, &h, 1);
    let (this, _, _) = this_week();
    assert_eq!(opened(cx, &h), [h._dir.path().join(format!("reports/weekly-{this}.html"))]);
    assert!(hidden(cx, &h), "the browser comes forward, not the window");
    assert!(!h.app.read_with(cx, |app, _| app.live.effects.iter().any(|e| e == "bring forward")));
}

/// A report that cannot be made says so: in the window while it is on screen, as a notification
/// while it is not.
#[gpui_kit::test]
fn a_report_that_fails_says_why_where_it_can_be_seen(cx: &mut TestAppContext) {
    let h = launch_noticed(cx);
    cx.update(|cx| cx.set_app_identity("com.example.asm-test", "ASM Test"));
    wait_until(cx, &h, "the ledger", usage_loaded);
    // a week that has not started
    menu_command(cx, &h, ResidentCommand::OpenWeeklyReport(Some("2099-W10".into())));
    wait_for_answer(cx, &h);
    assert!(notices(cx, &h).iter().any(|n| n.starts_with("2099-W10 周报生成失败") && n.contains("has not started")), "{:?}", notices(cx, &h));
    assert!(opened(cx, &h).is_empty());
    assert!(weekly_notifications(cx).is_empty(), "the window said it");

    hide(cx, &h);
    menu_command(cx, &h, ResidentCommand::OpenWeeklyReport(Some("2099-W11".into())));
    wait_for_answer(cx, &h);
    let shown = weekly_notifications(cx);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!((shown[0].tag.as_ref(), shown[0].title.as_ref()), (WEEKLY_FAILED_TAG, "2099-W11 周报生成失败"));
    assert!(hidden(cx, &h));
    // a click on it does nothing, also through the reopen macOS sends right after the click (S1)
    cx.simulate_system_notification_response(SystemNotificationResponse { tag: WEEKLY_FAILED_TAG.into(), action_id: None });
    cx.run_until_parked();
    menu_command(cx, &h, ResidentCommand::Reopen);
    assert!(hidden(cx, &h), "the click's reopen leaves the window hidden");
    assert!(h.app.read_with(cx, |app, _| app.weekly.making.is_empty()));
    // a reopen that is not the click's (Finder, later) shows it as before
    pass_ms(cx, 2_500);
    menu_command(cx, &h, ResidentCommand::Reopen);
    assert!(!hidden(cx, &h));
}

/// U1: a report asked for in the window says so at once, and its answer takes the notice's place.
/// Asked again while it is being made, the same week is not made twice.
#[gpui_kit::test]
fn a_report_asked_for_says_it_is_being_made_until_its_answer_comes(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    let (_, last, before) = this_week();
    ask_for(cx, &h, Some(&last));
    assert_eq!(notices(cx, &h).last().map(String::as_str), Some(format!("{last} 周报生成中…").as_str()), "said before the answer");
    ask_for(cx, &h, Some(&last));
    h.app.read_with(cx, |app, _| assert_eq!(app.weekly.making, [(last.clone(), false)], "asked once"));
    assert_eq!(notices(cx, &h).iter().filter(|n| n.contains("生成中")).count(), 1, "{:?}", notices(cx, &h));
    // a different week is a report of its own; the reader answers in order, so a second report
    // of `last` would have been opened before it
    ask_for(cx, &h, Some(&before));
    wait_for_report(cx, &h, 2);
    let names: Vec<String> = opened(cx, &h).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, [format!("weekly-{last}.html"), format!("weekly-{before}.html")]);
    // each answer took its notice's place
    h.app.read_with(cx, |app, _| assert_eq!(app.weekly.withdrawn, [last.clone(), before.clone()]));
    let said = notices(cx, &h);
    let opened_at = said.iter().position(|n| n.starts_with(&format!("{last} 周报已在浏览器打开"))).expect("the answer is said");
    assert!(said[..opened_at].iter().any(|n| *n == format!("{last} 周报生成中…")));
    // once made, the same week can be asked for again
    ask_for(cx, &h, Some(&last));
    wait_for_report(cx, &h, 3);
}

/// U1 with the window closed: the menu bar item says a report is being made, and no notification
/// does; a second click on Open Weekly Report meanwhile asks for nothing more.
#[gpui_kit::test]
fn from_the_menu_bar_a_report_being_made_shows_on_the_item_not_in_a_notification(cx: &mut TestAppContext) {
    let h = launch_noticed(cx);
    cx.update(|cx| cx.set_app_identity("com.example.asm-test", "ASM Test"));
    wait_until(cx, &h, "the ledger", usage_loaded);
    hide(cx, &h);
    let said = notices(cx, &h).len();
    let (this, _, _) = this_week();
    ask_for(cx, &h, None);
    ask_for(cx, &h, None);
    h.app.read_with(cx, |app, _| {
        let view = app.resident_view.as_ref().unwrap();
        assert_eq!(view.weekly_making.as_deref(), Some(this.as_str()));
        assert!(view.title.ends_with(" · Report…"), "{}", view.title);
        assert_eq!(app.weekly.making.len(), 1, "asked once");
    });
    assert_eq!(notices(cx, &h).len(), said, "no notice for a window that is not on screen");
    wait_for_report(cx, &h, 1);
    assert!(weekly_notifications(cx).is_empty(), "no system notification either");
    h.app.read_with(cx, |app, _| {
        let view = app.resident_view.as_ref().unwrap();
        assert_eq!(view.weekly_making, None, "gone with the answer");
        assert!(!view.title.contains("Report"), "{}", view.title);
    });
    assert_eq!(opened(cx, &h).len(), 1);
    assert!(hidden(cx, &h));
}

/// A redacted report has a file of its own beside the plain one.
#[gpui_kit::test]
fn a_redacted_report_does_not_replace_the_plain_one(cx: &mut TestAppContext) {
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    let (_, last, _) = this_week();
    ask_for(cx, &h, Some(&last));
    wait_for_report(cx, &h, 1);
    h.app.update(cx, |app, cx| app.toggle_weekly_redact(cx));
    ask_for(cx, &h, Some(&last));
    wait_for_report(cx, &h, 2);
    let reports = h._dir.path().join("reports");
    assert_eq!(opened(cx, &h), [reports.join(format!("weekly-{last}.html")), reports.join(format!("weekly-{last}-redacted.html"))]);
    assert!(std::fs::read_to_string(reports.join(format!("weekly-{last}.html"))).unwrap().contains(r#""redacted":false"#));
}

/// M5: a click on a notification activates the app, and macOS brought the Dock icon back with it
/// though the window stayed hidden. While the window is hidden after a click (its reopen, and a
/// moment later), the app puts the Accessory policy back; a click that shows the window leaves
/// the Dock icon to it.
#[gpui_kit::test]
fn a_notification_click_that_leaves_the_window_hidden_keeps_the_dock_icon_off(cx: &mut TestAppContext) {
    let h = launch_noticed(cx);
    cx.update(|cx| cx.set_app_identity("com.example.asm-test", "ASM Test"));
    wait_until(cx, &h, "the ledger", usage_loaded);
    hide(cx, &h);
    cx.simulate_system_notification_response(SystemNotificationResponse { tag: WEEKLY_FAILED_TAG.into(), action_id: None });
    cx.run_until_parked();
    menu_command(cx, &h, ResidentCommand::Reopen);
    assert!(hidden(cx, &h));
    assert_eq!(dock_icon_offs(cx, &h), 1, "at the click's reopen");
    pass_ms(cx, 2_500);
    assert_eq!(dock_icon_offs(cx, &h), 2, "and once the click is over");
    // a click whose reopen never comes is settled too
    cx.simulate_system_notification_response(SystemNotificationResponse { tag: WEEKLY_FAILED_TAG.into(), action_id: None });
    pass_ms(cx, 2_500);
    assert_eq!(dock_icon_offs(cx, &h), 3);

    // the window on screen: nothing to keep off
    menu_command(cx, &h, ResidentCommand::OpenSessions);
    assert!(!hidden(cx, &h));
    cx.simulate_system_notification_response(SystemNotificationResponse { tag: WEEKLY_FAILED_TAG.into(), action_id: None });
    pass_ms(cx, 2_500);
    assert_eq!(dock_icon_offs(cx, &h), 3);
}

fn pass_ms(cx: &mut TestAppContext, ms: u64) {
    cx.executor().advance_clock(std::time::Duration::from_millis(ms));
    cx.run_until_parked();
}

static CLOCK_READS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Friday 2026-09-11 18:00 local, counting how often it is read.
fn counted_september_clock() -> i64 {
    CLOCK_READS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    local_ms(11, 18, 0)
}

/// S2: the Usage menu reckons its weeks when it opens, not each time the toolbar is drawn: a
/// window left on Usage across Monday 04:00 offers the new week at once.
#[gpui_kit::test]
fn the_usage_menu_reckons_its_weeks_when_it_opens(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering;
    let h = launch(cx);
    wait_until(cx, &h, "the ledger", usage_loaded);
    press(cx, &h, "ctrl-2");
    h.app.update(cx, |app, cx| {
        app.weekly.clock = counted_september_clock;
        cx.notify();
    });
    let window = gpui_kit::VisualTestContext::from_window(h.window, cx);
    for height in [1500., 1600.] {
        window.simulate_resize(gpui_kit::size(gpui_kit::px(1440.), gpui_kit::px(height)));
        window.run_until_parked();
    }
    assert_eq!(CLOCK_READS.load(Ordering::SeqCst), 0, "drawing the toolbar reads no clock");
    click_on(cx, &h, "toolbar-usage-weekly");
    assert!(CLOCK_READS.load(Ordering::SeqCst) > 0, "opening the menu does");
    click_on(cx, &h, "weekly-this");
    wait_for_report(cx, &h, 1);
    assert_eq!(opened(cx, &h), [h._dir.path().join("reports/weekly-2026-W37.html")], "the week of the clock at the opening");
}

#[gpui_kit::test]
fn the_friday_reminder_goes_out_once_a_week_from_half_past_five(cx: &mut TestAppContext) {
    let h = launch_allowed(cx, None);
    check_reminder(cx, &h, local_ms(11, 17, 29));
    check_reminder(cx, &h, local_ms(10, 18, 0));
    assert!(weekly_notifications(cx).is_empty(), "not before Friday 17:30");

    check_reminder(cx, &h, local_ms(11, 17, 30));
    let shown = weekly_notifications(cx);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!((shown[0].tag.as_ref(), shown[0].title.as_ref()), ("weekly-report:2026-W37", "2026-W37 周报已就绪"));
    assert!(shown[0].body.starts_with("本周 ") && shown[0].body.contains(" 次调用 · API 等值花费 $"), "{}", shown[0].body);
    assert_eq!(saved_state(&h).last_weekly_reminder_week.as_deref(), Some("2026-W37"), "remembered at once");

    for later in [local_ms(11, 17, 45), local_ms(11, 23, 0)] {
        check_reminder(cx, &h, later);
    }
    assert_eq!(weekly_notifications(cx).len(), 1, "once a week");
    // the next Friday has no calls: nothing to look at
    check_reminder(cx, &h, local_ms(18, 18, 0));
    assert_eq!(weekly_notifications(cx).len(), 1);
}

/// S4: "本周有活动" is a call, priced or not. 2026-W39's only call is of a model without a public
/// price: the week is reminded, its cost said as unknown.
#[gpui_kit::test]
fn a_week_whose_calls_have_no_price_is_still_reminded(cx: &mut TestAppContext) {
    let h = start_full(
        cx,
        |dir| ViewState { resident_notice_shown: true, ..Default::default() }.save(&dir.join("state.json")).unwrap(),
        |claude| append_response(claude, S1, "msg_unpriced_w39", "claude-mystery-9", local_ms(23, 10, 0)),
        |dir| dir.join("index.sqlite"),
        default_agy,
        |_| LiveConfig { weekly_reminder: true, ..LiveConfig::default() },
    );
    cx.update(|cx| cx.set_app_identity("com.example.asm-test", "ASM Test"));
    wait_until(cx, &h, "the start-up scan", |app, _| matches!(app.index_status, IndexStatus::Idle(_)));
    wait_until(cx, &h, "the ledger", usage_loaded);
    check_reminder(cx, &h, local_ms(25, 18, 0));
    let shown = weekly_notifications(cx);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0].tag.as_ref(), "weekly-report:2026-W39");
    assert_eq!(shown[0].body.as_ref(), "本周 1 次调用 · API 等值花费 — · 点按生成并在浏览器打开");
}

#[gpui_kit::test]
fn a_week_already_reminded_in_an_earlier_run_is_not_reminded_again(cx: &mut TestAppContext) {
    let h = launch_allowed(cx, Some(ViewState { resident_notice_shown: true, last_weekly_reminder_week: Some("2026-W37".into()), ..Default::default() }));
    check_reminder(cx, &h, local_ms(11, 18, 0));
    assert!(weekly_notifications(cx).is_empty());
}

#[gpui_kit::test]
fn the_menu_bar_switch_turns_the_reminder_off_and_is_saved(cx: &mut TestAppContext) {
    let h = launch_allowed(cx, None);
    assert!(h.app.read_with(cx, |app, _| app.resident_view.as_ref().unwrap().weekly_reminder), "on by default: the menu item is checked");
    menu_command(cx, &h, ResidentCommand::ToggleWeeklyReminder);
    assert!(!h.app.read_with(cx, |app, _| app.resident_view.as_ref().unwrap().weekly_reminder));
    assert!(!saved_state(&h).weekly_report_reminder);
    check_reminder(cx, &h, local_ms(11, 18, 0));
    assert!(weekly_notifications(cx).is_empty(), "switched off");
    menu_command(cx, &h, ResidentCommand::ToggleWeeklyReminder);
    assert!(saved_state(&h).weekly_report_reminder);
    check_reminder(cx, &h, local_ms(11, 18, 0));
    assert_eq!(weekly_notifications(cx).len(), 1);
}

/// A `state.json` of 1.3.0 (no weekly fields): the reminder is on, the menu item checked.
#[gpui_kit::test]
fn an_old_state_file_has_the_reminder_on(cx: &mut TestAppContext) {
    let h = start_full(
        cx,
        |dir| std::fs::write(dir.join("state.json"), r#"{"mode":"Title","resident_notice_shown":true,"view":"Usage"}"#).unwrap(),
        |_| {},
        |dir| dir.join("index.sqlite"),
        default_agy,
        |_| LiveConfig { weekly_reminder: true, ..LiveConfig::default() },
    );
    cx.update(|cx| cx.set_app_identity("com.example.asm-test", "ASM Test"));
    wait_until(cx, &h, "the start-up scan", |app, _| matches!(app.index_status, IndexStatus::Idle(_)));
    wait_until(cx, &h, "the ledger", usage_loaded);
    h.app.read_with(cx, |app, _| {
        assert!(app.weekly.reminder && !app.weekly.redact && app.weekly.last_week.is_none());
        assert!(app.resident_view.as_ref().unwrap().weekly_reminder);
    });
    check_reminder(cx, &h, local_ms(11, 18, 0));
    assert_eq!(weekly_notifications(cx).len(), 1);
}

/// The test harness (and a scripted tour, `AppPaths::from_env`) never sends the reminder, though
/// the switch is on.
#[gpui_kit::test]
fn a_launch_that_does_not_allow_it_never_sends_the_reminder(cx: &mut TestAppContext) {
    let h = launch_noticed(cx);
    cx.update(|cx| cx.set_app_identity("com.example.asm-test", "ASM Test"));
    wait_until(cx, &h, "the ledger", usage_loaded);
    h.app.read_with(cx, |app, _| assert!(app.weekly.reminder && !app.weekly.allowed));
    check_reminder(cx, &h, local_ms(11, 18, 0));
    assert!(weekly_notifications(cx).is_empty());
    assert_eq!(saved_state(&h).last_weekly_reminder_week, None);
}

/// A click on the Friday notification makes that week's report (not the week of the click) and
/// opens it; the reopen the click brings leaves the window hidden.
#[gpui_kit::test]
fn a_click_on_the_reminder_opens_its_weeks_report_and_keeps_the_window_hidden(cx: &mut TestAppContext) {
    let h = launch_allowed(cx, None);
    check_reminder(cx, &h, local_ms(11, 18, 0));
    let tag = weekly_notifications(cx)[0].tag.clone();
    hide(cx, &h);
    cx.simulate_system_notification_response(SystemNotificationResponse { tag, action_id: None });
    cx.run_until_parked();
    // macOS activates the app on the click and, with no window on screen, asks it to reopen
    menu_command(cx, &h, ResidentCommand::Reopen);
    wait_for_report(cx, &h, 1);
    let report = h._dir.path().join("reports/weekly-2026-W37.html");
    assert_eq!(opened(cx, &h), [report.clone()]);
    let html = std::fs::read_to_string(&report).unwrap();
    assert!(html.contains(r#""iso_week":"2026-W37""#) && html.contains(r#""total_calls":"#));
    assert!(hidden(cx, &h), "the window stays where it was");
}
