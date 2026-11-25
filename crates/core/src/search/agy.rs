//! Regex search of agy conversation logs (plan `2026-11-24-agy-integration`, P2
//! `conversation-search.md` §3; documented in `kb/docs/agy-session-data-format.md` §6.4).
//!
//! A log (`transcript_full.jsonl`) is searched in the texts of its cards, as the detail panel
//! reads them (`agy::conversation::search_pieces`): one match a piece (a prompt, a system
//! message, a thinking, a progress text or reply, a call's input, an output), in reading order,
//! with the role and label the cards' marks are scoped by. So a log's match count is the number of
//! pieces its cards mark for the same search, and its first match the first one they show; an agy
//! match has no address (`Match::at`), as a Claude transcript's has none. A call's input matches
//! when one of its fields does (the card marks them one by one); its snippet is the call's lines,
//! every matching one marked.
//!
//! The cards' rules need every line (a result is paired with the call it answers, an error
//! ends its card or not by what follows), so a log is read whole, from a memory map. A log
//! without the query in its bytes is skipped before any line is parsed (`Prefilter::for_agy`,
//! the whole-file check of the session search): agy writes its text as raw UTF-8 and escapes
//! only `"`, `\` and control characters, like Claude Code. A log with an escape the needles do not
//! allow for (`\uXXXX` of a printable character, `\/`), or with a prompt wrapper whose dropping
//! joins text the raw line keeps apart, is read whole without the check.
//!
//! A log that is not there (any more) or cannot be read has no match in a scan, as a Claude
//! transcript; `search_log` says why.

use std::fs::File;
use std::path::Path;

use regex::Regex;

use super::Highlighted;
use super::codex::labelled;
use super::prefilter::Prefilter;
use super::query::Query;
use super::regex::{MAX_FIELD_CHARS, Match, RegexOptions, Snippet, ToolLine, ToolLineKind, compile_query, highlight_all, make_snippet};
use crate::agy::conversation::{PieceText, search_pieces};
use crate::claude::parse::{Mapped, map_file};
use crate::model::Unreadable;

/// A log's matches: all of them counted, the first `keep` built, in reading order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LogMatches {
    pub count: usize,
    pub matches: Vec<Match>,
}

/// Every match of `query` in the log at `path`, in reading order; or why it cannot be read (as
/// the reader says it). Read whole, without the byte prefilter.
pub fn search_log(path: &Path, query: &str, opts: &RegexOptions) -> Result<LogMatches, Unreadable> {
    let re = compile_query(query, opts.case_sensitive).expect("escaped query always compiles");
    let bytes = map(path)?;
    Ok(matches_in(&bytes, &re, opts, usize::MAX))
}

/// What a scan (`regex::scan_targets`) reads agy's logs with: the query's byte prefilter, when it
/// has one.
pub(crate) struct LogScan {
    prefilter: Option<Prefilter>,
}

impl LogScan {
    /// The prefilter of `query` as a scan with `opts` compiles it (`compile_query`: a query that
    /// is not a valid regex is literal text); none for a query that can match empty text, or that
    /// is too large for the session search's TERMs.
    pub(crate) fn new(query: &str, opts: &RegexOptions) -> LogScan {
        let prefilter = Query::parse(&[query.to_string()], true, false).ok().map(|q| Prefilter::for_agy(&q, opts.roles.tool));
        LogScan { prefilter }
    }

    /// The first `keep` matches of the log at `path` and their count.
    pub(crate) fn scan(&self, path: &Path, re: &Regex, opts: &RegexOptions, keep: usize) -> LogMatches {
        let Ok(bytes) = map(path) else { return LogMatches::default() };
        if let Some(prefilter) = &self.prefilter
            && !prefilter.file_may_match(&bytes)
            && !unusual_escape(&bytes)
            && !joining_wrapper(&bytes)
        {
            return LogMatches::default();
        }
        matches_in(&bytes, re, opts, keep)
    }
}

/// A prompt wrapper block (`<ADDITIONAL_METADATA>`, `<USER_SETTINGS_CHANGE>`) whose dropping
/// (`agy::transcript::user_request`) joins two characters a needle is not cut at: text on the
/// card (`foo<…>…</…>bar` shows `foobar`) that the raw bytes do not hold. One side of the block
/// being the string's start or end, or an escaped character, is enough to keep them apart. Every
/// block of the frozen copy has one (81 blocks, agy-p2-search).
fn joining_wrapper(bytes: &[u8]) -> bool {
    use memchr::memmem;
    for (open, close) in [(&b"<ADDITIONAL_METADATA>"[..], &b"</ADDITIONAL_METADATA>"[..]), (b"<USER_SETTINGS_CHANGE>", b"</USER_SETTINGS_CHANGE>")] {
        let mut at = 0;
        while let Some(found) = memmem::find(&bytes[at..], open) {
            let start = at + found;
            // a block that does not close is kept
            let Some(len) = memmem::find(&bytes[start..], close) else { break };
            let after = start + len + close.len();
            let left_cut = start > 0 && (bytes[start - 1] == b'"' || ends_escape(bytes, start - 1));
            let right_cut = matches!(bytes.get(after), Some(b'"' | b'\\'));
            if !left_cut && !right_cut {
                return true;
            }
            at = after;
        }
    }
    false
}

/// `bytes[i]` ends an escape sequence (`\n`, `\"`, …): an odd run of backslashes before it.
fn ends_escape(bytes: &[u8], i: usize) -> bool {
    bytes[..i].iter().rev().take_while(|b| **b == b'\\').count() % 2 == 1
}

/// The log's bytes, mapped (agy only appends to it).
fn map(path: &Path) -> Result<Mapped, Unreadable> {
    let unreadable = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::NotFound => Unreadable::Gone,
        _ => Unreadable::Unavailable(e.to_string()),
    };
    let file = File::open(path).map_err(unreadable)?;
    let len = file.metadata().map_err(unreadable)?.len();
    map_file(&file, len).map_err(|e| Unreadable::Unavailable(format!("{e:#}")))
}

/// The bytes have an escape the prefilter's needles do not allow for: `\uXXXX` of anything but a
/// control character, or `\/` (a backslash escaped as `\\` is none).
fn unusual_escape(bytes: &[u8]) -> bool {
    let mut at = 0;
    while let Some(found) = memchr::memchr(b'\\', &bytes[at..]) {
        let start = at + found;
        let end = bytes[start..].iter().position(|b| *b != b'\\').map_or(bytes.len(), |n| start + n);
        if (end - start) % 2 == 1 {
            match bytes.get(end) {
                Some(b'/') => return true,
                // `\u0000`–`\u001f`: control characters, at which a needle is cut
                Some(b'u') if !matches!(bytes.get(end + 1..end + 4), Some([b'0', b'0', b'0' | b'1'])) => return true,
                _ => {}
            }
        }
        at = end;
    }
    false
}

/// One match a piece `opts` lets through, the first `keep` built.
fn matches_in(bytes: &[u8], re: &Regex, opts: &RegexOptions, keep: usize) -> LogMatches {
    let mut out = LogMatches::default();
    search_pieces(bytes, &mut |piece| {
        if !opts.roles.contains(piece.role) || !labelled(&piece.label, &opts.labels) {
            return;
        }
        let snippet = match piece.text {
            PieceText::Text(text) => {
                let Some(m) = re.find(text) else { return };
                out.count += 1;
                if out.matches.len() >= keep {
                    return;
                }
                Snippet::Text(make_snippet(text, m.range(), opts.context))
            }
            PieceText::Input(fields) => {
                // a field the card marks: not empty, with a match
                if !fields.iter().any(|(_, value)| !value.is_empty() && re.is_match(value)) {
                    return;
                }
                out.count += 1;
                if out.matches.len() >= keep {
                    return;
                }
                Snippet::ToolUse(input_lines(fields, re, opts.context))
            }
        };
        out.matches.push(Match { role: piece.role, timestamp_ms: piece.ts, detail: piece.label.into_owned(), snippet, at: None });
    });
    out
}

/// A call's lines as `render_tool_use` shows a Claude call's: its summary and command whole,
/// every match marked; another argument whole when short, else cut around its match (or at
/// `MAX_FIELD_CHARS` without one). Commands are shown as agy wrote them (no `shfmt`).
fn input_lines(fields: &[(ToolLineKind, String)], re: &Regex, ctx: usize) -> Vec<ToolLine> {
    fields
        .iter()
        .map(|(kind, value)| {
            let whole = matches!(kind, ToolLineKind::Description | ToolLineKind::Command) || value.chars().count() <= MAX_FIELD_CHARS;
            let text = if whole {
                highlight_all(value, re)
            } else if let Some(m) = re.find(value) {
                make_snippet(value, m.range(), ctx)
            } else {
                let mut cut: String = value.chars().take(MAX_FIELD_CHARS).collect::<String>().replace('\n', "⏎");
                cut.push('…');
                Highlighted::plain(cut)
            };
            ToolLine { kind: kind.clone(), text }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_escapes_the_needles_do_not_allow_for_are_unusual() {
        // `B` stands for a backslash (written out so that no editor turns an escape into its
        // character)
        let raw = |s: &str| s.replace('B', "\\").into_bytes();
        for usual in ["a B\"bB\" BB Bn Bt Bu0001 Bu001f BBu4e2d BB/", "", "B", "BB"] {
            assert!(!unusual_escape(&raw(usual)), "{usual}");
        }
        for unusual in ["Bu4e2d", "Bu003c", "aB/b", "BBBu0020", "Bu00e9", "Bu", "Bu00"] {
            assert!(unusual_escape(&raw(unusual)), "{unusual}");
        }
    }

    /// A wrapper's neighbours as the raw line holds them: kept apart by a quote or an escape on
    /// one side, joined otherwise.
    #[test]
    fn only_a_wrapper_between_two_plain_characters_joins_them() {
        let raw = |s: &str| s.replace('B', "\\").into_bytes();
        let block = "<ADDITIONAL_METADATA>m</ADDITIONAL_METADATA>";
        for apart in [
            format!("\"x{block}\""),
            format!("\"xBn{block}y\""),
            format!("\"x{block}Bny\""),
            format!("\"xB\"{block}y\""),
            format!("\"x<ADDITIONAL_METADATA>m y\""),
            String::new(),
        ] {
            assert!(!joining_wrapper(&raw(&apart)), "{apart}");
        }
        for joined in [
            format!("\"x{block}y\""),
            format!("\"x {block}y\""),
            format!("\"xBBn{block}y\""),
            "\"a<USER_SETTINGS_CHANGE>s</USER_SETTINGS_CHANGE>b\"".to_string(),
            format!("\"x{block}Bn {block}{block}y\""),
        ] {
            assert!(joining_wrapper(&raw(&joined)), "{joined}");
        }
    }

    #[test]
    fn a_long_argument_is_cut_around_its_match_and_a_command_is_whole() {
        let long = format!("{}needle{}", "a".repeat(400), "b".repeat(400));
        let fields = [(ToolLineKind::Command, format!("echo {long}")), (ToolLineKind::Field("Content".into()), long.clone()), (ToolLineKind::Field("Other".into()), "c".repeat(400))];
        let lines = input_lines(&fields, &Regex::new("needle").unwrap(), 10);
        assert_eq!(lines[0].text.text, fields[0].1);
        assert!(lines[1].text.text.starts_with('…') && lines[1].text.ranges.len() == 1 && lines[1].text.text.chars().count() < 40);
        assert_eq!((lines[2].text.text.chars().count(), lines[2].text.ranges.len()), (MAX_FIELD_CHARS + 1, 0));
    }
}
