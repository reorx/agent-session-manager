//! The `asm-live` thread: every few seconds it asks `core::live` which sessions run and how long
//! their prompt caches last, asks herdr (when installed) which of them it has a pane for, and
//! sends the result to the window as a `Snapshot`. It touches neither the index nor the usage
//! ledger. A `Focus` request switches herdr to the session's pane.
//!
//! What it runs is settled by `LiveConfig`, which only `AppPaths::from_env` fills from the
//! environment: the tests build the app without a thread (`enabled: false`), or with one pointed
//! at a fake herdr script and a clock set forward, so nothing under test runs the real herdr or
//! waits for real time.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use agent_session_core::claude::paths::ClaudeDir;
use agent_session_core::live::herdr::{AgentKind, Herdr};
use agent_session_core::live::{LiveSession, LiveTracker, PidFileWatch, TerminalHint, procs, recent_transcript_activity};
use async_channel::Receiver;

/// How often the thread looks at the sessions.
pub const POLL_INTERVAL: Duration = Duration::from_secs(15);

/// Where the thread finds herdr.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum HerdrSetting {
    /// Never: sessions have no pane (and nothing is run).
    #[default]
    Off,
    /// The usual places (`Herdr::locate`).
    Auto,
    /// This executable.
    Path(PathBuf),
}

/// What the live thread runs and how: part of `AppPaths`. The default starts nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveConfig {
    /// Whether the app starts the thread at all.
    pub enabled: bool,
    pub herdr: HerdrSetting,
    pub poll_interval: Duration,
    /// Added to the clock the thread reads (ms): puts a session's cache window nearer its end
    /// without waiting for it (`ASM_LIVE_CLOCK_OFFSET_MS`). The Friday weekly report reminder
    /// reads the same clock (the snapshot's `at_ms`).
    pub clock_offset_ms: i64,
    /// This launch may send the Friday weekly report reminder (when the user's switch is on).
    /// Off by default and for a scripted tour (`AppPaths::from_env`): the switch is on by
    /// default, and neither a test nor a screenshot run may post a notification.
    pub weekly_reminder: bool,
}

impl Default for LiveConfig {
    fn default() -> Self {
        LiveConfig { enabled: false, herdr: HerdrSetting::Off, poll_interval: POLL_INTERVAL, clock_offset_ms: 0, weekly_reminder: false }
    }
}

impl LiveConfig {
    /// The app as it runs for a person: the thread on, herdr looked up (`ASM_HERDR` names one),
    /// the clock set forward by `ASM_LIVE_CLOCK_OFFSET_MS` (underscores allowed) if it is set.
    pub fn from_env() -> Self {
        let herdr = match std::env::var_os("ASM_HERDR").filter(|v| !v.is_empty()) {
            Some(path) => HerdrSetting::Path(PathBuf::from(path)),
            None => HerdrSetting::Auto,
        };
        let clock_offset_ms = std::env::var("ASM_LIVE_CLOCK_OFFSET_MS").ok().and_then(|v| v.replace('_', "").trim().parse().ok()).unwrap_or(0);
        LiveConfig { enabled: true, herdr, poll_interval: POLL_INTERVAL, clock_offset_ms, weekly_reminder: true }
    }

    /// Now (Unix ms) on the thread's clock.
    pub fn now_ms(&self) -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64) + self.clock_offset_ms
    }

    fn herdr(&self) -> Option<Herdr> {
        match &self.herdr {
            HerdrSetting::Off => None,
            HerdrSetting::Auto => Herdr::locate(None),
            HerdrSetting::Path(path) => Herdr::locate(Some(path)),
        }
    }
}

pub enum LiveRequest {
    /// Look now instead of at the next beat.
    PollNow,
    /// Switch herdr to the session's pane; the answer is `Focused`, `NotInHerdr` or `FocusFailed`.
    Focus(String),
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    /// The thread's clock when it looked (Unix ms, offset included).
    pub at_ms: i64,
    pub sessions: Vec<LiveSession>,
    /// The sessions herdr has a Claude pane for.
    pub in_herdr: HashSet<String>,
}

#[derive(Debug)]
pub enum LiveEvent {
    Snapshot(Snapshot),
    /// herdr switched to the session's pane; `terminal` is the application it runs in here.
    Focused { id: String, terminal: Option<TerminalHint> },
    /// No pane has the session: it does not run in herdr, or it has ended (`gone`).
    NotInHerdr { id: String, gone: bool },
    /// herdr is there but a command of it failed: it did not answer, or the pane could not be
    /// switched to (`gone`: the session has ended anyway).
    FocusFailed { id: String, error: String, gone: bool },
}

pub struct Live {
    requests: mpsc::Sender<LiveRequest>,
}

impl Live {
    pub fn spawn(config: LiveConfig, claude: ClaudeDir) -> (Live, Receiver<LiveEvent>) {
        let (requests, request_rx) = mpsc::channel();
        let (events, event_rx) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("asm-live".into())
            .spawn(move || run(config, claude, request_rx, events))
            .expect("failed to spawn the live thread");
        (Live { requests }, event_rx)
    }

    /// False when the thread is gone.
    pub fn request(&self, request: LiveRequest) -> bool {
        self.requests.send(request).is_ok()
    }
}

fn run(config: LiveConfig, claude: ClaudeDir, requests: mpsc::Receiver<LiveRequest>, events: async_channel::Sender<LiveEvent>) {
    let mut thread = Thread { tracker: LiveTracker::new(claude.clone()), claude, herdr: config.herdr(), config, last_tick: None, pid_file_watch: PidFileWatch::default() };
    println!("live: started (herdr {})", if thread.herdr.is_some() { "found" } else { "not used" });
    let mut due = true;
    loop {
        if due && events.send_blocking(LiveEvent::Snapshot(thread.snapshot())).is_err() {
            break;
        }
        due = true;
        match requests.recv_timeout(thread.config.poll_interval) {
            Ok(LiveRequest::PollNow) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(LiveRequest::Focus(id)) => {
                due = false;
                if events.send_blocking(thread.focus(&id)).is_err() {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    println!("live: stopped");
}

struct Thread {
    tracker: LiveTracker,
    claude: ClaudeDir,
    herdr: Option<Herdr>,
    config: LiveConfig,
    last_tick: Option<Instant>,
    pid_file_watch: PidFileWatch,
}

impl Thread {
    fn snapshot(&mut self) -> Snapshot {
        let started = Instant::now();
        let sessions = self.tracker.poll();
        let in_herdr = self.panes_of(&sessions);
        let at_ms = self.config.now_ms();
        // the window is closed for hours at a time: the gap between ticks shows whether the system
        // keeps this thread on its beat while the app is in the background (App Nap)
        let since = self.last_tick.replace(started).map_or_else(|| "first".to_string(), |t| format!("{}ms", started.duration_since(t).as_millis()));
        println!("live: tick · {} sessions · {} in herdr · {}ms to look · {since} since the last", sessions.len(), in_herdr.len(), started.elapsed().as_millis());
        self.check_pid_files(at_ms);
        Snapshot { at_ms, sessions, in_herdr }
    }

    /// Claude Code may keep its pid files elsewhere one day: say so once when transcripts are
    /// being written but there is no pid file at all.
    fn check_pid_files(&mut self, at_ms: i64) {
        // file times are of the real clock
        let now_ms = at_ms - self.config.clock_offset_ms;
        let (sessions, projects) = (self.tracker.sessions_dir(), self.claude.projects_dir());
        if self.pid_file_watch.check(&sessions, now_ms, || recent_transcript_activity(&projects, now_ms, 10 * 60_000)) {
            eprintln!("live: transcripts were written in the last 10 minutes, but {} has no pid files", sessions.display());
        }
    }

    /// The sessions among `sessions` that herdr has a Claude pane for.
    fn panes_of(&mut self, sessions: &[LiveSession]) -> HashSet<String> {
        let Some(herdr) = self.herdr.as_ref() else { return HashSet::new() };
        match herdr.agents() {
            Ok(agents) => agents
                .into_iter()
                .filter(|a| a.kind == AgentKind::Claude)
                .filter_map(|a| a.session_id)
                .filter(|id| sessions.iter().any(|s| &s.session_id == id))
                .collect(),
            Err(err) => {
                eprintln!("live: herdr agent list: {err:#}");
                HashSet::new()
            }
        }
    }

    fn focus(&mut self, id: &str) -> LiveEvent {
        // herdr may have been installed since the start
        if self.herdr.is_none() {
            self.herdr = self.config.herdr();
        }
        let Some(herdr) = self.herdr.clone() else { return self.not_in_herdr(id) };
        let agents = match herdr.agents() {
            Ok(agents) => agents,
            // no server running, or no answer in time: not the same as "herdr has no pane for it"
            Err(err) => return self.focus_failed(id, &err),
        };
        let Some(agent) = agents.into_iter().find(|a| a.kind == AgentKind::Claude && a.session_id.as_deref() == Some(id)) else {
            return self.not_in_herdr(id);
        };
        match herdr.focus(&agent.pane_id) {
            Ok(()) => LiveEvent::Focused { id: id.to_owned(), terminal: procs::local_terminal() },
            Err(err) => self.focus_failed(id, &err),
        }
    }

    fn focus_failed(&mut self, id: &str, err: &anyhow::Error) -> LiveEvent {
        LiveEvent::FocusFailed { id: id.to_owned(), error: format!("{err:#}"), gone: self.gone(id) }
    }

    /// The session's process is not running any more.
    fn gone(&mut self, id: &str) -> bool {
        !self.tracker.poll().iter().any(|s| s.session_id == id)
    }

    fn not_in_herdr(&mut self, id: &str) -> LiveEvent {
        LiveEvent::NotInHerdr { id: id.to_owned(), gone: self.gone(id) }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn the_default_starts_nothing_and_asks_for_no_herdr() {
        let config = LiveConfig::default();
        assert!(!config.enabled);
        assert_eq!(config.herdr, HerdrSetting::Off);
        assert!(config.herdr().is_none(), "Off does not even look for the binary");
        assert_eq!(config.clock_offset_ms, 0);
        assert!(!config.weekly_reminder, "no Friday notification from a bare configuration");
    }

    #[test]
    fn the_clock_is_set_forward_by_the_offset() {
        let config = LiveConfig { clock_offset_ms: 2_940_000, ..LiveConfig::default() };
        let plain = LiveConfig::default().now_ms();
        let shifted = config.now_ms();
        assert!((shifted - plain - 2_940_000).abs() < 1_000);
    }
}
