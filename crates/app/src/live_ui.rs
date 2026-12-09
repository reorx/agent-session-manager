//! The window's side of the cache reminder: what `asm-live` found (`on_live_events`), the
//! notifications and menu rows made of it, and what a click on either does.
//!
//! The state lives on the main thread (`LiveState`); the thread only reads files and herdr and
//! sends snapshots. The decisions are `core::live::policy`'s and the words `reminder.rs`'s.
//!
//! A reminder does not stay once it is out of date: each snapshot withdraws those (`Posted`), and
//! the first one also asks for what an earlier run left in the notification center.

use std::collections::HashSet;
use std::time::Duration;

use agent_session_core::claude::paths::ClaudeDir;
use agent_session_core::live::policy::{Outdated, Posted, Reminders, Told, Warm, warm};
use agent_session_core::live::tail::TTL_1H_MS;
use gpui_kit::{App, Context, Global, Task, Window};

use crate::live::{Live, LiveConfig, LiveEvent, LiveRequest, Snapshot};
use crate::reminder::{STALE_CLICK_TAG, Shown, WarmMenu, command_for, is_click_without_command, left_overs, notification, outdated_notice, outdated_notification, told_by};
use crate::resident::{self, Resident, ResidentCommand};
use crate::notify_auth::{AuthEvent, AuthStatus};
use crate::{AppRoot, MainView, notify_auth};

pub const NOT_IN_HERDR_NOTICE: &str = "这个会话不在 herdr 里，请到它所在的终端继续";
pub const SESSION_ENDED_NOTICE: &str = "这个会话已经退出";
pub const FOCUS_FAILED_NOTICE: &str = "herdr 没能切换到这个会话，请到它所在的终端继续";
/// How often the permission is read back at most.
const AUTH_QUERY_GAP_MS: i64 = 60_000;
/// A click on a notification activates the app and, with no window on screen, asks it to reopen,
/// about a quarter of a second later (acceptance B4). A reopen this soon after is the click's.
const REOPEN_AFTER_CLICK: Duration = Duration::from_secs(2);
/// The menu opens this long after the click, so the activation does not close it, or this long
/// after the click's reopen when one comes.
const MENU_AFTER_CLICK: Duration = Duration::from_millis(800);
const MENU_AFTER_REOPEN: Duration = Duration::from_millis(300);
/// How long the out-of-date banner stays before it is withdrawn: long enough to be read.
const STALE_BANNER: Duration = Duration::from_secs(8);
/// The default bundle id for the settings link when the app is not run from a bundle.
const FALLBACK_BUNDLE_ID: &str = "com.reorx.agent-session-manager";

/// Set from a click on a notification until the reopen it brings has come, or cannot any more.
struct NotificationClick;

impl Global for NotificationClick {}

/// The reopen now being asked for is a notification click's: the user did not ask for the window.
pub fn reopen_is_a_clicks(cx: &App) -> bool {
    cx.has_global::<NotificationClick>()
}

/// A session the user asked to go to that the index may not have yet: the scan asked for it is
/// the `scan_ends`-th to end.
pub struct PendingReveal {
    pub id: String,
    pub after_scan: u64,
    /// Said once the scan ended: why the user is here.
    pub notice: &'static str,
}

#[derive(Default)]
pub struct LiveState {
    pub live: Option<Live>,
    pub reminders: Reminders,
    /// The reminders that may still be on screen.
    posted: Posted,
    /// The notification center was asked for what an earlier run left.
    delivered_asked: bool,
    delivered_tx: Option<async_channel::Sender<Vec<String>>>,
    /// The configuration the thread runs with: its clock judges a click.
    config: LiveConfig,
    /// The session an out-of-date reminder was clicked for, until it is known where the click
    /// lands.
    outdated_click: Option<(String, Outdated)>,
    /// Withdraws the out-of-date banner.
    banner_expiry: Option<Task<()>>,
    #[cfg(test)]
    pub delivered_queries: usize,
    pub snapshot: Option<Snapshot>,
    /// The warm sessions of the last snapshot, soonest first.
    pub warm: Vec<Warm>,
    /// The user turned the app's notifications off (as last read back).
    pub notifications_off: bool,
    auth_requested: bool,
    /// The system's question is settled: only then does a `Denied` mean the user said no.
    auth_answered: bool,
    auth_checked_ms: Option<i64>,
    pub pending_reveal: Option<PendingReveal>,
    /// Scans that ended (done, skipped or failed) since the start.
    pub scan_ends: u64,
    auth_tx: Option<async_channel::Sender<AuthEvent>>,
    tasks: Vec<Task<()>>,
    /// Ends `NotificationClick` when no reopen came.
    click_expiry: Option<Task<()>>,
    /// Puts the Dock icon away again once a click is over (`keep_dock_icon_off`).
    dock_after_click: Option<Task<()>>,
    /// The menu a notification asked for, waiting to open.
    menu_due: Option<Task<()>>,
    /// What the app was asked to do outside its window, in order (a terminal to the front, the
    /// menu, the settings page): the test platform has none of them.
    #[cfg(test)]
    pub effects: Vec<String>,
    /// How often the Dock icon was put away again after a notification click (`keep_dock_icon_off`).
    #[cfg(test)]
    pub dock_icon_offs: usize,
}

impl AppRoot {
    /// Starts the thread (when the configuration has one) and listens for notification clicks.
    pub(crate) fn start_live(&mut self, config: LiveConfig, claude: ClaudeDir, window: &mut Window, cx: &mut Context<Self>) {
        // a click on a notification, its body or a button: whatever the window is doing
        let handle = window.window_handle();
        let this = cx.entity().downgrade();
        cx.on_system_notification_response(move |response, cx| {
            let command = command_for(&response);
            // the failure notice and the banner ask for nothing, but their click still brings a reopen
            if command.is_none() && !is_click_without_command(&response) {
                return;
            }
            println!("notification: {} · {:?} → {command:?}", response.tag, response.action_id);
            handle
                .update(cx, |_, window, cx| {
                    this.update(cx, |app, cx| app.on_notification_click(&response.tag, command, window, cx)).ok();
                })
                .ok();
        });
        self.live.config = config.clone();
        if !config.enabled {
            return;
        }
        let (live, events) = Live::spawn(config, claude);
        self.live.live = Some(live);
        let pump = cx.spawn_in(window, async move |this, cx| {
            while let Ok(first) = events.recv().await {
                let mut batch = vec![first];
                while let Ok(ev) = events.try_recv() {
                    batch.push(ev);
                }
                if this.update_in(cx, |this, window, cx| this.on_live_events(batch, window, cx)).is_err() {
                    break;
                }
            }
        });
        let (tx, answers) = async_channel::unbounded();
        self.live.auth_tx = Some(tx);
        let auth = cx.spawn(async move |this, cx| {
            while let Ok(event) = answers.recv().await {
                if this.update(cx, |this, cx| this.on_notification_auth(event, cx)).is_err() {
                    break;
                }
            }
        });
        let (tx, listed) = async_channel::unbounded();
        self.live.delivered_tx = Some(tx);
        let delivered = cx.spawn(async move |this, cx| {
            while let Ok(identifiers) = listed.recv().await {
                if this.update(cx, |this, cx| this.on_delivered_notifications(identifiers, cx)).is_err() {
                    break;
                }
            }
        });
        self.live.tasks.extend([pump, auth, delivered]);
    }

    /// What a notification asks for (`None`: nothing, the failure notice or the banner), and a note
    /// of the click for the reopen it may bring. A session's reminder is checked for its age first.
    fn on_notification_click(&mut self, tag: &str, command: Option<ResidentCommand>, window: &mut Window, cx: &mut Context<Self>) {
        cx.set_global(NotificationClick);
        self.live.click_expiry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REOPEN_AFTER_CLICK).await;
            this.update(cx, |_, cx| forget_click(cx)).ok();
        }));
        // once the click's activation is surely over, whether or not a reopen came
        self.live.dock_after_click = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REOPEN_AFTER_CLICK).await;
            this.update(cx, |app, cx| app.keep_dock_icon_off("after a notification click", cx)).ok();
        }));
        match command {
            Some(ResidentCommand::GoToSession(id)) => {
                let outdated = self.outdated_reminder(tag);
                self.go_to_session(&id, outdated, window, cx);
            }
            Some(command) => self.on_resident_command(command, window, cx),
            None => {}
        }
    }

    /// Whether the one-session reminder with this tag is out of date now, by the last look at the
    /// sessions and the clock at this moment (the Mac may just have woken).
    fn outdated_reminder(&self, tag: &str) -> Option<Outdated> {
        let sessions = self.live.snapshot.as_ref().map_or(&[][..], |s| &s.sessions);
        told_by(tag)?.completed(sessions).outdated(sessions, self.live.config.now_ms())
    }

    /// Takes what was clicked out of date for this session, if anything.
    fn take_outdated_click(&mut self, id: &str) -> Option<Outdated> {
        self.live.outdated_click.take().filter(|(clicked, _)| clicked == id).map(|(_, why)| why)
    }

    /// The click went to a terminal, where a notice in our window would not be seen: a banner
    /// says it, and does not stay in the notification center.
    fn show_outdated_banner(&mut self, why: Outdated, cx: &mut Context<Self>) {
        let notification = outdated_notification(why);
        println!("notify: {} · {}", notification.tag, notification.title);
        cx.show_system_notification(notification);
        self.live.banner_expiry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STALE_BANNER).await;
            this.update(cx, |_, cx| cx.dismiss_system_notification(STALE_CLICK_TAG)).ok();
        }));
    }

    /// `true` when the reopen belongs to a notification click, which then is spent: the window
    /// stays as it is, and a menu the click asked for opens once the reopen is over.
    pub(crate) fn take_reopen_of_a_click(&mut self, cx: &mut Context<Self>) -> bool {
        if !reopen_is_a_clicks(cx) {
            return false;
        }
        println!("reopen: from a notification click, the window stays as it is");
        forget_click(cx);
        self.live.click_expiry = None;
        self.keep_dock_icon_off("the click's reopen", cx);
        if self.live.menu_due.is_some() {
            self.open_menu_after(MENU_AFTER_REOPEN, cx);
        }
        true
    }

    /// M5: a click on a notification activates the app, and with the window hidden macOS brought
    /// the Dock icon back though nothing here asked for it (acceptance log: no `bring forward`,
    /// no `window: shown` before the user's click on the icon). While the window stays hidden,
    /// the Accessory policy is put back. A click that showed the window (a session the table
    /// opens on) wants the Dock icon: nothing to do. Not while the menu bar menu is open (a
    /// notification about several sessions opens it): changing the policy may close it.
    pub(crate) fn keep_dock_icon_off(&mut self, when: &str, cx: &mut Context<Self>) {
        if !self.window_hidden {
            return;
        }
        #[cfg(test)]
        {
            self.live.dock_icon_offs += 1;
        }
        if let Some(resident) = cx.try_global::<Resident>() {
            if resident.menu_open() {
                println!("dock icon: {when}, left as it is while the menu is open");
                return;
            }
            resident.dock_icon_off_again(when);
        }
    }

    /// Opens the menu bar menu after `wait`; a menu already waiting is replaced.
    fn open_menu_after(&mut self, wait: Duration, cx: &mut Context<Self>) {
        self.live.menu_due = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.live.menu_due = None;
                #[cfg(test)]
                this.live.effects.push("menu".into());
                // popped from the run loop, never inside this update
                if let Some(resident) = cx.try_global::<Resident>() {
                    resident.pop_up_later(None);
                }
            })
            .ok();
        }));
    }

    pub(crate) fn on_live_events(&mut self, batch: Vec<LiveEvent>, window: &mut Window, cx: &mut Context<Self>) {
        for event in batch {
            match event {
                LiveEvent::Snapshot(snapshot) => self.on_snapshot(snapshot, cx),
                LiveEvent::Focused { id, terminal } => {
                    println!("live: focused {id} · terminal {terminal:?}");
                    if let Some(hint) = terminal {
                        self.bring_terminal_forward(&hint, cx);
                    }
                    if let Some(why) = self.take_outdated_click(&id) {
                        self.show_outdated_banner(why, cx);
                    }
                }
                LiveEvent::NotInHerdr { id, gone } => self.land_on_session(&id, gone, NOT_IN_HERDR_NOTICE, window, cx),
                LiveEvent::FocusFailed { id, error, gone } => {
                    eprintln!("live: could not switch to {id}: {error}");
                    self.land_on_session(&id, gone, FOCUS_FAILED_NOTICE, window, cx);
                }
            }
        }
    }

    fn on_snapshot(&mut self, snapshot: Snapshot, cx: &mut Context<Self>) {
        let at = snapshot.at_ms;
        for tag in self.live.posted.take_outdated(&snapshot.sessions, at) {
            withdraw(&tag, cx);
        }
        // the answer comes after this snapshot is in place, to be judged by it
        if !self.live.delivered_asked {
            self.live.delivered_asked = true;
            #[cfg(test)]
            {
                self.live.delivered_queries += 1;
            }
            if let Some(tx) = self.live.delivered_tx.clone() {
                notify_auth::delivered(tx);
            }
        }
        self.live.warm = warm(&snapshot.sessions, at);
        let due = self.live.reminders.due(&snapshot.sessions, at);
        // the question comes before the first notification would, or that one is lost
        if !self.live.auth_requested && self.live.warm.iter().any(|w| w.ttl_ms == TTL_1H_MS) {
            self.live.auth_requested = true;
            if let Some(tx) = self.live.auth_tx.clone() {
                notify_auth::request(tx);
            }
        }
        self.read_back_authorization(at);
        let due: Vec<(Warm, Shown)> = due
            .into_iter()
            .map(|w| {
                let shown = self.shown(&w, cx);
                (w, shown)
            })
            .collect();
        if let Some(notification) = notification(&due, at, &chrono::Local) {
            println!("notify: {} · {} · {}", notification.tag, notification.title, notification.body.replace('\n', " / "));
            self.live.posted.add(notification.tag.to_string(), due.iter().map(|(w, _)| Told::of(w)).collect());
            cx.show_system_notification(notification);
        }
        self.live.snapshot = Some(snapshot);
        self.check_weekly_reminder(at, cx);
        self.sync_resident(cx);
    }

    /// What the notification center still holds (`notify_auth::delivered`): the cache reminders
    /// an earlier run left are withdrawn when out of date, and watched when not.
    pub(crate) fn on_delivered_notifications(&mut self, mut identifiers: Vec<String>, cx: &mut Context<Self>) {
        let Some(snapshot) = self.live.snapshot.as_ref() else { return };
        // this run's own may be listed by now
        identifiers.retain(|tag| !self.live.posted.holds(tag));
        let left = left_overs(&identifiers, &snapshot.sessions, snapshot.at_ms);
        for tag in &left.withdraw {
            withdraw(tag, cx);
        }
        for (tag, told) in left.keep {
            self.live.posted.add(tag, vec![told]);
        }
    }

    /// The Friday evening notification of the week's report, on the live thread's clock (`now_ms`,
    /// `ASM_LIVE_CLOCK_OFFSET_MS` included), once a week (`weekly::reminder_due`). Only a launch
    /// that allows it sends it (`LiveConfig::weekly_reminder`: not tests, not tours). An app bundle
    /// asks for the permission first and sends at the next beat once the question is settled, or
    /// the first notification would be lost while the question is on screen.
    pub(crate) fn check_weekly_reminder(&mut self, now_ms: i64, cx: &mut Context<Self>) {
        if !self.weekly.allowed || !self.weekly.reminder {
            return;
        }
        // this week so far, from Monday 4:00, as the status bar's Today reads the ledgers: a call
        // is activity whether or not its model has a public price (PRD「本周有活动」)
        let monday = crate::weekly::current_monday(now_ms, &chrono::Local);
        let mut week = None;
        let mut totals = || *week.get_or_insert_with(|| crate::usage_data::today_totals(&self.usage, &self.codex_usage, &self.agy_usage, monday, now_ms, &chrono::Local));
        let Some(iso_week) = crate::weekly::reminder_due(now_ms, &chrono::Local, true, self.weekly.last_week.as_deref(), || totals().responses) else { return };
        let (calls, cost) = (totals().responses, totals().marked_cost(agent_session_core::format::fmt_usd));
        if notify_auth::bundle_id().is_some() && !self.live.auth_answered {
            if !self.live.auth_requested {
                self.live.auth_requested = true;
                if let Some(tx) = self.live.auth_tx.clone() {
                    notify_auth::request(tx);
                }
            }
            return;
        }
        let notification = crate::reminder::weekly_notification(&iso_week, calls, &cost);
        println!("notify: {} · {} · {}", notification.tag, notification.title, notification.body);
        cx.show_system_notification(notification);
        self.weekly.last_week = Some(iso_week);
        self.persist(cx);
    }

    /// Looks at the sessions now rather than at the next beat (the window came back).
    pub(crate) fn poll_live_now(&self) {
        if let Some(live) = &self.live.live {
            live.request(LiveRequest::PollNow);
        }
    }

    /// Asks the system whether notifications are allowed, at most once a minute.
    fn read_back_authorization(&mut self, at_ms: i64) {
        if !self.live.auth_requested || self.live.auth_checked_ms.is_some_and(|t| at_ms - t < AUTH_QUERY_GAP_MS) {
            return;
        }
        self.live.auth_checked_ms = Some(at_ms);
        if let Some(tx) = self.live.auth_tx.clone() {
            notify_auth::query(tx);
        }
    }

    /// What the system says about the app's notifications (`notify_auth`).
    pub(crate) fn on_notification_auth(&mut self, event: AuthEvent, cx: &mut Context<Self>) {
        let status = match event {
            AuthEvent::Status(status) => status,
            AuthEvent::Answered => {
                self.live.auth_answered = true;
                // read what the user chose now, not at the next minute
                if let Some(tx) = self.live.auth_tx.clone() {
                    notify_auth::query(tx);
                }
                return;
            }
        };
        let denied = status == AuthStatus::Denied && self.live.auth_answered;
        if denied != self.live.notifications_off {
            println!("notifications: {}", if denied { "off" } else { "on" });
            self.live.notifications_off = denied;
            self.sync_resident(cx);
        }
    }

    /// How the table calls a session, or what the pid file knows of it.
    fn shown(&self, w: &Warm, cx: &Context<Self>) -> Shown {
        let delegate = self.table.read(cx).delegate();
        let row = delegate.row_by_id(&w.session_id);
        Shown::of(w, row.map(|r| (r.project.as_ref(), r.title.as_ref())))
    }

    /// The menu's Warm Caches group and how many hour-long caches are in their last ten minutes.
    pub(crate) fn warm_menu(&self, cx: &Context<Self>) -> (WarmMenu, usize) {
        let in_herdr: HashSet<&str> = self.live.snapshot.iter().flat_map(|s| s.in_herdr.iter().map(String::as_str)).collect();
        let menu = WarmMenu::new(&self.live.warm, self.live.notifications_off, |w| (self.shown(w, cx), in_herdr.contains(w.session_id.as_str())));
        (menu, self.live.warm.iter().filter(|w| w.expiring).count())
    }

    /// A menu row or a notification: herdr switches to the session's pane (the thread answers),
    /// or, where herdr has none, the session table opens on it. `outdated`: the notification
    /// clicked was, which is said once there.
    pub(crate) fn go_to_session(&mut self, id: &str, outdated: Option<Outdated>, window: &mut Window, cx: &mut Context<Self>) {
        println!("go to session: {id}");
        self.live.outdated_click = outdated.map(|why| (id.to_owned(), why));
        let sent = self.live.live.as_ref().is_some_and(|live| live.request(LiveRequest::Focus(id.to_owned())));
        if !sent {
            self.land_on_session(id, false, NOT_IN_HERDR_NOTICE, window, cx);
        }
    }

    /// No pane was switched to (there is none, herdr failed, or the session has ended): our
    /// window comes forward on the session table and says `notice`. A session the index does not
    /// have yet is scanned for first.
    fn land_on_session(&mut self, id: &str, gone: bool, notice: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        // a menu row that thought herdr had the session did not bring us forward at the click
        #[cfg(test)]
        self.live.effects.push("bring forward".into());
        if cx.try_global::<Resident>().is_some() {
            resident::bring_forward();
        }
        self.show_window(window, cx);
        self.set_view(MainView::Sessions, window, cx);
        if let Some(why) = self.take_outdated_click(id) {
            self.say(outdated_notice(why), window, cx);
        }
        if gone {
            self.say(SESSION_ENDED_NOTICE, window, cx);
            return;
        }
        if self.table.read(cx).delegate().row_by_id(id).is_some() {
            self.reveal_session(id, window, cx);
            self.say(notice, window, cx);
            return;
        }
        // the scan queued behind the one that may be running is the one that has the session
        let after_scan = self.live.scan_ends + u64::from(self.scan_in_flight) + 1;
        println!("go to session: {id} is not in the index, scanning (after scan {after_scan})");
        self.live.pending_reveal = Some(PendingReveal { id: id.to_owned(), after_scan, notice });
        self.rescan(false, cx);
    }

    #[cfg(test)]
    pub(crate) fn pending_reveal_waits(&self) -> bool {
        self.live.pending_reveal.is_some()
    }

    /// The scan a session was waited for ended: select it, or say it was not found.
    pub(crate) fn settle_pending_reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.live.pending_reveal.as_ref() else { return };
        if self.live.scan_ends < pending.after_scan {
            return;
        }
        let Some(PendingReveal { id, notice, .. }) = self.live.pending_reveal.take() else { return };
        // a session so new that it has no prompt yet may still have no row: then only the notice
        if self.table.read(cx).delegate().row_by_id(&id).is_some() {
            self.reveal_session(&id, window, cx);
        }
        self.say(notice, window, cx);
    }

    fn bring_terminal_forward(&mut self, hint: &agent_session_core::live::TerminalHint, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.live.effects.push(format!("terminal {hint:?}"));
        // the test platform has no menu bar item, and no terminal to bring forward
        if cx.try_global::<Resident>().is_some() {
            resident::activate_terminal(hint);
        }
    }

    /// The commands only the live features add to `on_resident_command`.
    pub(crate) fn on_live_command(&mut self, command: ResidentCommand, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            ResidentCommand::GoToSession(id) => self.go_to_session(&id, None, window, cx),
            ResidentCommand::ShowMenu => self.open_menu_after(MENU_AFTER_CLICK, cx),
            ResidentCommand::OpenSessionsList => {
                self.show_window(window, cx);
                self.set_view(MainView::Sessions, window, cx);
            }
            ResidentCommand::OpenNotificationSettings => {
                let id = notify_auth::bundle_id().unwrap_or_else(|| FALLBACK_BUNDLE_ID.into());
                let url = format!("x-apple.systempreferences:com.apple.Notifications-Settings.extension?id={id}");
                #[cfg(test)]
                self.live.effects.push(format!("open {url}"));
                #[cfg(not(test))]
                cx.open_url(&url);
            }
            ResidentCommand::MenuClosed => {
                if let Some(resident) = cx.try_global::<Resident>() {
                    resident.flush_warm();
                }
            }
            _ => {}
        }
    }
}

fn withdraw(tag: &str, cx: &mut App) {
    println!("notify: withdraw {tag}");
    cx.dismiss_system_notification(tag);
}

fn forget_click(cx: &mut App) {
    if cx.has_global::<NotificationClick>() {
        cx.remove_global::<NotificationClick>();
    }
}
