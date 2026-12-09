//! Behavior: the cache reminder, in the headless window. The live thread is a real one, pointed
//! at a throw-away Claude directory (pid files of `sleep` processes, transcripts written here)
//! and at a fake `herdr` script; the clock runs ahead by an offset, so a cache an hour long is
//! ten minutes from its end at once. Nothing real is touched: no real herdr is run, no real
//! notification is posted and nothing is brought to the front.

use std::collections::HashSet;
use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command};

use gpui_kit::SystemNotificationResponse;
use serde_json::json;

use super::*;
use crate::live::{HerdrSetting, LiveConfig, LiveEvent, Snapshot};
use crate::reminder::{STALE_CLICK_TAG, Tag, clock_label, outdated_notice, parse_tag, tag_session};
use crate::live_ui::{FOCUS_FAILED_NOTICE, NOT_IN_HERDR_NOTICE, SESSION_ENDED_NOTICE};
use crate::notify_auth::{AuthEvent, AuthStatus};
use agent_session_core::live::policy::Outdated;
use agent_session_core::live::tail::{CacheWindow, TTL_1H_MS};
use agent_session_core::live::{LiveSession, LiveStatus, TerminalHint};
use crate::resident::ResidentCommand;

/// How far the clock runs ahead: a request made now is 50 minutes and 5 seconds old.
const OFFSET_MS: i64 = 50 * 60_000 + 5_000;
const ALPHA_PROJECT_DIR: &str = "-Users-me-Code-alpha";
const CWD: &str = "/Users/me/Code/alpha";

struct Rig {
    h: Harness,
    children: Vec<Child>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// One session the rig starts.
struct Spec {
    id: &'static str,
    /// What the pid file says (`idle`, `waiting`, `busy`).
    status: &'static str,
    one_hour: bool,
    context: u64,
    /// How long ago its last request started (negative: later than now).
    age_ms: i64,
    entrypoint: &'static str,
}

impl Spec {
    fn idle(id: &'static str) -> Spec {
        Spec { id, status: "idle", one_hour: true, context: 152_000, age_ms: 0, entrypoint: "cli" }
    }
}

impl Rig {
    fn launch(cx: &mut TestAppContext, offset_ms: i64) -> Rig {
        let h = start_full(
            cx,
            |dir| {
                let bin = dir.join("bin");
                std::fs::create_dir_all(&bin).unwrap();
                let script = bin.join("herdr");
                std::fs::write(
                    &script,
                    "#!/bin/bash\nhere=\"$(cd \"$(dirname \"$0\")\" && pwd)\"\ncase \"$1 $2\" in\n  \"agent list\") cat \"$here/agents.json\" ;;\n  \"agent focus\") echo \"$3\" >> \"$here/focus.log\"; if [ \"$3\" = gone ]; then echo 'no such pane' >&2; exit 1; fi ;;\n  *) echo \"$*\" >> \"$here/unexpected.log\"; exit 2 ;;\nesac\n",
                )
                .unwrap();
                std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
                std::fs::write(bin.join("agents.json"), r#"{"result":{"agents":[]}}"#).unwrap();
                // the first-close notice was answered on an earlier run: closing hides the window
                crate::settings::ViewState { resident_notice_shown: true, ..Default::default() }.save(&dir.join("state.json")).unwrap();
            },
            |_| {},
            |dir| dir.join("index.sqlite"),
            default_agy,
            move |dir| LiveConfig { enabled: true, herdr: HerdrSetting::Path(dir.join("bin/herdr")), poll_interval: Duration::from_millis(40), clock_offset_ms: offset_ms, weekly_reminder: false },
        );
        // notifications are only delivered by an app with an identity
        cx.update(|cx| cx.set_app_identity("com.example.asm-test", "ASM Test"));
        wait_until(cx, &h, "the start-up scan", |app, cx| matches!(app.index_status, IndexStatus::Idle(_)) && shown_rows(app, cx) > 0);
        Rig { h, children: Vec::new() }
    }

    fn claude(&self) -> std::path::PathBuf {
        self.h._dir.path().join("claude")
    }

    fn herdr_dir(&self) -> std::path::PathBuf {
        self.h._dir.path().join("bin")
    }

    /// Starts a process, writes its pid file and a transcript that ends with a request of the
    /// given age (appended to the fixture's own when the session is one of the fixture's).
    /// Starts several at once: their pid files appear in one step (the directory is renamed into
    /// place), so that no beat of the thread can see some of them without the others.
    fn start_together(&mut self, specs: Vec<Spec>) {
        let sessions = self.claude().join("sessions");
        let staging = self.claude().join("sessions.staging");
        assert!(!sessions.exists(), "only for the first sessions of a rig");
        for spec in specs {
            self.start_in(&staging, spec);
        }
        std::fs::rename(staging, sessions).unwrap();
    }

    fn start(&mut self, spec: Spec) -> u32 {
        self.start_in(&self.claude().join("sessions"), spec)
    }

    /// `start`, with the pid file written into `sessions`.
    fn start_in(&mut self, sessions: &std::path::Path, spec: Spec) -> u32 {
        let child = Command::new("sleep").arg("600").spawn().unwrap();
        let pid = child.id();
        let started = agent_session_core::live::procs::start_time_ms(pid).unwrap();
        self.children.push(child);
        let pid_file = json!({"pid": pid, "sessionId": spec.id, "cwd": CWD, "startedAt": started, "kind": "interactive", "entrypoint": spec.entrypoint, "name": format!("name-{}", spec.id), "status": spec.status});
        self.write_request(&spec);
        std::fs::create_dir_all(sessions).unwrap();
        std::fs::write(sessions.join(format!("{pid}.json")), pid_file.to_string()).unwrap();
        pid
    }

    fn write_request(&self, spec: &Spec) {
        use std::io::Write;
        let at = chrono::Utc::now() - chrono::Duration::milliseconds(spec.age_ms);
        let ts = at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let mark = if spec.one_hour { json!({"type": "ephemeral", "ttl": "1h"}) } else { json!({"type": "ephemeral"}) };
        let request_id = format!("req-{}-{}", spec.id, at.timestamp_millis());
        let lines = [
            json!({"type": "user", "uuid": format!("u-{request_id}"), "sessionId": spec.id, "cwd": CWD, "timestamp": ts, "message": {"role": "user", "content": "keep going"}}),
            json!({"type": "api-request", "id": request_id, "sessionId": spec.id, "timestamp": ts, "querySource": "repl_main_thread",
                   "cacheControl": [{"path": ["system", 1], "value": mark}, {"path": ["messages", 1, "content"], "value": mark}]}),
            json!({"type": "assistant", "uuid": format!("a-{request_id}"), "sessionId": spec.id, "cwd": CWD, "timestamp": ts, "requestRef": request_id, "isSidechain": false,
                   "message": {"id": format!("m-{request_id}"), "role": "assistant", "model": "claude-opus-5", "content": [{"type": "text", "text": "ok"}], "stop_reason": "end_turn",
                               "usage": {"input_tokens": 1000, "output_tokens": 5, "cache_creation_input_tokens": 1000, "cache_read_input_tokens": spec.context - 2000,
                                         "cache_creation": {"ephemeral_1h_input_tokens": 1000, "ephemeral_5m_input_tokens": 0}}}}),
        ];
        let dir = self.claude().join("projects").join(ALPHA_PROJECT_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(format!("{}.jsonl", spec.id))).unwrap();
        for line in lines {
            writeln!(file, "{line}").unwrap();
        }
    }

    /// The panes the fake herdr lists: (session id, pane id).
    fn set_panes(&self, panes: &[(&str, &str)]) {
        let agents: Vec<_> = panes
            .iter()
            .map(|(id, pane)| json!({"agent": "claude", "agent_session": {"agent": "claude", "kind": "id", "value": id}, "agent_status": "idle", "pane_id": pane, "focused": false}))
            .collect();
        std::fs::write(self.herdr_dir().join("agents.json"), json!({"result": {"agents": agents}}).to_string()).unwrap();
    }

    fn focus_log(&self) -> Vec<String> {
        std::fs::read_to_string(self.herdr_dir().join("focus.log")).map(|t| t.lines().map(str::to_owned).collect()).unwrap_or_default()
    }

    /// The fake herdr was only ever asked what it knows: nothing else of it ran.
    fn no_unexpected_herdr_call(&self) {
        assert!(!self.herdr_dir().join("unexpected.log").exists());
    }

    fn effects(&self, cx: &mut TestAppContext) -> Vec<String> {
        self.h.app.read_with(cx, |app, _| app.live.effects.clone())
    }
}

/// Waits until the live thread's snapshots show `want` sessions, and one more has come after.
fn wait_for_snapshot(cx: &mut TestAppContext, rig: &Rig, want: usize) {
    wait_until(cx, &rig.h, "a snapshot with the sessions", |app, _| app.live.snapshot.as_ref().is_some_and(|s| s.sessions.len() == want));
    let at = rig.h.app.read_with(cx, |app, _| app.live.snapshot.as_ref().map(|s| s.at_ms));
    wait_until(cx, &rig.h, "the next snapshot", |app, _| app.live.snapshot.as_ref().map(|s| s.at_ms) > at);
}

/// The local time of day the cache of a session's notification ends.
fn ends_at(tag: &str) -> String {
    let Some(Tag::Session { expires_ms: Some(expires), request_ms, .. }) = parse_tag(tag) else { panic!("no end in {tag}") };
    assert_eq!(expires - request_ms, TTL_1H_MS, "{tag}");
    clock_label(expires, &chrono::Local)
}

fn dismissed(cx: &mut TestAppContext) -> Vec<String> {
    cx.dismissed_system_notifications().iter().map(|t| t.to_string()).collect()
}

fn shown(cx: &mut TestAppContext) -> Vec<gpui_kit::SystemNotification> {
    cx.shown_system_notifications()
}

/// The thread and the store answer in real time: look again every few milliseconds until `ready`.
fn wait_for(cx: &mut TestAppContext, what: &str, ready: impl Fn(&mut TestAppContext) -> bool) {
    for _ in 0..500 {
        cx.run_until_parked();
        if ready(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out waiting for {what}");
}

fn wait_for_notifications(cx: &mut TestAppContext, count: usize) {
    wait_for(cx, "the notifications", |cx| shown(cx).len() >= count);
}

/// A few beats of the thread later, nothing more was said.
fn let_the_thread_beat(cx: &mut TestAppContext, rig: &Rig) {
    let at = rig.h.app.read_with(cx, |app, _| app.live.snapshot.as_ref().map(|s| s.at_ms));
    wait_until(cx, &rig.h, "more snapshots", |app, _| app.live.snapshot.as_ref().map(|s| s.at_ms) >= at.map(|t| t + 300));
}

fn click(cx: &mut TestAppContext, tag: &str, action: Option<&str>) {
    cx.simulate_system_notification_response(SystemNotificationResponse { tag: tag.to_owned().into(), action_id: action.map(|a| a.to_owned().into()) });
    cx.run_until_parked();
}

/// Closes the window into the menu bar: the first close asks, and the window waits for the answer.
fn hide_window(cx: &mut TestAppContext, rig: &Rig) {
    close_like_the_red_button(cx, &rig.h);
    if cx.has_pending_prompt() {
        cx.simulate_prompt_answer("好");
        cx.run_until_parked();
    }
    assert!(hidden(cx, &rig.h), "the window is in the menu bar");
}

fn pass(cx: &mut TestAppContext, ms: u64) {
    cx.executor().advance_clock(Duration::from_millis(ms));
    cx.run_until_parked();
}

fn selected(cx: &mut TestAppContext, rig: &Rig) -> Option<String> {
    selected_id(cx, &rig.h)
}

#[gpui_kit::test]
fn a_test_app_starts_no_live_thread_and_never_runs_herdr(cx: &mut TestAppContext) {
    // the default harness: no thread, no herdr, nothing to notify
    let h = launch(cx);
    h.app.read_with(cx, |app, _| {
        assert!(app.live.live.is_none(), "no asm-live thread");
        assert!(app.live.snapshot.is_none());
        let menu = app.resident_view.as_ref().unwrap();
        assert!(menu.warm.rows.is_empty() && menu.warm.more == 0 && !menu.warm.notifications_off);
        assert!(!menu.title.contains('⏳'));
    });
    // the configuration of a bare `AppPaths` is the inert one
    assert_eq!(LiveConfig::default().herdr, HerdrSetting::Off);
    assert!(!LiveConfig::default().enabled);
    assert!(shown(cx).is_empty());
    // a click on a notification without a thread falls back to the table, without any process
    menu_command(cx, &h, ResidentCommand::GoToSession(S1.into()));
    h.app.read_with(cx, |app, _| {
        assert!(app.notices.iter().any(|n| n.as_ref() == NOT_IN_HERDR_NOTICE));
        assert_eq!(app.selected.as_ref().map(|r| r.id.as_ref()), Some(S1));
    });
}

#[gpui_kit::test]
fn a_cache_in_its_last_ten_minutes_is_notified_listed_and_counted(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.start(Spec::idle(S1));
    wait_for_notifications(cx, 1);
    let notifications = shown(cx);
    assert_eq!(notifications.len(), 1, "{notifications:?}");
    let n = &notifications[0];
    assert_eq!(n.title, format!("缓存 {} 过期（还剩 10 分钟）", ends_at(&n.tag)), "9 minutes 55 seconds left, rounded up");
    assert!(n.tag.starts_with(&format!("cache:{S1}:")), "{}", n.tag);
    assert!(n.body.contains("alpha") && n.body.ends_with("15 万 token"), "project, title and context: {}", n.body);
    assert_eq!((n.actions[0].id.as_ref(), n.actions[0].label.as_ref()), ("go", "Go to Session"));
    wait_until(cx, &rig.h, "the menu", |app, _| app.resident_view.as_ref().is_some_and(|v| !v.warm.rows.is_empty()));
    rig.h.app.read_with(cx, |app, _| {
        let menu = app.resident_view.as_ref().unwrap();
        assert!(menu.title.ends_with("⏳1"), "the count after the cost: {}", menu.title);
        let row = &menu.warm.rows[0];
        assert!(row.text.starts_with("⏳ alpha · ") && row.text.ends_with("10m · 152k"), "{}", row.text);
        assert!(!row.in_herdr);
    });
    rig.no_unexpected_herdr_call();
}

#[gpui_kit::test]
fn the_same_cache_is_notified_once_and_a_new_request_notifies_again(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.start(Spec::idle(S1));
    wait_for_notifications(cx, 1);
    let_the_thread_beat(cx, &rig);
    assert_eq!(shown(cx).len(), 1, "a cache is told about once, however often the thread looks");
    // the user answered: a new request, a new hour
    std::thread::sleep(Duration::from_millis(5));
    rig.write_request(&Spec::idle(S1));
    wait_for_notifications(cx, 2);
    let tags: Vec<String> = shown(cx).iter().map(|n| n.tag.to_string()).collect();
    assert_ne!(tags[0], tags[1], "{tags:?}");
}

#[gpui_kit::test]
fn sessions_due_together_are_one_notification_and_clicking_it_opens_the_menu(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.start_together(vec![Spec::idle(S1), Spec::idle(S2)]);
    wait_for_notifications(cx, 1);
    let_the_thread_beat(cx, &rig);
    let notifications = shown(cx);
    assert_eq!(notifications.len(), 1, "one for both: {notifications:?}");
    let n = &notifications[0];
    let latest = rig.h.app.read_with(cx, |app, _| app.live.warm.iter().map(|w| w.expires_ms).max().unwrap());
    assert_eq!(n.title, format!("2 个会话的缓存 {} 前过期（10 分钟内）", clock_label(latest, &chrono::Local)));
    assert!(n.tag.starts_with("cache:many:"));
    assert!(n.actions.is_empty());
    assert_eq!(n.body.lines().count(), 2, "{}", n.body);
    click(cx, &n.tag, None);
    pass(cx, 1_000);
    assert_eq!(rig.effects(cx), ["menu"], "the menu bar menu comes up");
    assert!(rig.focus_log().is_empty(), "no pane was switched");
    // the menu lists both
    wait_until(cx, &rig.h, "both rows", |app, _| app.resident_view.as_ref().is_some_and(|v| v.warm.rows.len() == 2));
    rig.h.app.read_with(cx, |app, _| assert!(app.resident_view.as_ref().unwrap().title.ends_with("⏳2")));
}

#[gpui_kit::test]
fn nothing_is_said_of_what_is_busy_small_short_lived_expired_or_an_sdk_process(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.start(Spec { status: "busy", ..Spec::idle(S1) });
    rig.start(Spec { context: 20_000, ..Spec::idle(S2) });
    // an hour-long cache that expired 70 minutes ago
    rig.start(Spec { age_ms: 3 * 3_600_000, ..Spec::idle("expired-0000") });
    // a 5-minute cache, written just now by the clock's measure (5 s old): not worth a reminder
    rig.start(Spec { one_hour: false, age_ms: -OFFSET_MS + 5_000, ..Spec::idle("five-0000") });
    rig.start(Spec { entrypoint: "sdk-ts", ..Spec::idle("sdk-0000") });
    wait_for_snapshot(cx, &rig, 4);
    let_the_thread_beat(cx, &rig);
    assert!(shown(cx).is_empty(), "{:?}", shown(cx));
    rig.h.app.read_with(cx, |app, _| {
        let menu = app.resident_view.as_ref().unwrap();
        // only the 5-minute cache is warm, and it is not counted
        assert_eq!(menu.warm.rows.len(), 1, "{:?}", menu.warm.rows);
        assert!(menu.warm.rows[0].text.contains("5m · 152k"), "{}", menu.warm.rows[0].text);
        assert!(!menu.title.contains('⏳'));
    });
}

#[gpui_kit::test]
fn a_session_waiting_for_an_answer_is_said_to_be(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.start(Spec { status: "waiting", ..Spec::idle(S1) });
    wait_for_notifications(cx, 1);
    assert!(shown(cx)[0].body.ends_with("（在等你确认）"), "{}", shown(cx)[0].body);
    wait_until(cx, &rig.h, "the row", |app, _| app.resident_view.as_ref().is_some_and(|v| !v.warm.rows.is_empty()));
    rig.h.app.read_with(cx, |app, _| assert!(app.resident_view.as_ref().unwrap().warm.rows[0].text.ends_with("· waiting")));
}

#[gpui_kit::test]
fn a_click_on_a_session_in_herdr_switches_the_pane_and_leaves_the_window_alone(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.set_panes(&[(S1, "w1:p7")]);
    rig.start(Spec::idle(S1));
    wait_for_notifications(cx, 1);
    wait_until(cx, &rig.h, "the pane", |app, _| app.resident_view.as_ref().is_some_and(|v| v.warm.rows.first().is_some_and(|r| r.in_herdr)));
    let tag = shown(cx)[0].tag.to_string();
    // the body, then the button
    click(cx, &tag, None);
    wait_for(cx, "the first switch", |_| rig.focus_log().len() == 1);
    click(cx, &tag, Some("go"));
    wait_for(cx, "the second switch", |_| rig.focus_log().len() == 2);
    assert_eq!(rig.focus_log(), ["w1:p7", "w1:p7"]);
    rig.h.app.read_with(cx, |app, _| {
        assert!(app.notices.is_empty(), "no notice: {:?}", app.notices);
        assert!(!app.pending_reveal_waits());
    });
    rig.no_unexpected_herdr_call();
}

#[gpui_kit::test]
fn the_terminal_herdr_runs_in_is_brought_forward_after_the_switch(cx: &mut TestAppContext) {
    // what the thread answers, fed in directly: which terminal it finds depends on the machine
    let rig = Rig::launch(cx, OFFSET_MS);
    let focused = |cx: &mut TestAppContext, terminal: Option<TerminalHint>| {
        let app = rig.h.app.clone();
        in_window(cx, &rig.h, |window, cx| app.update(cx, |app, cx| app.on_live_events(vec![LiveEvent::Focused { id: S1.into(), terminal }], window, cx)));
    };
    focused(cx, None);
    assert!(rig.effects(cx).is_empty(), "no terminal on this Mac: nothing to bring forward");
    focused(cx, Some(TerminalHint::Pid(42)));
    focused(cx, Some(TerminalHint::Bundle("com.googlecode.iterm2".into())));
    assert_eq!(rig.effects(cx), ["terminal Pid(42)", "terminal Bundle(\"com.googlecode.iterm2\")"]);
}

// A click on a notification activates the app, and with no window on screen macOS also asks it
// to reopen, a moment after the click. That reopen is the click's, not the user asking for the
// window; and a menu that opened before it would be closed by it.

fn combined_tag() -> String {
    "cache:many:1".to_owned()
}

#[gpui_kit::test]
fn the_reopen_a_combined_notification_brings_leaves_the_window_hidden_and_the_menu_follows_it(cx: &mut TestAppContext) {
    let rig = Rig::launch(cx, OFFSET_MS);
    hide_window(cx, &rig);
    click(cx, &combined_tag(), None);
    pass(cx, 250);
    assert!(rig.effects(cx).is_empty(), "not yet: the activation would close the menu");
    menu_command(cx, &rig.h, ResidentCommand::Reopen);
    assert!(hidden(cx, &rig.h), "the window stays where it was");
    assert!(rig.effects(cx).is_empty(), "and the menu waits for the reopen to be over");
    pass(cx, 300);
    assert_eq!(rig.effects(cx), ["menu"]);
    pass(cx, 5_000);
    assert_eq!(rig.effects(cx), ["menu"], "once");
}

#[gpui_kit::test]
fn the_menu_comes_up_on_its_own_when_the_click_brings_no_reopen(cx: &mut TestAppContext) {
    // a window on screen is not asked to reopen
    let rig = Rig::launch(cx, OFFSET_MS);
    click(cx, &combined_tag(), None);
    assert!(rig.effects(cx).is_empty());
    pass(cx, 1_000);
    assert_eq!(rig.effects(cx), ["menu"]);
}

#[gpui_kit::test]
fn a_later_reopen_is_the_user_asking_for_the_window(cx: &mut TestAppContext) {
    let rig = Rig::launch(cx, OFFSET_MS);
    hide_window(cx, &rig);
    // the click's reopen, then one from Finder right after
    click(cx, &combined_tag(), None);
    menu_command(cx, &rig.h, ResidentCommand::Reopen);
    menu_command(cx, &rig.h, ResidentCommand::Reopen);
    assert!(!hidden(cx, &rig.h), "only one reopen belongs to the click");
    // a click that brought none does not hold on to the next one for ever
    hide_window(cx, &rig);
    click(cx, &combined_tag(), None);
    pass(cx, 3_000);
    menu_command(cx, &rig.h, ResidentCommand::Reopen);
    assert!(!hidden(cx, &rig.h));
}

#[gpui_kit::test]
fn the_reopen_a_session_notification_brings_does_not_cover_the_terminal(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.set_panes(&[(S1, "w1:p7")]);
    rig.start(Spec::idle(S1));
    wait_for_notifications(cx, 1);
    hide_window(cx, &rig);
    let tag = shown(cx)[0].tag.to_string();
    click(cx, &tag, None);
    menu_command(cx, &rig.h, ResidentCommand::Reopen);
    wait_for(cx, "the switch", |_| rig.focus_log().len() == 1);
    assert!(hidden(cx, &rig.h), "herdr has the session: our window stays away");
}

/// A click that herdr could not serve: our window comes forward on the session, and says so.
fn lands_with_the_failure_notice(cx: &mut TestAppContext, rig: &Rig) {
    wait_until(cx, &rig.h, "the notice", |app, _| app.notices.iter().any(|n| n.as_ref() == FOCUS_FAILED_NOTICE));
    assert!(!hidden(cx, &rig.h), "the window came back");
    assert_eq!(selected(cx, rig), Some(S1.to_string()));
    assert_eq!(rig.effects(cx), ["bring forward"]);
    rig.h.app.read_with(cx, |app, _| assert!(!app.notices.iter().any(|n| n.as_ref() == NOT_IN_HERDR_NOTICE), "not 'it does not run in herdr'"));
}

#[gpui_kit::test]
fn a_pane_that_cannot_be_switched_to_is_said_and_the_window_comes_forward(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    // listed, but gone by the time of the switch
    rig.set_panes(&[(S1, "gone")]);
    rig.start(Spec::idle(S1));
    wait_for_notifications(cx, 1);
    hide_window(cx, &rig);
    let tag = shown(cx)[0].tag.to_string();
    click(cx, &tag, None);
    lands_with_the_failure_notice(cx, &rig);
    assert_eq!(rig.focus_log(), ["gone"]);
}

#[gpui_kit::test]
fn a_herdr_that_does_not_answer_is_said_and_the_window_comes_forward(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.start(Spec::idle(S1));
    wait_for_notifications(cx, 1);
    std::fs::write(rig.herdr_dir().join("agents.json"), "no server running").unwrap();
    hide_window(cx, &rig);
    let tag = shown(cx)[0].tag.to_string();
    click(cx, &tag, None);
    lands_with_the_failure_notice(cx, &rig);
    assert!(rig.focus_log().is_empty());
}

#[gpui_kit::test]
fn a_click_on_a_session_outside_herdr_opens_the_table_on_it(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    // herdr knows other panes only
    rig.set_panes(&[(S2, "w1:p1")]);
    rig.start(Spec::idle(S1));
    wait_for_notifications(cx, 1);
    // the window was hidden in the menu bar
    hide_window(cx, &rig);
    let tag = shown(cx)[0].tag.to_string();
    click(cx, &tag, None);
    wait_until(cx, &rig.h, "the notice", |app, _| app.notices.iter().any(|n| n.as_ref() == NOT_IN_HERDR_NOTICE));
    assert!(rig.focus_log().is_empty());
    assert!(!hidden(cx, &rig.h), "the window came back");
    assert_eq!(selected(cx, &rig), Some(S1.to_string()));
    assert_eq!(rig.effects(cx), ["bring forward"], "also from a row that thought herdr had it");
    rig.h.app.read_with(cx, |app, _| assert_eq!(app.view, crate::MainView::Sessions));
    assert!(!said_outdated(cx, &rig.h), "the cache still has time");
}

#[gpui_kit::test]
fn a_session_the_index_has_not_seen_yet_is_scanned_for_and_selected(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    let new = "99999999-aaaa-4bbb-8ccc-000000000009";
    rig.start(Spec::idle(new));
    wait_for_notifications(cx, 1);
    rig.h.app.read_with(cx, |app, cx| assert!(app.table.read(cx).delegate().row_by_id(new).is_none(), "not indexed yet"));
    let tag = shown(cx)[0].tag.to_string();
    click(cx, &tag, None);
    wait_until(cx, &rig.h, "the scan and the selection", |app, _| app.selected.as_ref().is_some_and(|r| r.id.as_ref() == new));
    wait_until(cx, &rig.h, "the notice", |app, _| app.notices.iter().any(|n| n.as_ref() == NOT_IN_HERDR_NOTICE));
    rig.h.app.read_with(cx, |app, _| assert!(!app.pending_reveal_waits()));
}

#[gpui_kit::test]
fn a_session_that_is_still_without_a_row_after_the_scan_only_gets_the_notice(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    // a pid file whose transcript is gone before the scan could read it: no row will come
    rig.start(Spec::idle("ghost-0000"));
    let transcript = rig.claude().join("projects").join(ALPHA_PROJECT_DIR).join("ghost-0000.jsonl");
    wait_for_notifications(cx, 1);
    let before = selected(cx, &rig);
    std::fs::remove_file(&transcript).unwrap();
    let tag = shown(cx)[0].tag.to_string();
    click(cx, &tag, None);
    wait_until(cx, &rig.h, "the notice", |app, _| app.notices.iter().any(|n| n.as_ref() == NOT_IN_HERDR_NOTICE));
    assert_eq!(selected(cx, &rig), before, "nothing selected in its place");
    rig.h.app.read_with(cx, |app, _| {
        assert!(!app.pending_reveal_waits());
        assert!(!app.notices.iter().any(|n| n.as_ref() == crate::drilldown::GONE_NOTICE), "not 'the record was cleaned up'");
    });
}

#[gpui_kit::test]
fn a_session_that_has_exited_lands_on_the_table_with_a_notice(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.start(Spec::idle(S1));
    wait_for_notifications(cx, 1);
    let tag = shown(cx)[0].tag.to_string();
    // the process ends; the notification stays on screen
    let mut child = rig.children.pop().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    let before = selected(cx, &rig);
    hide_window(cx, &rig);
    click(cx, &tag, None);
    wait_until(cx, &rig.h, "the notice", |app, _| app.notices.iter().any(|n| n.as_ref() == SESSION_ENDED_NOTICE));
    assert!(!hidden(cx, &rig.h));
    assert_eq!(selected(cx, &rig), before, "nothing was selected for it");
    assert!(!said_outdated(cx, &rig.h), "its cache has time left: resuming would read it");
    wait_until(cx, &rig.h, "the menu to forget it", |app, _| app.resident_view.as_ref().is_some_and(|v| v.warm.rows.is_empty()));
}

fn auth(cx: &mut TestAppContext, rig: &Rig, event: AuthEvent) {
    rig.h.app.update(cx, |app, cx| app.on_notification_auth(event, cx));
    cx.run_until_parked();
}

fn says_off(cx: &mut TestAppContext, rig: &Rig) -> bool {
    rig.h.app.read_with(cx, |app, _| app.resident_view.as_ref().is_some_and(|v| v.warm.notifications_off))
}

#[gpui_kit::test]
fn a_question_not_answered_yet_is_not_notifications_off(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.start(Spec::idle(S1));
    wait_until(cx, &rig.h, "a row", |app, _| app.resident_view.as_ref().is_some_and(|v| !v.warm.rows.is_empty()));
    auth(cx, &rig, AuthEvent::Status(AuthStatus::NotDetermined));
    assert!(!says_off(cx, &rig));
    // macOS says `Denied` while its question is still on screen (acceptance A2)
    auth(cx, &rig, AuthEvent::Status(AuthStatus::Denied));
    assert!(!says_off(cx, &rig), "the question is not answered");
    auth(cx, &rig, AuthEvent::Answered);
    auth(cx, &rig, AuthEvent::Status(AuthStatus::NotDetermined));
    assert!(!says_off(cx, &rig));
    auth(cx, &rig, AuthEvent::Status(AuthStatus::Denied));
    assert!(says_off(cx, &rig));
}

#[gpui_kit::test]
fn refused_notifications_are_said_in_the_menu_and_the_list_goes_on(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.start(Spec::idle(S1));
    wait_until(cx, &rig.h, "a row", |app, _| app.resident_view.as_ref().is_some_and(|v| !v.warm.rows.is_empty()));
    auth(cx, &rig, AuthEvent::Answered);
    auth(cx, &rig, AuthEvent::Status(AuthStatus::Denied));
    rig.h.app.read_with(cx, |app, _| {
        let menu = app.resident_view.as_ref().unwrap();
        assert!(menu.warm.notifications_off);
        assert_eq!(menu.warm.rows.len(), 1, "the list and the count stay");
        assert!(menu.title.ends_with("⏳1"));
    });
    menu_command(cx, &rig.h, ResidentCommand::OpenNotificationSettings);
    let effects = rig.effects(cx);
    assert_eq!(effects.len(), 1);
    assert!(effects[0].starts_with("open x-apple.systempreferences:com.apple.Notifications-Settings.extension?id="), "{effects:?}");
    // allowed later: the line goes
    auth(cx, &rig, AuthEvent::Status(AuthStatus::Allowed));
    rig.h.app.read_with(cx, |app, _| assert!(!app.resident_view.as_ref().unwrap().warm.notifications_off));
}

#[gpui_kit::test]
fn the_permission_is_not_asked_of_a_binary_without_a_bundle(cx: &mut TestAppContext) {
    // the notification center aborts the process without a bundle: both calls must return first
    assert!(crate::notify_auth::bundle_id().is_none(), "the test binary is not an app bundle");
    let (tx, rx) = async_channel::unbounded();
    crate::notify_auth::request(tx.clone());
    crate::notify_auth::query(tx);
    assert!(rx.try_recv().is_err());
    let (tx, rx) = async_channel::unbounded();
    crate::notify_auth::delivered(tx);
    assert!(rx.try_recv().is_err());
    let _ = cx;
}

#[gpui_kit::test]
fn more_than_ten_sessions_are_ten_rows_and_a_count(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    for n in 0..12 {
        let id: &'static str = Box::leak(format!("many-{n:04}").into_boxed_str());
        rig.start(Spec { age_ms: n * 1000, ..Spec::idle(id) });
    }
    wait_until(cx, &rig.h, "all of them", |app, _| app.resident_view.as_ref().is_some_and(|v| v.warm.rows.len() == 10 && v.warm.more == 2));
    rig.h.app.read_with(cx, |app, _| {
        let menu = app.resident_view.as_ref().unwrap();
        assert!(menu.title.ends_with("⏳12"), "{}", menu.title);
        assert_eq!(menu.warm.more_label(), "and 2 more");
    });
    // `and 2 more` opens the table
    hide_window(cx, &rig);
    menu_command(cx, &rig.h, ResidentCommand::OpenSessionsList);
    assert!(!hidden(cx, &rig.h));
}

// Withdrawing what is out of date. Where the time matters, snapshots are made here and fed to the
// window, so no test waits for a cache to run out.

const MIN: i64 = 60_000;

/// A window without a live thread that can post notifications.
fn quiet(cx: &mut TestAppContext) -> Harness {
    let h = launch(cx);
    cx.update(|cx| cx.set_app_identity("com.example.asm-test", "ASM Test"));
    h
}

/// An idle session whose hour-long cache is from `request_ms`.
fn cached(id: &str, request_ms: i64) -> LiveSession {
    LiveSession {
        session_id: id.into(),
        pid: 1,
        cwd: CWD.into(),
        name: None,
        status: LiveStatus::Idle,
        transcript: None,
        cache: Some(CacheWindow { request_ms, ttl_ms: TTL_1H_MS, expires_ms: request_ms + TTL_1H_MS, context: 152_000, model: None }),
    }
}

fn tag_of(id: &str, request_ms: i64) -> String {
    tag_session(id, request_ms, request_ms + TTL_1H_MS)
}

/// What the live thread would send at `at_ms`.
fn feed(cx: &mut TestAppContext, h: &Harness, at_ms: i64, sessions: Vec<LiveSession>) {
    let app = h.app.clone();
    in_window(cx, h, |window, cx| {
        app.update(cx, |app, cx| app.on_live_events(vec![LiveEvent::Snapshot(Snapshot { at_ms, sessions, in_herdr: HashSet::new() })], window, cx))
    });
    cx.run_until_parked();
}

/// The notifications an earlier run left, as the notification center would list them.
fn left_behind(cx: &mut TestAppContext, h: &Harness, identifiers: &[&str]) {
    let identifiers: Vec<String> = identifiers.iter().map(|s| s.to_string()).collect();
    h.app.update(cx, |app, cx| app.on_delivered_notifications(identifiers, cx));
    cx.run_until_parked();
}

fn notices_of(cx: &mut TestAppContext, h: &Harness) -> Vec<String> {
    h.app.read_with(cx, |app, _| app.notices.iter().map(|n| n.to_string()).collect())
}

fn said_outdated(cx: &mut TestAppContext, h: &Harness) -> bool {
    notices_of(cx, h).iter().any(|n| n == outdated_notice(Outdated::Expired) || n == outdated_notice(Outdated::Renewed))
}

#[gpui_kit::test]
fn a_notification_is_withdrawn_when_its_cache_expires(cx: &mut TestAppContext) {
    let h = quiet(cx);
    let start = 1_796_119_200_000;
    feed(cx, &h, start + 50 * MIN, vec![cached(S1, start)]);
    assert_eq!(shown(cx).len(), 1);
    feed(cx, &h, start + 60 * MIN - 1, vec![cached(S1, start)]);
    assert!(dismissed(cx).is_empty(), "a millisecond left");
    feed(cx, &h, start + 60 * MIN, vec![cached(S1, start)]);
    assert_eq!(dismissed(cx), [tag_of(S1, start)]);
    assert!(cx.delivered_system_notifications().is_empty());
    feed(cx, &h, start + 61 * MIN, vec![cached(S1, start)]);
    assert_eq!(dismissed(cx).len(), 1, "once");
}

#[gpui_kit::test]
fn a_session_gone_from_a_check_keeps_its_notification_until_the_cache_expires(cx: &mut TestAppContext) {
    let h = quiet(cx);
    let start = 1_796_119_200_000;
    feed(cx, &h, start + 50 * MIN, vec![cached(S1, start)]);
    feed(cx, &h, start + 52 * MIN, vec![]);
    feed(cx, &h, start + 53 * MIN, vec![cached(S1, start)]);
    assert!(dismissed(cx).is_empty());
    assert_eq!(shown(cx).len(), 1, "nor is it told again");
    feed(cx, &h, start + 60 * MIN, vec![]);
    assert_eq!(dismissed(cx), [tag_of(S1, start)]);
}

#[gpui_kit::test]
fn a_combined_notification_is_withdrawn_once_all_its_caches_are_outdated(cx: &mut TestAppContext) {
    let h = quiet(cx);
    let start = 1_796_119_200_000;
    let sessions = || vec![cached(S1, start), cached(S2, start + MIN)];
    feed(cx, &h, start + 52 * MIN, sessions());
    let tag = shown(cx)[0].tag.to_string();
    assert!(tag.starts_with("cache:many:"), "{tag}");
    feed(cx, &h, start + 60 * MIN, sessions());
    assert!(dismissed(cx).is_empty(), "one of them still has a minute");
    feed(cx, &h, start + 61 * MIN, sessions());
    assert_eq!(dismissed(cx), [tag]);
}

#[gpui_kit::test]
fn what_an_earlier_run_left_is_cleared_at_the_start_and_the_rest_looked_after(cx: &mut TestAppContext) {
    let h = quiet(cx);
    let start = 1_796_119_200_000;
    let running = tag_of(S1, start);
    let expired = tag_of(S2, start - 60 * MIN);
    // before the first look at the sessions nothing can be judged
    left_behind(cx, &h, &[&expired]);
    assert!(dismissed(cx).is_empty());
    feed(cx, &h, start + 10 * MIN, vec![cached(S1, start)]);
    h.app.read_with(cx, |app, _| assert_eq!(app.live.delivered_queries, 1, "asked at the first snapshot"));
    left_behind(cx, &h, &[&running, &expired, "cache:many:5", "weekly-report:2026-W49", "weekly-report-failed"]);
    assert_eq!(dismissed(cx), [expired.clone(), "cache:many:5".to_owned()]);
    // the one kept is withdrawn by the running rules
    feed(cx, &h, start + 60 * MIN, vec![cached(S1, start)]);
    assert_eq!(dismissed(cx).last(), Some(&running));
    h.app.read_with(cx, |app, _| assert_eq!(app.live.delivered_queries, 1, "only once"));
}

#[gpui_kit::test]
fn the_start_up_clearing_leaves_what_this_run_has_posted(cx: &mut TestAppContext) {
    let h = quiet(cx);
    let start = 1_796_119_200_000;
    feed(cx, &h, start + 52 * MIN, vec![cached(S1, start), cached(S2, start)]);
    let tag = shown(cx)[0].tag.to_string();
    // the first snapshot's own notification may be in the list by the time it comes back
    left_behind(cx, &h, &[&tag]);
    assert!(dismissed(cx).is_empty(), "{:?}", dismissed(cx));
}

#[gpui_kit::test]
fn the_thread_s_next_look_withdraws_a_notification_the_user_has_answered(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.start(Spec::idle(S1));
    wait_for_notifications(cx, 1);
    let_the_thread_beat(cx, &rig);
    assert!(dismissed(cx).is_empty());
    std::thread::sleep(Duration::from_millis(5));
    rig.write_request(&Spec::idle(S1));
    wait_for_notifications(cx, 2);
    let (first, second) = (shown(cx)[0].tag.to_string(), shown(cx)[1].tag.to_string());
    assert_eq!(dismissed(cx), [first.clone()]);
    let on_screen: Vec<String> = cx.delivered_system_notifications().iter().map(|n| n.tag.to_string()).collect();
    assert_eq!(on_screen, [second]);
    // clicking the old one (it was on screen a moment ago) still goes there, and says why
    click(cx, &first, None);
    wait_until(cx, &rig.h, "the notice", |app, _| app.notices.iter().any(|n| n.as_ref() == outdated_notice(Outdated::Renewed)));
    assert_eq!(selected(cx, &rig), Some(S1.to_string()));
}

#[gpui_kit::test]
fn a_session_that_exits_keeps_its_notification(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.start(Spec::idle(S1));
    wait_for_notifications(cx, 1);
    let mut child = rig.children.pop().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    wait_for_snapshot(cx, &rig, 0);
    let_the_thread_beat(cx, &rig);
    assert!(dismissed(cx).is_empty(), "{:?}", dismissed(cx));
}

#[gpui_kit::test]
fn a_click_on_an_expired_notification_goes_there_and_says_so(cx: &mut TestAppContext) {
    // without a thread the table is where a click lands
    let h = quiet(cx);
    click(cx, &tag_of(S1, 1_000), None);
    assert_eq!(selected_id(cx, &h), Some(S1.to_string()));
    let notices = notices_of(cx, &h);
    assert!(notices.iter().any(|n| n == "这个缓存已经过期"), "{notices:?}");
    assert!(notices.iter().any(|n| n == NOT_IN_HERDR_NOTICE), "and why the user is here: {notices:?}");
    // the same session from the menu is not a stale notification
    h.app.update(cx, |app, _| app.notices.clear());
    menu_command(cx, &h, ResidentCommand::GoToSession(S1.into()));
    assert!(!said_outdated(cx, &h), "{:?}", notices_of(cx, &h));
}

#[gpui_kit::test]
fn a_click_on_an_expired_notification_of_a_session_in_herdr_says_so_in_a_banner_that_goes(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.set_panes(&[(S1, "w1:p7")]);
    // its cache ran out two hours ago
    rig.start(Spec { age_ms: 3 * 3_600_000, ..Spec::idle(S1) });
    wait_for_snapshot(cx, &rig, 1);
    let request = rig.h.app.read_with(cx, |app, _| app.live.snapshot.as_ref().unwrap().sessions[0].cache.as_ref().unwrap().request_ms);
    hide_window(cx, &rig);
    click(cx, &tag_of(S1, request), None);
    wait_for_notifications(cx, 1);
    assert_eq!(rig.focus_log(), ["w1:p7"], "the pane is switched to as ever");
    let banner = shown(cx).pop().unwrap();
    assert_eq!((banner.tag.as_ref(), banner.title.as_ref()), (STALE_CLICK_TAG, "这个缓存已经过期"));
    assert!(hidden(cx, &rig.h), "our window stays away from the terminal");
    assert!(dismissed(cx).is_empty());
    pass(cx, 10_000);
    assert_eq!(dismissed(cx), [STALE_CLICK_TAG], "it does not stay in the notification center");
}

#[gpui_kit::test]
fn a_click_on_a_running_cache_in_herdr_posts_no_banner(cx: &mut TestAppContext) {
    let mut rig = Rig::launch(cx, OFFSET_MS);
    rig.set_panes(&[(S1, "w1:p7")]);
    rig.start(Spec::idle(S1));
    wait_for_notifications(cx, 1);
    let tag = shown(cx)[0].tag.to_string();
    click(cx, &tag, None);
    wait_for(cx, "the switch", |_| rig.focus_log().len() == 1);
    let_the_thread_beat(cx, &rig);
    assert_eq!(shown(cx).len(), 1, "{:?}", shown(cx));
}
