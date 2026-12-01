//! What to tell the user about the sessions that are running: which caches are still warm, and
//! when one is about to go cold. Pure functions of the sessions and the time; the app holds the
//! state (`Reminders`) and does the telling.

use std::collections::HashMap;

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
