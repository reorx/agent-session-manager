//! What to tell the user about the sessions that are running: which caches are still warm, when
//! one is about to go cold, and when something already told is out of date. Pure functions of the
//! sessions and the time; the app holds the state (`Reminders`, `Posted`) and does the telling.

use std::collections::{BTreeMap, HashMap};

use super::procs::LiveStatus;
use super::tail::TTL_1H_MS;
use super::LiveSession;

/// A smaller context is cheap to write again: not worth a reminder.
pub const MIN_CONTEXT: u64 = 50_000;
/// How long before the end of an hour-long cache the user is reminded.
pub const REMIND_BEFORE_MS: i64 = 10 * 60_000;

/// A running session whose cache is still warm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warm {
    pub session_id: String,
    pub pid: u32,
    pub cwd: String,
    pub name: Option<String>,
    /// `Idle`, `Waiting` or `Unknown`: a busy session keeps its cache warm and is not listed.
    pub status: LiveStatus,
    pub request_ms: i64,
    pub ttl_ms: i64,
    pub expires_ms: i64,
    pub context: u64,
    pub remaining_ms: i64,
    /// An hour-long cache in its last ten minutes: the ones worth a reminder. A five-minute
    /// cache is always in its last ten minutes, and never counts.
    pub expiring: bool,
}

/// The sessions whose cache a message now would read: not busy, a context of at least
/// `MIN_CONTEXT`, not past `expires_ms`. Soonest to expire first.
pub fn warm(sessions: &[LiveSession], now_ms: i64) -> Vec<Warm> {
    let mut list: Vec<Warm> = sessions
        .iter()
        .filter(|s| s.status != LiveStatus::Busy)
        .filter_map(|s| {
            let cache = s.cache.as_ref()?;
            let remaining_ms = cache.expires_ms - now_ms;
            (cache.context >= MIN_CONTEXT && remaining_ms > 0).then(|| Warm {
                session_id: s.session_id.clone(),
                pid: s.pid,
                cwd: s.cwd.clone(),
                name: s.name.clone(),
                status: s.status,
                request_ms: cache.request_ms,
                ttl_ms: cache.ttl_ms,
                expires_ms: cache.expires_ms,
                context: cache.context,
                remaining_ms,
                expiring: cache.ttl_ms == TTL_1H_MS && remaining_ms <= REMIND_BEFORE_MS,
            })
        })
        .collect();
    list.sort_by(|a, b| a.remaining_ms.cmp(&b.remaining_ms).then_with(|| a.session_id.cmp(&b.session_id)));
    list
}

/// Which request each session was reminded about: a session is reminded once per cache, and a
/// new request starts a new cache. Lives in memory only.
#[derive(Debug, Default)]
pub struct Reminders {
    notified: HashMap<String, Reminded>,
}

/// The cache a session was reminded about.
#[derive(Debug)]
struct Reminded {
    request_ms: i64,
    expires_ms: i64,
}

impl Reminders {
    /// The warm sessions to remind the user about now (`expiring`, and not yet reminded for
    /// this cache), marked as reminded. A reminder is remembered until its cache expires, whether
    /// or not the session shows: one missing from a single check (its pid file half written) must
    /// not be reminded a second time.
    pub fn due(&mut self, sessions: &[LiveSession], now_ms: i64) -> Vec<Warm> {
        self.notified.retain(|_, reminded| now_ms < reminded.expires_ms);
        let due: Vec<Warm> = warm(sessions, now_ms)
            .into_iter()
            .filter(|w| w.expiring && self.notified.get(&w.session_id).is_none_or(|r| r.request_ms != w.request_ms))
            .collect();
        for w in &due {
            self.notified.insert(w.session_id.clone(), Reminded { request_ms: w.request_ms, expires_ms: w.expires_ms });
        }
        due
    }

    /// How many sessions' reminders are still held.
    pub fn remembered(&self) -> usize {
        self.notified.len()
    }
}

/// One cache a reminder told the user about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    pub session_id: String,
    /// The request that cache was from.
    pub request_ms: i64,
    /// `None` only for a reminder of an earlier version, which did not write it down.
    pub expires_ms: Option<i64>,
}

/// Why a reminder is out of date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outdated {
    /// There is no cache left.
    Expired,
    /// The session made another request since, and the cache that one left is still warm.
    Renewed,
}

impl Told {
    pub fn of(w: &Warm) -> Told {
        Told { session_id: w.session_id.clone(), request_ms: w.request_ms, expires_ms: Some(w.expires_ms) }
    }

    /// The one rule of what is out of date. A session that does not show, or shows no cache (its
    /// process ended, its pid file was half written, it was just compacted), says nothing: a
    /// resumed session still reads the cache until it expires.
    pub fn outdated(&self, sessions: &[LiveSession], now_ms: i64) -> Option<Outdated> {
        match sessions.iter().find(|s| s.session_id == self.session_id).and_then(|s| s.cache.as_ref()) {
            Some(cache) if cache.request_ms != self.request_ms => Some(if now_ms < cache.expires_ms { Outdated::Renewed } else { Outdated::Expired }),
            _ => self.expires_ms.is_some_and(|expires| now_ms >= expires).then_some(Outdated::Expired),
        }
    }

    /// A missing `expires_ms` filled in from the session, when its cache is still the one of the
    /// same request.
    pub fn completed(mut self, sessions: &[LiveSession]) -> Told {
        if self.expires_ms.is_none() {
            let cache = sessions.iter().find(|s| s.session_id == self.session_id).and_then(|s| s.cache.as_ref());
            self.expires_ms = cache.filter(|c| c.request_ms == self.request_ms).map(|c| c.expires_ms);
        }
        self
    }
}

/// The reminders that may still be on screen, by their notification's tag, each with the caches
/// it told about that are not out of date yet. Lives in memory only.
#[derive(Debug, Default)]
pub struct Posted {
    by_tag: BTreeMap<String, Vec<Told>>,
}

impl Posted {
    pub fn add(&mut self, tag: String, told: Vec<Told>) {
        self.by_tag.insert(tag, told);
    }

    pub fn holds(&self, tag: &str) -> bool {
        self.by_tag.contains_key(tag)
    }

    /// The tags to withdraw, forgotten here: those whose caches have all been found out of date.
    /// A cache once found so is struck off, so a combined reminder does not depend on every
    /// session still showing at the same check.
    pub fn take_outdated(&mut self, sessions: &[LiveSession], now_ms: i64) -> Vec<String> {
        let mut gone = Vec::new();
        self.by_tag.retain(|tag, told| {
            told.retain(|t| t.outdated(sessions, now_ms).is_none());
            if told.is_empty() {
                gone.push(tag.clone());
            }
            !told.is_empty()
        });
        gone
    }
}
