//! `live::policy`: which caches are warm and when the user is reminded.

use agent_session_core::live::policy::{MIN_CONTEXT, Reminders, warm};
use agent_session_core::live::tail::{CacheWindow, TTL_1H_MS, TTL_5M_MS};
use agent_session_core::live::{LiveSession, LiveStatus};

const MIN: i64 = 60_000;
const START: i64 = 1_796_119_200_000;

fn session(id: &str, status: LiveStatus, request_ms: i64, ttl_ms: i64, context: u64) -> LiveSession {
    LiveSession {
        session_id: id.into(),
        pid: 100,
        cwd: "/Users/me/Code/alpha".into(),
        name: Some(format!("name-{id}")),
        status,
        transcript: None,
        cache: Some(CacheWindow { request_ms, ttl_ms, expires_ms: request_ms + ttl_ms, context, model: None }),
    }
}

fn hour(id: &str, request_ms: i64) -> LiveSession {
    session(id, LiveStatus::Idle, request_ms, TTL_1H_MS, 152_000)
}

#[test]
fn an_hour_long_cache_is_due_for_a_reminder_at_the_fiftieth_minute() {
    let mut reminders = Reminders::default();
    let sessions = [hour("a", START)];
    assert!(reminders.due(&sessions, START + 49 * MIN + 59_000).is_empty());
    let due = reminders.due(&sessions, START + 50 * MIN);
    assert_eq!(due.len(), 1);
    assert_eq!((due[0].session_id.as_str(), due[0].remaining_ms, due[0].context, due[0].expiring), ("a", 10 * MIN, 152_000, true));
}

#[test]
fn a_cache_is_reminded_once_and_a_new_request_starts_a_new_one() {
    let mut reminders = Reminders::default();
    assert_eq!(reminders.due(&[hour("a", START)], START + 50 * MIN).len(), 1);
    assert!(reminders.due(&[hour("a", START)], START + 51 * MIN).is_empty(), "the same cache");
    assert!(reminders.due(&[hour("a", START)], START + 59 * MIN).is_empty());
    // the user wrote again: a new request, a new hour
    let next = START + 62 * MIN;
    assert!(reminders.due(&[hour("a", next)], next + 20 * MIN).is_empty());
    assert_eq!(reminders.due(&[hour("a", next)], next + 50 * MIN).len(), 1);
}

#[test]
fn sessions_that_come_due_in_one_check_come_out_together() {
    let mut reminders = Reminders::default();
    let sessions = [hour("a", START), hour("b", START + 20_000), hour("c", START + 30 * MIN)];
    let due = reminders.due(&sessions, START + 51 * MIN);
    assert_eq!(due.iter().map(|w| w.session_id.as_str()).collect::<Vec<_>>(), ["a", "b"], "soonest first; c has 39 minutes left");
}

#[test]
fn a_session_first_seen_late_is_reminded_with_what_is_left() {
    // the app was asleep or just started: the cycle is already under 10 minutes
    let mut reminders = Reminders::default();
    let due = reminders.due(&[hour("a", START)], START + 56 * MIN);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].remaining_ms, 4 * MIN);
}

#[test]
fn nothing_is_due_for_what_is_busy_small_short_lived_expired_or_unknown() {
    let mut reminders = Reminders::default();
    let at = START + 52 * MIN;
    let sessions = [
        session("busy", LiveStatus::Busy, START, TTL_1H_MS, 152_000),
        session("small", LiveStatus::Idle, START, TTL_1H_MS, MIN_CONTEXT - 1),
        session("five", LiveStatus::Idle, START + 50 * MIN, TTL_5M_MS, 152_000),
        session("expired", LiveStatus::Idle, START - 20 * MIN, TTL_1H_MS, 152_000),
        LiveSession { cache: None, ..hour("cold", START) },
    ];
    assert!(reminders.due(&sessions, at).is_empty());
}

#[test]
fn waiting_and_unknown_sessions_count_like_idle_ones() {
    let mut reminders = Reminders::default();
    let sessions = [
        session("waiting", LiveStatus::Waiting, START, TTL_1H_MS, 152_000),
        session("unknown", LiveStatus::Unknown, START, TTL_1H_MS, 152_000),
    ];
    assert_eq!(reminders.due(&sessions, START + 52 * MIN).len(), 2);
}

#[test]
fn a_session_that_was_busy_at_the_time_is_reminded_once_it_is_not() {
    let mut reminders = Reminders::default();
    let busy = [session("a", LiveStatus::Busy, START, TTL_1H_MS, 152_000)];
    assert!(reminders.due(&busy, START + 52 * MIN).is_empty());
    assert_eq!(reminders.due(&[hour("a", START)], START + 53 * MIN).len(), 1);
}

#[test]
fn a_session_missing_from_one_check_is_not_reminded_again() {
    let mut reminders = Reminders::default();
    assert_eq!(reminders.due(&[hour("a", START)], START + 50 * MIN).len(), 1);
    // its pid file was being rewritten, say
    assert!(reminders.due(&[], START + 51 * MIN).is_empty());
    assert!(reminders.due(&[hour("a", START)], START + 52 * MIN).is_empty(), "the same cache");
}

#[test]
fn a_reminder_is_forgotten_once_its_cache_has_expired() {
    let mut reminders = Reminders::default();
    reminders.due(&[hour("a", START), hour("b", START + 5 * MIN)], START + 56 * MIN);
    assert_eq!(reminders.remembered(), 2);
    reminders.due(&[], START + 59 * MIN + 59_999);
    assert_eq!(reminders.remembered(), 2, "ended or not, the cache is still there");
    reminders.due(&[], START + 60 * MIN);
    assert_eq!(reminders.remembered(), 1);
    reminders.due(&[], START + 65 * MIN);
    assert_eq!(reminders.remembered(), 0);
}

#[test]
fn the_warm_list_is_soonest_first_and_marks_the_last_ten_minutes() {
    let sessions = [
        hour("late", START + 30 * MIN),
        session("five", LiveStatus::Waiting, START + 53 * MIN, TTL_5M_MS, 90_000),
        hour("soon", START),
        session("busy", LiveStatus::Busy, START, TTL_1H_MS, 152_000),
        session("small", LiveStatus::Idle, START, TTL_1H_MS, 10_000),
    ];
    let list = warm(&sessions, START + 55 * MIN);
    let rows: Vec<_> = list.iter().map(|w| (w.session_id.as_str(), w.remaining_ms / MIN, w.expiring)).collect();
    assert_eq!(rows, [("five", 3, false), ("soon", 5, true), ("late", 35, false)]);
    assert_eq!(list[0].status, LiveStatus::Waiting);
}

#[test]
fn the_remaining_time_is_exact_to_the_millisecond() {
    let list = warm(&[hour("a", START)], START + 59 * MIN + 30_250);
    assert_eq!(list[0].remaining_ms, 29_750);
    assert!(warm(&[hour("a", START)], START + 60 * MIN).is_empty(), "at the end it is gone");
}
