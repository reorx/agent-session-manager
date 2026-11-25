//! Searching agy conversations (plan `2026-11-24-agy-integration`, P2 `conversation-search.md`
//! §3, R2): the regex scan of their logs (`search::agy`, `ScanTarget::Agy`) and the index's text
//! search over their rows (`search::fts`). Both find, in each log, the pieces the detail panel's
//! cards mark for the same search (`agy::conversation::read_conversation_scoped`), in the cards'
//! order, and nothing of agy's wrappers. Fixture: `fixtures/agy_conv/`
//! (`gen_fixtures.py::agy_conv_main`).

mod common;

use std::path::{Path, PathBuf};

use agent_session_core::agy::AgyDir;
use agent_session_core::agy::conversation::{SYSTEM_STEP, hit_places, read_conversation, read_conversation_scoped};
use agent_session_core::claude::discover::TranscriptFile;
use agent_session_core::claude::paths::ClaudeDir;
use agent_session_core::index::{Db, Indexer, ListFilter};
use agent_session_core::model::{ConvItem, Conversation, HitPlace, Part, Provider, Reader, SessionId, SessionSummary, StepKind, Unreadable};
use agent_session_core::search::agy::{LogMatches, search_log};
use agent_session_core::search::fts::{self, FtsQuery, FtsRoles};
use agent_session_core::search::regex::{FileMatches, Match, MatchRole, RegexOptions, RoleSet, ScanTarget, Snippet, ToolLineKind, scan_targets};
use agent_session_core::search::{Highlighted, Matcher};
use common::{S1, agy_copy, sandbox};

fn aid(n: u32) -> String {
    format!("a100{n:04x}-a999-4000-8000-{n:012x}")
}

fn c_rich() -> String { aid(0x31) }
fn c_sub() -> String { aid(0x32) }
fn c_empty() -> String { aid(0x34) }
fn c_hist() -> String { aid(0x36) }
fn c_nolog() -> String { aid(0x37) }
fn c_cjk() -> String { aid(0x38) }
fn c_retry() -> String { aid(0x39) }

/// What agy wraps prompts and system messages in, and what is inside its metadata blocks.
const WRAPPED: &str = r"USER_REQUEST|ADDITIONAL_METADATA|USER_SETTINGS_CHANGE|SYSTEM_MESSAGE|The following is a|local time|<SKILL>|name: testing|changed the model";

/// An index of the `agy_conv` root alone (no Claude session, no Codex home).
struct Conv {
    tmp: tempfile::TempDir,
    agy: AgyDir,
}

impl Conv {
    fn new() -> Conv {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("claude/projects")).unwrap();
        let agy = agy_copy("agy_conv", &tmp.path().join("agy"));
        Conv { tmp, agy }
    }

    fn indexed(&self) -> Db {
        let mut db = Db::open(&self.tmp.path().join("index.sqlite")).unwrap();
        Indexer::new(ClaudeDir::new(self.tmp.path().join("claude")), None).with_agy(self.agy.clone()).scan(&mut db, &mut |_| {}).unwrap();
        db
    }

    fn log(&self, id: &str) -> PathBuf {
        self.agy.root().join("brain").join(id).join(".system_generated/logs/transcript_full.jsonl")
    }

    /// Every log of the fixture.
    fn logs(&self) -> Vec<PathBuf> {
        let mut logs: Vec<PathBuf> = std::fs::read_dir(self.agy.root().join("brain"))
            .unwrap()
            .map(|e| e.unwrap().path().join(".system_generated/logs/transcript_full.jsonl"))
            .filter(|p| p.exists())
            .collect();
        logs.sort();
        logs
    }
}

fn opts(user: bool, assistant: bool, tool: bool) -> RegexOptions {
    RegexOptions { roles: RoleSet { user, assistant, tool }, limit: usize::MAX, ..Default::default() }
}

fn everything() -> RegexOptions {
    opts(true, true, true)
}

fn labelled(labels: &[&str], o: RegexOptions) -> RegexOptions {
    RegexOptions { labels: labels.iter().map(|l| l.to_string()).collect(), ..o }
}

fn found(path: &Path, query: &str, o: &RegexOptions) -> LogMatches {
    search_log(path, query, o).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The highlighted text of a match: its first marked range (the first marked line of a call).
fn hit_text(m: &Match) -> String {
    let first = |h: &Highlighted| h.ranges.first().map(|r| h.text[r.clone()].to_string());
    match &m.snippet {
        Snippet::Text(h) => first(h),
        Snippet::ToolUse(lines) => lines.iter().find_map(|l| first(&l.text)),
    }
    .unwrap_or_default()
}

/// A piece the cards marked: (role, label, its first marked text), in reading order.
type Piece = (MatchRole, String, String);

/// What the detail panel's cards mark for a regex search with `o`: the conversation read with the
/// search's matcher, marks kept only on text `o` accepts (as the app's `CodexScope::Regex`), then
/// every marked piece in reading order. A card's prompt, each step's text or thinking, a call's
/// input (any field marked) and its output, the reply; whose each is follows the cards (a system
/// message's step is the user's, other records' output the tools').
fn card_pieces(path: &Path, query: &str, o: &RegexOptions) -> Vec<Piece> {
    pieces_of(&card_reading(path, query, o))
}

/// The conversation as the detail panel reads it for a regex search with `o`.
fn card_reading(path: &Path, query: &str, o: &RegexOptions) -> Conversation {
    let matcher = Matcher::regex(query, o.case_sensitive);
    let accepts = |role: MatchRole, label: &str, _text: &str| {
        o.roles.contains(role) && (o.labels.is_empty() || o.labels.iter().any(|l| label.to_lowercase().contains(&l.to_lowercase())))
    };
    read_conversation_scoped(path, &matcher, &accepts).unwrap()
}

fn pieces_of(conv: &Conversation) -> Vec<Piece> {
    let mark = |text: &str, hits: &[std::ops::Range<usize>]| hits.first().map(|r| text[r.clone()].to_string());
    let mut out = Vec::new();
    for item in &conv.items {
        let ConvItem::Turn(t) = item else { panic!("agy has no compaction") };
        if let Some(m) = mark(&t.prompt.text, &t.prompt.hits) {
            out.push((MatchRole::User, String::new(), m));
        }
        for step in &t.steps {
            match &step.kind {
                StepKind::Text(text) => out.extend(mark(&text.text, &text.hits).map(|m| (MatchRole::Assistant, String::new(), m))),
                StepKind::Thinking(text) => out.extend(mark(&text.text, &text.hits).map(|m| (MatchRole::Assistant, "thinking".to_string(), m))),
                StepKind::Tool(call) => {
                    if let Some(m) = call.input.iter().find_map(|l| mark(&l.text.text, &l.text.ranges)) {
                        out.push((MatchRole::Tool, format!("tool_use:{}", call.name), m));
                    }
                    if let Some(r) = &call.result
                        && let Some(m) = mark(&r.output.text, &r.output.hits)
                    {
                        out.push(match call.name.as_str() {
                            SYSTEM_STEP => (MatchRole::User, String::new(), m),
                            _ => (MatchRole::Tool, "tool_result".to_string(), m),
                        });
                    }
                }
            }
        }
        if let Some(reply) = &t.reply
            && let Some(m) = mark(&reply.text.text, &reply.text.hits)
        {
            out.push((MatchRole::Assistant, String::new(), m));
        }
    }
    out
}

fn scan_pieces(found: &LogMatches) -> Vec<Piece> {
    found.matches.iter().map(|m| (m.role, m.detail.clone(), hit_text(m))).collect()
}

/// Queries of every kind of text in the fixture's logs: prompts, system messages, thinking,
/// progress and replies, call inputs (summary, command, other and nested fields), results
/// (failed, background, media lines, orphans), errors and records of an unknown type.
const QUERIES: &[&str] = &[
    "parser", "Parser", "PARSER", "cargo", "解析器", "嵌套数组", "Tool is running", "image/png", r"step_\d+_media", "API error", "Reminder",
    r"fn parse\(\)", r"exit status \d+", "Paris", "src", "rg", "Fixed", "background", "quota", "Checkpoint", "orphan", "half", "Ship",
    "target not found", "Subagent|subagent", "release", "true", "500", r"\.rs", "e", "pong", "EOF",
];

/// R2, regex mode: in every log, for every query under every scope, label filter and case, a scan
/// counts the pieces the cards mark, one each, in the cards' order, each highlighting what the
/// card's first mark in that piece is.
#[test]
fn a_scan_finds_the_pieces_the_cards_mark_in_their_order() {
    let c = Conv::new();
    let mut checked = 0;
    let mut matched = 0;
    for path in c.logs() {
        for query in QUERIES {
            for (user, assistant, tool) in [(true, false, false), (false, true, false), (false, false, true), (true, true, false), (true, true, true)] {
                for labels in [&[][..], &["thinking"], &["tool_use"], &["tool_use:run_command"], &["tool_result"]] {
                    for case_sensitive in [false, true] {
                        let o = RegexOptions { case_sensitive, ..labelled(labels, opts(user, assistant, tool)) };
                        let conv = card_reading(&path, query, &o);
                        let want = pieces_of(&conv);
                        let got = found(&path, query, &o);
                        let at = format!("{} {query:?} {o:?}", path.display());
                        assert_eq!(got.count, want.len(), "{at}");
                        assert_eq!(scan_pieces(&got), want, "{at}");
                        // the detail panel steps through one place per match (`hit_places`)
                        let (places, parts) = hit_places(&conv);
                        assert_eq!((places.len(), parts.len()), (got.count, got.count), "{at}: places");
                        // and as a scan reads it, its byte prefilter first (which looks at the
                        // query and the Tools scope only, ignoring case)
                        if labels.is_empty() && !case_sensitive {
                            let target = ScanTarget::Agy { session_id: SessionId::agy("p"), path: path.clone(), updated_at: 0 };
                            let (hits, _) = scan_all(query, &[target], &o);
                            let first = hits.first().map(|h| (h.match_count, scan_pieces(&LogMatches { count: h.match_count, matches: h.matches.clone() })));
                            assert_eq!(first.unwrap_or_default(), (want.len(), want.iter().take(1).cloned().collect()), "{at}: scanned");
                        }
                        checked += 1;
                        matched += got.count;
                    }
                }
            }
        }
    }
    assert!(checked > 1000 && matched > 500, "{checked} searches, {matched} matches");
}

/// The places of the cards' `step` in `item` and the tool part each parks on.
fn parts_at((places, parts): &(Vec<HitPlace>, Vec<Option<usize>>), item: usize, step: usize) -> Vec<Option<usize>> {
    places.iter().zip(parts).filter(|(p, _)| **p == HitPlace { item, part: Part::Step(step) }).map(|(_, part)| *part).collect()
}

/// The first step of the cards that is a call of `name`: (card, step).
fn call_of(conv: &Conversation, name: &str) -> (usize, usize) {
    conv.items.iter().enumerate().find_map(|(item, it)| {
        let ConvItem::Turn(t) = it else { return None };
        t.steps.iter().position(|s| matches!(&s.kind, StepKind::Tool(c) if c.name == name)).map(|step| (item, step))
    }).unwrap_or_else(|| panic!("a call of {name}"))
}

/// The detail panel's places (`hit_places`, moved to core in r1 of agy-p2-app): a call's input
/// and its output are two, as a search counts them, where Claude's rule (`hit_places()` of the
/// conversation) has one per step; the input parks on its first marked field, the output after
/// the input's fields.
#[test]
fn a_call_s_input_and_output_are_two_places_its_input_on_its_first_marked_field() {
    let c = Conv::new();
    let log = c.log(&c_rich());
    // the read of parse.rs: `Path` (its first field) and an output of `fn parse() {}`
    let conv = read_conversation(&log, Some(&Matcher::regex("parse", false))).unwrap();
    let (item, step) = call_of(&conv, "read_file");
    let places = hit_places(&conv);
    assert_eq!(parts_at(&places, item, step), [Some(0), Some(3)]);
    assert_eq!(conv.hit_places().iter().filter(|p| **p == HitPlace { item, part: Part::Step(step) }).count(), 1, "Claude's rule");
    assert_eq!(places.0.len(), found(&log, "parse", &everything()).count);
    // `cargo test parse` is the command, the second field after the summary `Run parser tests`
    let conv = read_conversation(&log, Some(&Matcher::regex("cargo test", false))).unwrap();
    let (item, step) = call_of(&conv, "run_command");
    assert_eq!(parts_at(&hit_places(&conv), item, step)[0], Some(1), "the command, not the summary");
    // an edit's `Target` and `Replacement` (fields 1 and 2): one place, on the first of them
    let conv = read_conversation(&log, Some(&Matcher::regex(r"\[features\]", false))).unwrap();
    let edits: Vec<(usize, usize)> = conv.items.iter().enumerate().flat_map(|(item, it)| {
        let ConvItem::Turn(t) = it else { return Vec::new() };
        t.steps.iter().enumerate().filter(|(_, s)| matches!(&s.kind, StepKind::Tool(c) if c.name == "edit_file" && c.input.iter().any(|l| l.text.text.contains("[features]")))).map(|(step, _)| (item, step)).collect()
    }).collect();
    let [(item, step)] = edits[..] else { panic!("one edit of [features]: {edits:?}") };
    assert_eq!(parts_at(&hit_places(&conv), item, step)[0], Some(1), "Target, not Path");
}

/// An API error agy retried, then a reply of text alone (the frozen copy's `0f6c4843`,
/// agy-p2-search-r2): the reply is found and its place is the card's reply; the error is a step of
/// the card, found as the output of a record shown as a step, as one before a retry that thinks
/// first. Only an error the card ends on is not searched (decision 20, S1): the rich log's
/// `quota exceeded`.
#[test]
fn an_api_error_retried_with_a_plain_reply_is_a_step_and_the_reply_is_found_on_the_reply() {
    let c = Conv::new();
    let log = c.log(&c_retry());
    let pong = found(&log, "^pong$", &opts(false, true, false));
    assert_eq!(scan_pieces(&pong), [(MatchRole::Assistant, String::new(), "pong".to_string())]);
    let conv = read_conversation(&log, Some(&Matcher::regex("^pong$", true))).unwrap();
    assert_eq!(hit_places(&conv).0, [HitPlace { item: 0, part: Part::Reply }]);

    let eof = found(&log, "EOF", &everything());
    assert_eq!(scan_pieces(&eof), [(MatchRole::Tool, "tool_result".to_string(), "EOF".to_string())]);
    let conv = read_conversation(&log, Some(&Matcher::regex("EOF", false))).unwrap();
    assert_eq!(hit_places(&conv).0, [HitPlace { item: 0, part: Part::Step(0) }]);

    assert_eq!(found(&c.log(&c_rich()), "quota", &everything()).count, 0, "the error the turn ends on");
}

/// R2: what agy wraps a prompt or a system message in is never found, in either mode.
#[test]
fn agy_s_wrappers_are_never_found() {
    let c = Conv::new();
    for path in c.logs() {
        assert_eq!(found(&path, WRAPPED, &everything()).count, 0, "{}", path.display());
    }
    // the fixture has them, in the raw log
    assert!(std::fs::read_to_string(c.log(&c_rich())).unwrap().contains("ADDITIONAL_METADATA"));

    let db = c.indexed();
    for query in ["USER_REQUEST", "ADDITIONAL_METADATA", "USER_SETTINGS_CHANGE", "SYSTEM_MESSAGE", "local time", "name: testing", "following is a"] {
        assert!(text_hits(&db, query, FtsRoles::both()).is_empty(), "{query}");
    }
}

/// R2: a call's input is searched only with the Tools scope (or a tool label), and each call of a
/// tool is its own match, its snippet the call's lines with the matching one marked.
#[test]
fn tool_input_needs_the_tools_scope_and_each_call_of_a_tool_is_its_own_match() {
    let c = Conv::new();
    let rich = c.log(&c_rich());
    // the background build's end, a system message: the user's text
    let without = found(&rich, "cargo", &opts(true, true, false));
    assert_eq!(scan_pieces(&without), [(MatchRole::User, String::new(), "cargo".to_string())]);
    // and the two commands, and the edit of `Cargo.toml` (case-insensitive)
    assert_eq!(found(&rich, "cargo", &everything()).count, 4);

    let calls = found(&rich, "cargo", &labelled(&["tool_use:run_command"], opts(false, false, true)));
    assert_eq!(calls.count, 2);
    let commands: Vec<String> = calls
        .matches
        .iter()
        .map(|m| match &m.snippet {
            Snippet::ToolUse(lines) => lines.iter().find(|l| l.kind == ToolLineKind::Command).unwrap().text.text.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(commands, ["cargo test parse", "cargo build --release"]);
    assert!(calls.matches.iter().all(|m| m.detail == "tool_use:run_command" && m.role == MatchRole::Tool));
    // a call's lines are the card's: summary, command, then the other arguments
    let Snippet::ToolUse(lines) = &calls.matches[0].snippet else { unreachable!() };
    let kinds: Vec<&ToolLineKind> = lines.iter().map(|l| &l.kind).collect();
    assert_eq!(kinds, [&ToolLineKind::Description, &ToolLineKind::Command, &ToolLineKind::Field("WaitMsBeforeAsync".into())]);
    assert_eq!((lines[0].text.ranges.len(), lines[1].text.ranges.len()), (0, 1), "only what matched is marked");

    let cjk = found(&c.log(&c_cjk()), "rg", &labelled(&["tool_use:run_command"], opts(false, false, true)));
    assert_eq!(cjk.count, 2, "two calls of run_command in one response");
}

/// R2: case matters only when asked for; Chinese is matched as it is written.
#[test]
fn case_matters_only_when_asked_for_and_chinese_is_found() {
    let c = Conv::new();
    let rich = c.log(&c_rich());
    let sensitive = RegexOptions { case_sensitive: true, ..everything() };
    assert_eq!(found(&rich, "PARSER", &sensitive).count, 0);
    assert!(found(&rich, "PARSER", &everything()).count > 0);
    assert_eq!(found(&rich, "Fixed", &sensitive).count, 1);

    let cjk = c.log(&c_cjk());
    let pieces = scan_pieces(&found(&cjk, "解析器", &opts(true, true, false)));
    let roles: Vec<(MatchRole, &str)> = pieces.iter().map(|(r, l, _)| (*r, l.as_str())).collect();
    // prompt, thinking, progress text, reply
    assert_eq!(roles, [(MatchRole::User, ""), (MatchRole::Assistant, "thinking"), (MatchRole::Assistant, ""), (MatchRole::Assistant, "")]);
    // and the first call's input and output
    assert_eq!(found(&cjk, "解析器", &everything()).count, 6);
}

/// R2: a label filter keeps only the pieces of that label.
#[test]
fn a_label_filter_keeps_only_its_pieces() {
    let c = Conv::new();
    let rich = c.log(&c_rich());
    let thinking = found(&rich, "parser", &labelled(&["thinking"], opts(false, true, false)));
    assert_eq!(scan_pieces(&thinking), [(MatchRole::Assistant, "thinking".to_string(), "parser".to_string())]);
    let results = found(&rich, "target not found|background task|Sunny", &labelled(&["tool_result"], opts(false, false, true)));
    assert_eq!(results.count, 4, "the failed edit, both background results, the weather");
    assert!(results.matches.iter().all(|m| m.detail == "tool_result"));
    // a media file is a line of its result
    let media = found(&rich, r"\[image/png: step_18_media_0\.png\]", &everything());
    assert_eq!(scan_pieces(&media), [(MatchRole::Tool, "tool_result".to_string(), "[image/png: step_18_media_0.png]".to_string())]);
}

/// R2, text mode: the index's rows of a conversation are the pieces the cards mark for a text
/// search (prompts, system messages, progress and replies; no thinking, no tools): as many per
/// session, the first one the first the cards show. Two-character CJK goes the `LIKE` way.
#[test]
fn a_text_search_finds_the_pieces_the_cards_mark_for_it() {
    let c = Conv::new();
    let db = c.indexed();
    for query in ["parser", "解析器", "嵌套数组", "谢谢", "Reminder", "cargo", "Fix the", "tests", "Ship it", "background", "处理"] {
        let hits = text_hits(&db, query, FtsRoles::both());
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let matcher = Matcher::words(query).unwrap();
        for path in c.logs() {
            let id = path.parent().unwrap().parent().unwrap().parent().unwrap().file_name().unwrap().to_string_lossy().into_owned();
            // as the app's `CodexScope::Text`: every word in one text, no thinking, no tools
            let accepts = |role: MatchRole, label: &str, text: &str| {
                let in_scope = match role {
                    MatchRole::User => true,
                    MatchRole::Assistant => label.is_empty(),
                    MatchRole::Tool => false,
                };
                in_scope && words.iter().all(|w| text.to_lowercase().contains(w.as_str()))
            };
            let conv = read_conversation_scoped(&path, &matcher, &accepts).unwrap();
            let (places, _) = hit_places(&conv);
            let hit = hits.iter().find(|h| h.session_id == SessionId::agy(&id));
            assert_eq!(hit.map_or(0, |h| h.count as usize), places.len(), "{query:?} in {id}");
            if let Some(hit) = hit {
                let first = &places[0];
                let ConvItem::Turn(t) = &conv.items[first.item] else { unreachable!() };
                let want = match first.part {
                    agent_session_core::model::Part::Prompt => agent_session_core::model::Role::User,
                    agent_session_core::model::Part::Step(i) => match &t.steps[i].kind {
                        StepKind::Tool(call) if call.name == SYSTEM_STEP => agent_session_core::model::Role::User,
                        _ => agent_session_core::model::Role::Assistant,
                    },
                    _ => agent_session_core::model::Role::Assistant,
                };
                assert_eq!(hit.first_role, want, "{query:?} in {id}: the first hit is the first the cards show");
                assert!(!hit.first.ranges.is_empty(), "{query:?} in {id}");
            }
        }
    }
    let two = text_hits(&db, "谢谢", FtsRoles::both());
    assert_eq!(two.iter().map(|h| (h.session_id.clone(), h.count)).collect::<Vec<_>>(), [(SessionId::agy(c_cjk()), 1)]);
    let user_only = text_hits(&db, "解析器", FtsRoles { user: true, assistant: false });
    assert_eq!(user_only.iter().map(|h| h.count).collect::<Vec<_>>(), [1], "the prompt only");
    assert!(text_hits(&db, "先看解析器的入口", FtsRoles::both()).is_empty(), "thinking is not searched as text");
    assert!(text_hits(&db, "rg 嵌套数组", FtsRoles::both()).is_empty(), "nor a call's input");
}

/// R2: a conversation without a log is no target of a scan, whose rows the index does not have
/// either; one only `history.jsonl` knows of shows its prompts but is not searched. An empty log,
/// or one gone since the scan, has no match and fails nothing.
#[test]
fn conversations_without_a_log_are_not_searched_and_fail_nothing() {
    let c = Conv::new();
    let db = c.indexed();
    let rows = agy_rows(&db);
    let log_of = |id: &str| rows.iter().find(|s| s.id == SessionId::agy(id)).and_then(|s| s.locator().agy_log().map(Path::to_path_buf));
    assert_eq!(log_of(&c_nolog()), None);
    let hist = rows.iter().find(|s| s.id == SessionId::agy(c_hist())).unwrap();
    assert_eq!((hist.locator().reader(), hist.locator().agy_log()), (Reader::AgyHistory, None));
    assert!(text_hits(&db, "Only history knows", FtsRoles::both()).is_empty(), "history prompts are not searched");
    assert!(text_hits(&db, "Follow-up of the early one", FtsRoles::both()).is_empty());

    assert_eq!(found(&log_of(&c_empty()).unwrap(), ".", &everything()).count, 0);
    assert_eq!(found(&log_of(&c_sub()).unwrap(), "subagent", &everything()).count, 1, "a log of system messages only");
    let gone = c.agy.root().join("brain/nope/.system_generated/logs/transcript_full.jsonl");
    assert_eq!(search_log(&gone, "x", &everything()).err(), Some(Unreadable::Gone));

    // in a scan, among others: no match, not counted unread, the others found
    let targets: Vec<ScanTarget> = [gone, c.log(&c_rich())]
        .into_iter()
        .enumerate()
        .map(|(n, path)| ScanTarget::Agy { session_id: SessionId::agy(aid(0x50 + n as u32)), path, updated_at: 0 })
        .collect();
    let (hits, scan) = scan_all("parser", &targets, &everything());
    assert_eq!(hits.iter().map(|h| h.session_id.clone()).collect::<Vec<_>>(), [SessionId::agy(aid(0x51))]);
    assert_eq!((scan.scanned, scan.unread, scan.cancelled), (2, 0, false));
}

/// An interactive scan counts every match of a log and builds only the first one's snippet.
#[test]
fn a_scan_counts_every_match_and_keeps_the_first() {
    let c = Conv::new();
    let rich = c.log(&c_rich());
    let all = found(&rich, "parse", &everything());
    let target = ScanTarget::Agy { session_id: SessionId::agy(c_rich()), path: rich.clone(), updated_at: 42 };
    let (hits, scan) = scan_all("parse", &[target], &everything());
    assert_eq!(hits.len(), 1);
    let hit = &hits[0];
    assert_eq!((hit.match_count, hit.matches.len(), hit.mtime_ms, hit.path.as_path(), hit.encoded_dir.as_str()), (all.count, 1, 42, rich.as_path(), ""));
    assert_eq!(hit.matches[0], all.matches[0]);
    assert_eq!((scan.sessions, scan.matches), (1, all.count));
}

/// A pattern that matches empty text finds what the cards mark for it: every text with something
/// in it, a call's input when one of its fields has; not a call whose arguments are all empty.
/// (Where its snippet highlights the empty match, as Claude's and Codex's do, the card marks a
/// character.)
#[test]
fn a_pattern_matching_empty_text_finds_only_what_the_cards_mark() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("transcript_full.jsonl");
    let lines = [
        r#"{"step_index":0,"type":"USER_INPUT","content":"<USER_REQUEST>hi</USER_REQUEST>"}"#,
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","tool_calls":[{"name":"view","args":{"toolSummary":"","Path":""}},{"name":"view","args":{"Path":"","Line":"7"}}]}"#,
        r#"{"step_index":2,"type":"GENERIC","content":""}"#,
        r#"{"step_index":3,"type":"GENERIC","content":"seven"}"#,
        r#"{"step_index":4,"type":"PLANNER_RESPONSE","content":"done"}"#,
    ];
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    for query in ["^", "x*", "$", "(?m)^"] {
        let whose = |pieces: Vec<Piece>| pieces.into_iter().map(|(role, label, _)| (role, label)).collect::<Vec<_>>();
        let want = card_pieces(&path, query, &everything());
        let got = found(&path, query, &everything());
        assert_eq!((got.count, whose(scan_pieces(&got))), (want.len(), whose(want.clone())), "{query}");
        let labels: Vec<&str> = want.iter().map(|(_, l, _)| l.as_str()).collect();
        assert_eq!(labels, ["", "tool_use:view", "tool_result", ""], "{query}: the prompt, the second call, its result, the reply");
        let target = ScanTarget::Agy { session_id: SessionId::agy("p"), path: path.clone(), updated_at: 0 };
        assert_eq!(scan_all(query, &[target], &everything()).0.first().map(|h| h.match_count), Some(want.len()), "{query}: scanned");
    }
}

/// Text built from the log that its raw bytes do not hold as such (a media line, a nested
/// argument, a prompt joined around its wrappers), and text written with escapes agy does not
/// write today (`\uXXXX` for any character, `\/`): the byte prefilter that skips logs without
/// the query lets every one of them through, and leaves out a log without it.
#[test]
fn the_byte_prefilter_lets_through_whatever_the_cards_show() {
    let tmp = tempfile::tempdir().unwrap();
    let built = tmp.path().join("built.jsonl");
    let lines = [
        r#"{"step_index":0,"type":"USER_INPUT","content":"before <USER_REQUEST>\ninside\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nx\n</ADDITIONAL_METADATA>\nafter"}"#,
        r#"{"step_index":1,"type":"PLANNER_RESPONSE","tool_calls":[{"name":"mcp_x_y","args":{"Nested":{"k":[1,2]},"Flag":true}}]}"#,
        r#"{"step_index":2,"type":"GENERIC","content":"done","media":[{"mime_type":"image/png","uri":"file:///m/step_2_media_0.png"}]}"#,
    ];
    std::fs::write(&built, lines.join("\n") + "\n").unwrap();
    // every character of the prompt as `\uXXXX`, and a `/` as `\/`
    let escaped_text: String = "解析器 <b>".chars().map(|ch| format!("{}u{:04x}", '\\', ch as u32)).collect();
    let escaped = tmp.path().join("escaped.jsonl");
    let line = format!(r#"{{"step_index":0,"type":"USER_INPUT","content":"{escaped_text} a{}/b"}}"#, '\\');
    std::fs::write(&escaped, line + "\n").unwrap();
    assert!(!std::fs::read_to_string(&escaped).unwrap().contains("解析器"));
    // a wrapper dropped from inside a line joins the text around it: `foobar`, `foo bar` are on
    // the card but not in the raw line
    let joined = tmp.path().join("joined.jsonl");
    let lines = [
        r#"{"step_index":0,"type":"USER_INPUT","content":"<USER_REQUEST>x</USER_REQUEST>foo<ADDITIONAL_METADATA>m</ADDITIONAL_METADATA>bar"}"#,
        r#"{"step_index":1,"type":"USER_INPUT","content":"<USER_REQUEST>y</USER_REQUEST>one <USER_SETTINGS_CHANGE>s</USER_SETTINGS_CHANGE>two"}"#,
    ];
    std::fs::write(&joined, lines.join("\n") + "\n").unwrap();
    for (path, query, want) in [
        (&built, r"before\n\ninside\n\nafter", 1),
        (&built, r#"\{"k": \[1, 2\]\}"#, 1),
        (&built, r"done\n\[image/png: step_2_media_0\.png\]", 1),
        (&built, "png: step", 1),
        (&built, "Flag", 0),
        (&built, "true", 1),
        (&built, "nowhere to be found", 0),
        (&escaped, "解析器", 1),
        (&escaped, "<b>", 1),
        (&escaped, "a/b", 1),
        (&joined, "foobar", 1),
        (&joined, "one two", 1),
    ] {
        let target = ScanTarget::Agy { session_id: SessionId::agy("p"), path: path.clone(), updated_at: 0 };
        let (hits, _) = scan_all(query, &[target], &everything());
        assert_eq!(hits.first().map_or(0, |h| h.match_count), want, "{query}");
        assert_eq!(found(path, query, &everything()).count, want, "{query}: search_log agrees");
    }
}

/// Three sources with the same words: each source's sessions are found by their own rows and
/// logs, under their own ids, also when an agy conversation has a Claude session's id.
#[test]
fn claude_and_agy_sessions_with_one_id_are_found_apart() {
    let sb = sandbox();
    let agy_root = sb.tmp.path().join("agy");
    let agy = agy_copy("agy_conv", &agy_root);
    // c_rich, renamed to Claude's S1 (both talk of the parser)
    let conn = rusqlite::Connection::open(agy_root.join("conversation_summaries.db")).unwrap();
    conn.execute("UPDATE conversation_summaries SET conversation_id = ?1 WHERE conversation_id = ?2", [S1, &c_rich()]).unwrap();
    drop(conn);
    std::fs::rename(agy_root.join("brain").join(c_rich()), agy_root.join("brain").join(S1)).unwrap();
    std::fs::rename(agy_root.join("conversations").join(format!("{}.db", c_rich())), agy_root.join("conversations").join(format!("{S1}.db"))).unwrap();

    let mut claude_only = Db::open(&sb.tmp.path().join("claude.sqlite")).unwrap();
    Indexer::new(sb.claude.clone(), None).scan(&mut claude_only, &mut |_| {}).unwrap();
    let mut both = Db::open(&sb.db_path()).unwrap();
    Indexer::new(sb.claude.clone(), None).with_agy(agy).scan(&mut both, &mut |_| {}).unwrap();

    let claude_s1 = SessionId::new(Provider::Claude, S1);
    let agy_s1 = SessionId::agy(S1);
    let alone = text_hits(&claude_only, "parser", FtsRoles::both());
    let mixed = text_hits(&both, "parser", FtsRoles::both());
    let count = |hits: &[fts::SessionHit], id: &SessionId| hits.iter().find(|h| &h.session_id == id).map(|h| h.count);
    assert_eq!(count(&mixed, &claude_s1), count(&alone, &claude_s1), "Claude's count is its own rows'");
    assert!(count(&alone, &claude_s1).is_some());
    let agy_log = agy_root.join("brain").join(S1).join(".system_generated/logs/transcript_full.jsonl");
    let words = Matcher::words("parser").unwrap();
    let accepts = |role: MatchRole, label: &str, text: &str| match role {
        MatchRole::User => text.to_lowercase().contains("parser"),
        MatchRole::Assistant => label.is_empty() && text.to_lowercase().contains("parser"),
        MatchRole::Tool => false,
    };
    let marked = read_conversation_scoped(&agy_log, &words, &accepts).unwrap().hit_places().len();
    assert_eq!(count(&mixed, &agy_s1), Some(marked as u32), "agy's count is its log's");

    assert!(agy_rows(&both).iter().any(|s| s.id == agy_s1), "the renamed conversation is indexed");
    let claude_file = sb.transcript(common::ALPHA, S1);
    let targets = [
        ScanTarget::Transcript(TranscriptFile {
            favorite: false,
            encoded_dir: common::ALPHA.into(),
            session_id: S1.into(),
            agent: String::new(),
            path: claude_file.clone(),
            size: 0,
            mtime_ms: 0,
            mtime_ns: 0,
            inode: 0,
        }),
        ScanTarget::Agy { session_id: agy_s1.clone(), path: agy_log.clone(), updated_at: 0 },
    ];
    let (hits, _) = scan_all("parser", &targets, &everything());
    let ids: Vec<(SessionId, PathBuf)> = hits.iter().map(|h| (h.session_id.clone(), h.path.clone())).collect();
    assert_eq!(ids, [(claude_s1.clone(), claude_file), (agy_s1.clone(), agy_log.clone())]);
    assert_eq!(hits[1].match_count, found(&agy_log, "parser", &everything()).count);
    assert_eq!(hits[0].match_count, scan_all("parser", &targets[..1], &everything()).0[0].match_count, "Claude's count is its transcript's");
}

fn agy_rows(db: &Db) -> Vec<SessionSummary> {
    db.list_sessions(&ListFilter { provider: Some(Provider::Agy), ..Default::default() }).unwrap()
}

fn text_hits(db: &Db, query: &str, roles: FtsRoles) -> Vec<fts::SessionHit> {
    let q = FtsQuery { text: query.into(), roles, project: None, since_ms: None, sessions: None, provider: None, limit: 100 };
    fts::search(db, &q).unwrap().hits
}

fn scan_all(query: &str, targets: &[ScanTarget], o: &RegexOptions) -> (Vec<FileMatches>, agent_session_core::search::regex::SessionScan) {
    let mut hits = Vec::new();
    let scan = scan_targets(query, targets, None, o, usize::MAX, &|| false, &mut |batch| hits.extend(batch));
    (hits, scan)
}
