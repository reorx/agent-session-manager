//! The window's side of the cache reminder: what `asm-live` found (`on_live_events`), the
//! notifications and menu rows made of it, and what a click on either does.
//!
//! The state lives on the main thread (`LiveState`); the thread only reads files and herdr and
//! sends snapshots. The decisions are `core::live::policy`'s and the words `reminder.rs`'s.

use std::collections::HashSet;

use agent_session_core::claude::paths::ClaudeDir;
use agent_session_core::live::policy::{Reminders, Warm, warm};
use agent_session_core::live::tail::TTL_1H_MS;
use gpui_kit::{Context, Task, Window};

use crate::live::{Live, LiveConfig, LiveEvent, LiveRequest, Snapshot};
use crate::reminder::{Shown, WarmMenu, command_for, notification};
use crate::resident::{self, Resident, ResidentCommand};
use crate::{AppRoot, MainView, notify_auth};

pub const NOT_IN_HERDR_NOTICE: &str = "这个会话不在 herdr 里，请到它所在的终端继续";
pub const SESSION_ENDED_NOTICE: &str = "这个会话已经退出";
pub const FOCUS_FAILED_NOTICE: &str = "herdr 没能切换到这个会话，请到它所在的终端继续";
/// How often the permission is read back at most.
const AUTH_QUERY_GAP_MS: i64 = 60_000;
/// The default bundle id for the settings link when the app is not run from a bundle.
const FALLBACK_BUNDLE_ID: &str = "com.reorx.agent-session-manager";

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
    pub snapshot: Option<Snapshot>,
    /// The warm sessions of the last snapshot, soonest first.
    pub warm: Vec<Warm>,
    /// The user turned the app's notifications off (as last read back).
    pub notifications_off: bool,
    auth_requested: bool,
    auth_checked_ms: Option<i64>,
    pub pending_reveal: Option<PendingReveal>,
    /// Scans that ended (done, skipped or failed) since the start.
    pub scan_ends: u64,
    auth_tx: Option<async_channel::Sender<bool>>,
    tasks: Vec<Task<()>>,
    /// What the app was asked to do outside its window, in order (a terminal to the front, the
    /// menu, the settings page): the test platform has none of them.
    #[cfg(test)]
    pub effects: Vec<String>,
}

impl AppRoot {
    /// Starts the thread (when the configuration has one) and listens for notification clicks.
    pub(crate) fn start_live(&mut self, config: LiveConfig, claude: ClaudeDir, window: &mut Window, cx: &mut Context<Self>) {
        // a click on a notification, its body or a button: whatever the window is doing
        let handle = window.window_handle();
        let this = cx.entity().downgrade();
        cx.on_system_notification_response(move |response, cx| {
            let Some(command) = command_for(&response) else { return };
            println!("notification: {} · {:?} → {command:?}", response.tag, response.action_id);
            handle
                .update(cx, |_, window, cx| {
                    this.update(cx, |app, cx| app.on_resident_command(command, window, cx)).ok();
                })
                .ok();
        });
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
            while let Ok(denied) = answers.recv().await {
                if this.update(cx, |this, cx| this.on_notification_auth(denied, cx)).is_err() {
                    break;
                }
            }
        });
        self.live.tasks.extend([pump, auth]);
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
        self.live.warm = warm(&snapshot.sessions, at);
        let due = self.live.reminders.due(&snapshot.sessions, at);
        // the question comes before the first notification would, or that one is lost
        if !self.live.auth_requested && self.live.warm.iter().any(|w| w.ttl_ms == TTL_1H_MS) {
            self.live.auth_requested = true;
            notify_auth::request();
        }
        self.read_back_authorization(at);
        let due: Vec<(Warm, Shown)> = due
            .into_iter()
            .map(|w| {
                let shown = self.shown(&w, cx);
                (w, shown)
            })
            .collect();
        if let Some(notification) = notification(&due, at) {
            println!("notify: {} · {} · {}", notification.tag, notification.title, notification.body.replace('\n', " / "));
            cx.show_system_notification(notification);
        }
        self.live.snapshot = Some(snapshot);
        self.sync_resident(cx);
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

    /// What the system says about the app's notifications (`notify_auth::query`).
    pub(crate) fn on_notification_auth(&mut self, denied: bool, cx: &mut Context<Self>) {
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
    /// or, where herdr has none, the session table opens on it.
    pub(crate) fn go_to_session(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        println!("go to session: {id}");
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
            ResidentCommand::GoToSession(id) => self.go_to_session(&id, window, cx),
            ResidentCommand::ShowMenu => {
                #[cfg(test)]
                self.live.effects.push("menu".into());
                if let Some(resident) = cx.try_global::<Resident>() {
                    resident.pop_up_later(None);
                }
            }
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
