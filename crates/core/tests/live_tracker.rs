//! `LiveTracker::poll` on a throw-away Claude directory: pid files that point at real (sleep)
//! processes, transcripts copied from the fixtures.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use agent_session_core::claude::paths::{ClaudeDir, encode_project_path};
use agent_session_core::live::procs::start_time_ms;
use agent_session_core::live::{LiveStatus, LiveTracker, PidFileWatch};

const T0: i64 = 1_796_119_200_000;
const CWD: &str = "/Users/me/Code/alpha";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/live").join(format!("{name}.jsonl"))
}

struct Fixture {
    dir: tempfile::TempDir,
    children: Vec<Child>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("sessions")).unwrap();
        Fixture { dir, children: Vec::new() }
    }

    fn tracker(&self) -> LiveTracker {
        LiveTracker::new(ClaudeDir::new(self.dir.path()))
    }

    /// A running process and its pid file; returns the pid.
    fn session(&mut self, id: &str, status: &str, extra: &str) -> u32 {
        let child = Command::new("sleep").arg("600").spawn().unwrap();
        let pid = child.id();
        let started = start_time_ms(pid).unwrap();
        self.children.push(child);
        let json = format!(r#"{{"pid":{pid},"sessionId":"{id}","cwd":"{CWD}","startedAt":{started},"kind":"interactive","entrypoint":"cli","name":"n-{id}","status":"{status}"{extra}}}"#);
        std::fs::write(self.dir.path().join("sessions").join(format!("{pid}.json")), json).unwrap();
        pid
    }

    fn transcript(&self, id: &str, fixture_name: &str) -> PathBuf {
        let dir = self.dir.path().join("projects").join(encode_project_path(CWD));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{id}.jsonl"));
        std::fs::copy(fixture(fixture_name), &path).unwrap();
        path
    }
}

#[test]
fn a_running_session_comes_with_its_cache_window() {
    let mut f = Fixture::new();
    let pid = f.session("s1", "idle", "");
    let path = f.transcript("s1", "one_hour");
    let sessions = f.tracker().poll();
    assert_eq!(sessions.len(), 1);
    let s = &sessions[0];
    assert_eq!((s.session_id.as_str(), s.pid, s.status, s.name.as_deref()), ("s1", pid, LiveStatus::Idle, Some("n-s1")));
    assert_eq!(s.transcript.as_deref(), Some(path.as_path()));
    let cache = s.cache.as_ref().unwrap();
    assert_eq!((cache.request_ms, cache.expires_ms, cache.context), (T0, T0 + 3_600_000, 152_000));
}

#[test]
fn a_line_appended_to_the_transcript_moves_the_window_at_the_next_poll() {
    let mut f = Fixture::new();
    f.session("s1", "idle", "");
    let path = f.transcript("s1", "one_hour");
    let mut tracker = f.tracker();
    assert_eq!(tracker.poll()[0].cache.as_ref().unwrap().request_ms, T0);
    // the same poll again reads nothing new
    assert_eq!(tracker.poll()[0].cache.as_ref().unwrap().request_ms, T0);
    let text = std::fs::read_to_string(fixture("two_requests")).unwrap();
    let rest: String = text.lines().skip(3).map(|l| format!("{l}\n")).collect();
    use std::io::Write;
    std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(rest.as_bytes()).unwrap();
    assert_eq!(tracker.poll()[0].cache.as_ref().unwrap().request_ms, T0 + 30 * 60_000);
}

#[test]
fn a_session_without_a_transcript_yet_is_listed_without_a_cache() {
    let mut f = Fixture::new();
    f.session("fresh", "idle", "");
    let sessions = f.tracker().poll();
    assert_eq!(sessions.len(), 1);
    assert_eq!((sessions[0].transcript.clone(), sessions[0].cache.clone()), (None, None));
}

#[test]
fn the_transcript_is_found_in_another_project_directory_too() {
    let mut f = Fixture::new();
    f.session("moved", "idle", "");
    let other = f.dir.path().join("projects/-some-other-dir");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::copy(fixture("one_hour"), other.join("moved.jsonl")).unwrap();
    let sessions = f.tracker().poll();
    assert_eq!(sessions[0].transcript.as_deref(), Some(other.join("moved.jsonl").as_path()));
    assert!(sessions[0].cache.is_some());
}

#[test]
fn a_dead_process_a_reused_pid_and_an_sdk_session_are_not_listed() {
    let mut f = Fixture::new();
    let live = f.session("live", "idle", "");
    f.session("sdk", "idle", "");
    // the pid file of the sdk one: rewrite its entrypoint
    let sdk_pid = f.children.last().unwrap().id();
    let path = f.dir.path().join("sessions").join(format!("{sdk_pid}.json"));
    std::fs::write(&path, std::fs::read_to_string(&path).unwrap().replace("\"cli\"", "\"sdk-ts\"")).unwrap();
    // a crash leaves its file behind, and its pid may be someone else's by now: this test process is alive, but did not start then
    let me = std::process::id();
    std::fs::write(f.dir.path().join("sessions/reused.json"), format!(r#"{{"pid":{me},"sessionId":"reused","startedAt":1000,"kind":"interactive","entrypoint":"cli","status":"idle"}}"#)).unwrap();
    // and one whose process is gone
    let mut gone = Command::new("true").spawn().unwrap();
    let gone_pid = gone.id();
    let started = start_time_ms(gone_pid).unwrap_or(T0);
    gone.wait().unwrap();
    std::fs::write(f.dir.path().join("sessions/gone.json"), format!(r#"{{"pid":{gone_pid},"sessionId":"gone","startedAt":{started},"status":"idle"}}"#)).unwrap();

    let mut tracker = f.tracker();
    let sessions = tracker.poll();
    assert_eq!(sessions.iter().map(|s| s.pid).collect::<Vec<_>>(), [live]);
}

#[test]
fn two_pid_files_of_one_session_count_once_with_the_newer_process() {
    let mut f = Fixture::new();
    let first = f.session("same", "idle", "");
    std::thread::sleep(std::time::Duration::from_millis(5));
    let second = f.session("same", "waiting", "");
    let sessions = f.tracker().poll();
    assert_eq!(sessions.len(), 1);
    assert!(second != first);
    assert_eq!((sessions[0].pid, sessions[0].status), (second, LiveStatus::Waiting));
}

#[test]
fn a_session_that_ends_leaves_the_list() {
    let mut f = Fixture::new();
    f.session("s1", "idle", "");
    f.transcript("s1", "one_hour");
    let mut tracker = f.tracker();
    assert_eq!(tracker.poll().len(), 1);
    let mut child = f.children.pop().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(tracker.poll().is_empty());
}

#[test]
fn without_any_pid_file_the_transcripts_are_looked_at_once_in_ten_minutes() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = dir.path().join("sessions");
    let mut watch = PidFileWatch::default();
    let scans = std::cell::Cell::new(0);
    let mut check = |at_ms: i64, written: bool| {
        watch.check(&sessions, at_ms, || {
            scans.set(scans.get() + 1);
            written
        })
    };
    // nothing open, nothing written: a normal idle machine, ten minutes of 15 s ticks
    for tick in 0..40 {
        assert!(!check(1_000 + tick * 15_000, false));
    }
    assert_eq!(scans.get(), 1);
    // ten minutes after the last look: again, and now something was written
    assert!(check(601_000, true));
    assert_eq!(scans.get(), 2);
    assert!(!check(1_201_000, true), "said once");
}

#[test]
fn any_pid_file_means_nothing_is_wrong_even_one_of_an_sdk_process() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = dir.path().join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(sessions.join("1.abc.key"), "x").unwrap();
    let mut watch = PidFileWatch::default();
    assert!(watch.check(&sessions, 1_000, || true), "a key file is not a pid file");
    std::fs::write(sessions.join("1.json"), r#"{"pid":1,"sessionId":"s","entrypoint":"sdk-ts"}"#).unwrap();
    assert!(!watch.check(&sessions, 700_000, || panic!("no reason to look at the transcripts")));
    // they go again: it can be said again
    std::fs::remove_file(sessions.join("1.json")).unwrap();
    assert!(watch.check(&sessions, 1_400_000, || true));
}

/// Read-only look at the real `~/.claude` (`cargo test -p agent-session-core --test live_tracker real_ -- --ignored --nocapture`).
#[test]
#[ignore]
fn real_sessions_on_this_machine() {
    let mut tracker = LiveTracker::new(ClaudeDir::from_env());
    let started = std::time::Instant::now();
    let sessions = tracker.poll();
    let first = started.elapsed();
    let started = std::time::Instant::now();
    tracker.poll();
    println!("{} sessions: first poll {first:?}, second {:?}", sessions.len(), started.elapsed());
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    for s in &sessions {
        let cache = s.cache.as_ref().map(|c| format!("ttl {}m, {}s left, ctx {}", c.ttl_ms / 60_000, (c.expires_ms - now) / 1000, c.context));
        println!("{:?} {:?} {:?}", s.pid, s.status, cache);
    }
}
