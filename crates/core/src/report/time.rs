//! The week's times: ISO weeks, the 04:00 usage-day bounds, the comparison with the previous
//! week, active time and concurrency. Everything takes the time zone and "now" from the caller.

use std::collections::{BTreeMap, HashSet};
use std::hash::Hash;

use chrono::{Datelike, Duration, NaiveDate, TimeZone, Weekday};

use crate::usage::{Span, day_start_ms, usage_day};

const MINUTE: i64 = 60_000;
/// Calls no further apart than this are one stretch of activity.
const ACTIVE_GAP_MS: i64 = 5 * MINUTE;
/// Added to each stretch for what followed its last call.
const ACTIVE_TAIL_MS: i64 = 30_000;
/// The concurrency buckets.
const BUCKET_MS: i64 = 5 * MINUTE;

/// The Monday of `2026-W49` (a lower-case `w` is accepted); `None` for anything else, a week the
/// year does not have included.
pub fn parse_iso_week(text: &str) -> Option<NaiveDate> {
    let bytes = text.as_bytes();
    if bytes.len() != 8 || bytes[4] != b'-' || !matches!(bytes[5], b'W' | b'w') {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u32> {
        let part = &bytes[range];
        part.iter().all(u8::is_ascii_digit).then(|| part.iter().fold(0, |n, b| n * 10 + u32::from(b - b'0')))
    };
    let (year, week) = (digits(0..4)?, digits(6..8)?);
    NaiveDate::from_isoywd_opt(year as i32, week, Weekday::Mon)
}

/// The Monday of the ISO week that holds `date`.
pub fn monday_of(date: NaiveDate) -> NaiveDate {
    date - Duration::days(i64::from(date.weekday().num_days_from_monday()))
}

/// `2026-W49` of the week that holds `date`.
pub fn iso_week_label(date: NaiveDate) -> String {
    let week = date.iso_week();
    format!("{:04}-W{:02}", week.year(), week.week())
}

/// Monday 04:00 to the next Monday 04:00, local.
pub fn week_span<T: TimeZone>(monday: NaiveDate, tz: &T) -> Span {
    Span { from_ms: day_start_ms(monday, tz), until_ms: day_start_ms(monday + Duration::days(7), tz) }
}

/// What of the week has happened by `now_ms`: empty for a week not begun, the whole week once
/// it is over.
pub fn elapsed_span(week: Span, now_ms: i64) -> Span {
    Span { from_ms: week.from_ms, until_ms: now_ms.clamp(week.from_ms, week.until_ms) }
}

/// The previous week over the same elapsed time, and the whole of it. A week that is over is
/// compared with the whole previous week (whatever a DST change did to its length).
pub fn previous_spans<T: TimeZone>(monday: NaiveDate, now_ms: i64, tz: &T) -> (Span, Span) {
    let week = week_span(monday, tz);
    let full = week_span(monday - Duration::days(7), tz);
    let elapsed = elapsed_span(week, now_ms);
    let same_until = match now_ms >= week.until_ms {
        true => full.until_ms,
        false => (full.from_ms + (elapsed.until_ms - elapsed.from_ms)).min(full.until_ms),
    };
    (Span { from_ms: full.from_ms, until_ms: same_until }, full)
}

/// The days the daily trend lists: Monday to Friday, extended to the weekend day last used.
pub fn trend_days(monday: NaiveDate, last_used: Option<NaiveDate>) -> Vec<NaiveDate> {
    let friday = monday + Duration::days(4);
    let sunday = monday + Duration::days(6);
    let end = last_used.unwrap_or(friday).clamp(friday, sunday);
    (0..=(end - monday).num_days()).map(|n| monday + Duration::days(n)).collect()
}

/// The last day the report covers: today's usage day while the week is in progress, else the
/// trend's last day.
pub fn period_end<T: TimeZone>(monday: NaiveDate, now_ms: i64, last_used: Option<NaiveDate>, tz: &T) -> NaiveDate {
    let week = week_span(monday, tz);
    if now_ms < week.until_ms {
        let today = usage_day(now_ms.max(week.from_ms), tz);
        return today.clamp(monday, monday + Duration::days(6));
    }
    *trend_days(monday, last_used).last().expect("at least Friday")
}

/// Active time of responses at `timestamps` (any order): stretches with gaps of 5 minutes or
/// less, each lasting from its first call to its last plus 30 seconds.
pub fn active_ms(timestamps: &[i64]) -> i64 {
    let mut sorted = timestamps.to_vec();
    sorted.sort_unstable();
    let Some(&first) = sorted.first() else { return 0 };
    let (mut total, mut start, mut last) = (0, first, first);
    for &ts in &sorted[1..] {
        if ts - last > ACTIVE_GAP_MS {
            total += last - start + ACTIVE_TAIL_MS;
            start = ts;
        }
        last = ts;
    }
    total + last - start + ACTIVE_TAIL_MS
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Concurrency {
    pub peak: u32,
    /// Start of the earliest bucket with `peak` sessions.
    pub peak_at_ms: Option<i64>,
    /// Buckets with any call.
    pub active_buckets: u64,
    /// Buckets with two or more sessions.
    pub multi_buckets: u64,
}

impl Concurrency {
    pub fn multi_pct(&self) -> Option<f64> {
        (self.active_buckets > 0).then(|| self.multi_buckets as f64 / self.active_buckets as f64 * 100.0)
    }
}

/// How many sessions had a call in each 5-minute bucket of `calls` (`(ts, session)`).
pub fn concurrency<S: Eq + Hash + Clone>(calls: impl IntoIterator<Item = (i64, S)>) -> Concurrency {
    let mut buckets = BTreeMap::<i64, HashSet<S>>::new();
    for (ts, session) in calls {
        buckets.entry(ts.div_euclid(BUCKET_MS)).or_default().insert(session);
    }
    let mut out = Concurrency { active_buckets: buckets.len() as u64, ..Default::default() };
    for (bucket, sessions) in buckets {
        let n = sessions.len() as u32;
        out.multi_buckets += u64::from(n >= 2);
        if n > out.peak {
            out.peak = n;
            out.peak_at_ms = Some(bucket * BUCKET_MS);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;
    use crate::report::testing::Rng;

    fn tz() -> FixedOffset {
        FixedOffset::east_opt(8 * 3600).unwrap()
    }

    fn at(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        tz().with_ymd_and_hms(y, m, d, h, min, 0).unwrap().timestamp_millis()
    }

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn iso_weeks_parse_to_their_monday_across_years() {
        assert_eq!(parse_iso_week("2026-W49"), Some(date(2026, 11, 30)));
        assert_eq!(parse_iso_week("2026-w49"), Some(date(2026, 11, 30)));
        // W01 starts in the previous calendar year; 2026 has a W53
        assert_eq!(parse_iso_week("2026-W01"), Some(date(2025, 12, 29)));
        assert_eq!(parse_iso_week("2026-W53"), Some(date(2026, 12, 28)));
        assert_eq!(parse_iso_week("2027-W53"), None);
        for bad in ["", "2026-W0", "2026-W00", "2026-W54", "2026W49", "26-W49", "2026-W4a", "2026-W49 ", "+026-W49", "2026-W490"] {
            assert_eq!(parse_iso_week(bad), None, "{bad}");
        }
        assert_eq!(iso_week_label(date(2026, 12, 31)), "2026-W53");
        assert_eq!(iso_week_label(date(2027, 1, 1)), "2026-W53");
        assert_eq!(iso_week_label(date(2024, 12, 30)), "2025-W01");
        assert_eq!(monday_of(date(2026, 12, 6)), date(2026, 11, 30));
    }

    #[test]
    fn labels_and_parsing_round_trip_for_any_date() {
        let mut rng = Rng::new(0x5eed_1);
        for _ in 0..4000 {
            let day = date(1990, 1, 1) + Duration::days(rng.below(30_000) as i64);
            assert_eq!(parse_iso_week(&iso_week_label(day)), Some(monday_of(day)), "{day}");
        }
        // any text parses or not, never panics, and what parses labels back to itself
        let alphabet = ['0', '2', '5', '9', '-', 'W', 'w', ' ', '+', 'é', '周'];
        for _ in 0..20_000 {
            let text: String = (0..rng.below(11)).map(|_| alphabet[rng.below(alphabet.len() as u64) as usize]).collect();
            if let Some(monday) = parse_iso_week(&text) {
                assert_eq!(iso_week_label(monday), text.to_uppercase());
            }
        }
    }

    #[test]
    fn the_week_starts_and_ends_at_four_in_the_morning() {
        let week = week_span(date(2026, 11, 30), &tz());
        assert_eq!(week.from_ms, at(2026, 11, 30, 4, 0));
        assert_eq!(week.until_ms, at(2026, 12, 7, 4, 0));
        // 03:59 of Monday belongs to the week before
        assert!(at(2026, 11, 30, 3, 59) < week.from_ms);
        assert_eq!(usage_day(at(2026, 11, 30, 3, 59), &tz()), date(2026, 11, 29));
        assert_eq!(usage_day(at(2026, 11, 30, 4, 0), &tz()), date(2026, 11, 30));
    }

    #[test]
    fn a_week_in_progress_is_compared_with_the_same_elapsed_time_of_the_previous_one() {
        // Friday 17:00
        let now = at(2026, 12, 4, 17, 0);
        let (same, full) = previous_spans(date(2026, 11, 30), now, &tz());
        assert_eq!(same, Span { from_ms: at(2026, 11, 23, 4, 0), until_ms: at(2026, 11, 27, 17, 0) });
        assert_eq!(full, Span { from_ms: at(2026, 11, 23, 4, 0), until_ms: at(2026, 11, 30, 4, 0) });
        // over: the whole previous week
        let (same, full) = previous_spans(date(2026, 11, 30), at(2026, 12, 20, 12, 0), &tz());
        assert_eq!(same, full);
        // not begun: nothing elapsed
        let (same, _) = previous_spans(date(2026, 11, 30), at(2026, 11, 1, 0, 0), &tz());
        assert_eq!(same.from_ms, same.until_ms);
    }

    #[test]
    fn a_dst_week_that_is_over_compares_the_whole_previous_week() {
        let tz = chrono_tz::America::New_York;
        // the week of 2026-11-02 follows the one with the fall-back (Nov 1)
        let monday = date(2026, 11, 2);
        let now = week_span(monday, &tz).until_ms + 1;
        let (same, full) = previous_spans(monday, now, &tz);
        assert_eq!(same, full);
        assert_eq!(full.until_ms - full.from_ms, 169 * 3_600_000);
    }

    #[test]
    fn the_trend_runs_to_friday_or_the_last_weekend_day_used() {
        let monday = date(2026, 11, 30);
        let last = |d: Option<NaiveDate>| *trend_days(monday, d).last().unwrap();
        assert_eq!(trend_days(monday, None).len(), 5);
        assert_eq!(last(Some(date(2026, 12, 1))), date(2026, 12, 4));
        assert_eq!(last(Some(date(2026, 12, 5))), date(2026, 12, 5));
        assert_eq!(last(Some(date(2026, 12, 6))), date(2026, 12, 6));
        assert_eq!(period_end(monday, at(2026, 12, 2, 10, 0), None, &tz()), date(2026, 12, 2));
        // 03:00 of Saturday is still Friday's usage day
        assert_eq!(period_end(monday, at(2026, 12, 5, 3, 0), None, &tz()), date(2026, 12, 4));
        assert_eq!(period_end(monday, at(2026, 12, 20, 0, 0), None, &tz()), date(2026, 12, 4));
        assert_eq!(period_end(monday, at(2026, 12, 20, 0, 0), Some(date(2026, 12, 6)), &tz()), date(2026, 12, 6));
    }

    #[test]
    fn calls_five_minutes_apart_join_into_one_stretch_with_a_tail() {
        assert_eq!(active_ms(&[]), 0);
        assert_eq!(active_ms(&[1_000]), 30_000);
        // exactly five minutes joins, a millisecond more splits
        assert_eq!(active_ms(&[0, 300_000]), 300_000 + 30_000);
        assert_eq!(active_ms(&[0, 300_001]), 60_000);
        // two stretches, given out of order
        assert_eq!(active_ms(&[900_000, 0, 60_000]), (60_000 + 30_000) + 30_000);
    }

    #[test]
    fn active_time_is_bounded_whatever_the_order() {
        let mut rng = Rng::new(0x5eed_2);
        for _ in 0..500 {
            let mut ts: Vec<i64> = (0..1 + rng.below(40)).map(|_| rng.below(3_600_000) as i64).collect();
            let total = active_ms(&ts);
            let (min, max) = (*ts.iter().min().unwrap(), *ts.iter().max().unwrap());
            assert!(total >= ACTIVE_TAIL_MS);
            assert!(total <= max - min + ACTIVE_TAIL_MS * ts.len() as i64);
            ts.reverse();
            assert_eq!(active_ms(&ts), total);
        }
    }

    #[test]
    fn concurrency_counts_distinct_sessions_per_five_minute_bucket() {
        let m = 60_000;
        // bucket 0: a, b (a twice); bucket 1: a; bucket 2: a, b, c; bucket 3: c, b, a (tie)
        let calls = vec![
            (m, "a"), (2 * m, "a"), (3 * m, "b"),
            (6 * m, "a"),
            (10 * m, "a"), (11 * m, "b"), (12 * m, "c"),
            (15 * m, "c"), (16 * m, "b"), (17 * m, "a"),
        ];
        let c = concurrency(calls);
        assert_eq!(c.peak, 3);
        assert_eq!(c.peak_at_ms, Some(10 * m));
        assert_eq!((c.active_buckets, c.multi_buckets), (4, 3));
        assert_eq!(c.multi_pct(), Some(75.0));
        assert_eq!(concurrency(Vec::<(i64, u8)>::new()).multi_pct(), None);
    }
}
