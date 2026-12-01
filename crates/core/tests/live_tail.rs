//! `live::tail`: the cache window (last valid main-thread request + its TTL) read from the end of
//! a running session's transcript. Fixtures: `tests/fixtures/live/*.jsonl` (`gen_fixtures.py`).

use std::path::{Path, PathBuf};

use agent_session_core::live::tail::{CacheWindow, TailState};

const T0: i64 = 1_796_119_200_000; // 2026-12-01T10:00:00Z
const MIN: i64 = 60_000;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/live").join(format!("{name}.jsonl"))
}

fn window_of(name: &str) -> Option<CacheWindow> {
    TailState::open(&fixture(name)).unwrap().window()
}

fn window(request_ms: i64, ttl_min: i64, context: u64) -> CacheWindow {
    CacheWindow { request_ms, ttl_ms: ttl_min * MIN, expires_ms: request_ms + ttl_min * MIN, context, model: Some("claude-opus-5-5".into()) }
}

#[test]
fn a_one_hour_request_gives_a_window_that_ends_an_hour_after_it_started() {
    // the request's own start time, not the answer's (0.5 s later)
    assert_eq!(window_of("one_hour"), Some(window(T0, 60, 152_000)));
}

#[test]
fn the_latest_answered_request_decides() {
    assert_eq!(window_of("two_requests"), Some(window(T0 + 30 * MIN, 60, 152_000)));
}

#[test]
fn markers_without_a_ttl_mean_five_minutes() {
    assert_eq!(window_of("five_minutes"), Some(window(T0, 5, 152_000)));
}

#[test]
fn a_request_that_only_writes_ephemeral_drops_the_window_to_five_minutes() {
    assert_eq!(window_of("ttl_drop"), Some(window(T0 + 30 * MIN, 5, 152_000)));
}

#[test]
fn a_request_without_cache_control_keeps_the_ttl_before_it() {
    let w = window_of("ttl_omitted").unwrap();
    assert_eq!((w.request_ms, w.ttl_ms, w.context), (T0 + 30 * MIN, 60 * MIN, 160_000));
    // an empty list and a value of the wrong type are as good as missing
    assert_eq!(window_of("ttl_empty").unwrap().ttl_ms, 60 * MIN);
    assert_eq!(window_of("ttl_odd").unwrap().ttl_ms, 60 * MIN);
}

#[test]
fn a_request_nothing_answered_never_counts() {
    assert_eq!(window_of("no_response"), Some(window(T0, 60, 152_000)));
}

#[test]
fn requests_of_other_sources_are_not_the_main_thread() {
    assert_eq!(window_of("sdk_only"), None);
    // and one between the main request and its answer does not take its place
    assert_eq!(window_of("sdk_between"), Some(window(T0, 60, 152_000)));
}

#[test]
fn answers_that_did_not_refresh_the_cache_do_not_commit() {
    assert_eq!(window_of("sidechain_reply"), Some(window(T0, 60, 152_000)), "a subagent's answer");
    assert_eq!(window_of("synthetic_reply"), None, "<synthetic> is Claude Code's own error text");
    assert_eq!(window_of("no_usage"), None);
    assert_eq!(window_of("other_ref"), None, "the answer names another request");
}

#[test]
fn an_answer_without_a_request_reference_belongs_to_the_pending_request() {
    assert_eq!(window_of("no_ref"), Some(window(T0, 60, 152_000)));
}

#[test]
fn compaction_ends_the_window_until_the_next_main_call() {
    assert_eq!(window_of("compact_last"), None);
    assert_eq!(window_of("compact_then_call"), Some(window(T0 + 60 * MIN, 60, 152_000)));
}

#[test]
fn an_answer_after_a_compaction_does_not_take_the_request_from_before_it() {
    let one_hour = std::fs::read_to_string(fixture("one_hour")).unwrap();
    let answer = one_hour.lines().find(|line| line.contains("\"usage\"")).unwrap();
    let boundary = r#"{"type":"system","subtype":"compact_boundary"}"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    // an answer with usage but no `api-request` of its own after the compaction
    std::fs::write(&path, format!("{one_hour}{boundary}\n{answer}\n")).unwrap();
    assert_eq!(TailState::open(&path).unwrap().window(), None);
}

#[test]
fn a_file_without_requests_has_no_window() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.jsonl");
    std::fs::write(&path, "").unwrap();
    assert_eq!(TailState::open(&path).unwrap().window(), None);
    std::fs::write(&path, "{\"type\":\"user\",\"message\":{\"content\":\"hi\"}}\nnot json\n").unwrap();
    assert_eq!(TailState::open(&path).unwrap().window(), None);
}

/// Reading only the end, or the end and then what was appended, finds what reading it all does.
#[test]
fn every_way_to_split_a_file_gives_the_same_window() {
    for name in ["one_hour", "two_requests", "ttl_drop", "ttl_omitted", "no_response", "sdk_between", "compact_then_call", "compact_last"] {
        let full = std::fs::read(fixture(name)).unwrap();
        let whole = TailState::open(&fixture(name)).unwrap().window();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        // every byte position: also those in the middle of a line (a write in progress)
        for cut in (0..=full.len()).step_by(7).chain([full.len()]) {
            std::fs::write(&path, &full[..cut]).unwrap();
            let mut state = TailState::open(&path).unwrap();
            std::fs::write(&path, &full).unwrap();
            state.append(&path).unwrap();
            assert_eq!(state.window(), whole, "{name} cut at byte {cut} of {}", full.len());
        }
    }
}

#[test]
fn a_line_still_being_written_waits_for_its_end() {
    let full = std::fs::read_to_string(fixture("one_hour")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    // everything but the last newline: the answer is not complete yet
    let cut = full.trim_end().len();
    std::fs::write(&path, &full[..cut]).unwrap();
    let mut state = TailState::open(&path).unwrap();
    assert_eq!(state.window(), None);
    std::fs::write(&path, &full).unwrap();
    state.append(&path).unwrap();
    assert_eq!(state.window(), Some(window(T0, 60, 152_000)));
}

#[test]
fn a_file_that_got_shorter_is_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    std::fs::copy(fixture("two_requests"), &path).unwrap();
    let mut state = TailState::open(&path).unwrap();
    assert_eq!(state.window().unwrap().request_ms, T0 + 30 * MIN);
    std::fs::copy(fixture("one_hour"), &path).unwrap();
    state.append(&path).unwrap();
    assert_eq!(state.window(), Some(window(T0, 60, 152_000)));
}

#[test]
fn a_new_answer_appended_moves_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    std::fs::copy(fixture("one_hour"), &path).unwrap();
    let mut state = TailState::open(&path).unwrap();
    let more = std::fs::read_to_string(fixture("two_requests")).unwrap();
    let second: String = more.lines().skip(3).map(|l| format!("{l}\n")).collect();
    use std::io::Write;
    std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(second.as_bytes()).unwrap();
    state.append(&path).unwrap();
    assert_eq!(state.window().unwrap().request_ms, T0 + 30 * MIN);
}

/// A line of 300 KB (a pasted file) sits between the request and the end: reading the last 256 KB
/// finds only a cut-off piece of it, and the window grows until it reaches the request.
#[test]
fn a_request_behind_a_very_long_line_is_still_found() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    let mut text = std::fs::read_to_string(fixture("one_hour")).unwrap();
    for n in 0..3 {
        let filler = "x".repeat(300_000 + n * 1000);
        text.push_str(&format!("{{\"type\":\"user\",\"uuid\":\"big-{n}\",\"message\":{{\"role\":\"user\",\"content\":\"{filler}\"}}}}\n"));
    }
    std::fs::write(&path, &text).unwrap();
    assert!(text.len() > 900_000);
    assert_eq!(TailState::open(&path).unwrap().window(), Some(window(T0, 60, 152_000)));
}

/// Lines straddling every window edge: the same window however the filler moves them.
#[test]
fn a_line_crossing_the_edge_of_the_window_does_not_hide_the_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    let base = std::fs::read_to_string(fixture("one_hour")).unwrap();
    for pad in [0usize, 1, 17, 255, 4096, 65_000, 131_071] {
        let mut text = base.clone();
        text.push_str(&format!("{{\"type\":\"user\",\"uuid\":\"pad\",\"message\":{{\"role\":\"user\",\"content\":\"{}\"}}}}\n", "y".repeat(200_000 + pad)));
        text.push_str(&format!("{{\"type\":\"user\",\"uuid\":\"pad2\",\"message\":{{\"role\":\"user\",\"content\":\"{}\"}}}}\n", "z".repeat(40_000 + pad)));
        std::fs::write(&path, &text).unwrap();
        assert_eq!(TailState::open(&path).unwrap().window(), Some(window(T0, 60, 152_000)), "pad {pad}");
    }
}

/// Past the upper bound (8 MB) the request is given up on, not searched for through the whole file.
#[test]
fn a_request_further_back_than_the_limit_gives_no_window() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    let mut text = std::fs::read_to_string(fixture("one_hour")).unwrap();
    let line = format!("{{\"type\":\"user\",\"uuid\":\"big\",\"message\":{{\"role\":\"user\",\"content\":\"{}\"}}}}\n", "x".repeat(1_000_000));
    for _ in 0..9 {
        text.push_str(&line);
    }
    std::fs::write(&path, &text).unwrap();
    assert_eq!(TailState::open(&path).unwrap().window(), None);
    // appending then finds whatever comes next
    let mut state = TailState::open(&path).unwrap();
    let more = std::fs::read_to_string(fixture("two_requests")).unwrap();
    let second: String = more.lines().skip(3).map(|l| format!("{l}\n")).collect();
    use std::io::Write;
    std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(second.as_bytes()).unwrap();
    state.append(&path).unwrap();
    assert_eq!(state.window().unwrap().request_ms, T0 + 30 * MIN);
}
