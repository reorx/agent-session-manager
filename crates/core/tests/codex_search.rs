//! Regex search of Codex threads (plan `2026-11-23-codex-integration`, P2
//! `conversation-search.md`): a scan of Codex's thread history database thread by thread, page by
//! page (`search::codex`), on its own and with Claude's transcripts (`regex::scan_targets`).
//!
//! - R1, the scan's side: the scan finds what the index's full-text search finds, at the same
//!   logical addresses, the first hit included; every hit leads to the card and part that show it,
//!   and to its turn in the export; a fork's hits in its prefix too.
//! - R2: both scripts, text with escapes (matched decoded), the same tool called twice in a turn,
//!   both sides of a compaction; tool text only with the Tools scope, then its commands, fields and
//!   output; labels.
//! - A scan stops between pages once superseded, finds what Codex added once its projection has
//!   it, skips and counts threads it cannot read, and keeps the order and the cap over both
//!   sources.
//! - `asm search` answers as without Codex threads in the index (decision 16).
//!
//! The fixture is `tests/fixtures/codex_history` (`gen_fixtures.py`, `codex_history_main`).

mod common;

use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use agent_session_core::codex::CodexDir;
use agent_session_core::codex::conversation::{read_conversation, read_transcript};
use agent_session_core::index::{Db, Indexer};
use agent_session_core::model::{
    ConvItem, Conversation, HistoryView, HitPlace, ItemAddress, MessageAt, Part, Provider, SessionId, StepKind, TextKind, Unreadable,
};
use agent_session_core::search::Matcher;
use agent_session_core::search::codex::{CodexSearch, ThreadMatches, search_thread};
use agent_session_core::search::fts::{self, FtsQuery, FtsRoles, SessionHit};
use agent_session_core::search::regex::{FileMatches, Match, MatchRole, RegexOptions, RoleSet, ScanTarget, Snippet, ToolLineKind, list_transcripts, scan_targets};
use common::*;

fn rid(n: u32) -> String {
    format!("019a{n:04x}-c0de-7000-8000-{n:012x}")
}

// the fixture's threads (gen_fixtures.py, history_threads)
fn r_main() -> String { rid(0x41) }
fn r_fork() -> String { rid(0x42) }
fn r_fork2() -> String { rid(0x43) }
fn r_orphan() -> String { rid(0x44) }
fn r_loop_a() -> String { rid(0x45) }
fn r_loop_b() -> String { rid(0x46) }
fn r_spawn() -> String { rid(0x47) }
fn r_live() -> String { rid(0x49) }

/// The threads with turns in the history database.
fn with_history() -> Vec<String> {
    vec![r_main(), r_fork(), r_fork2(), r_orphan(), r_loop_a(), r_loop_b(), r_spawn(), r_live()]
}

struct Home {
    sb: Sandbox,
    codex: CodexDir,
}

impl Home {
    fn new() -> Home {
        let sb = sandbox();
        let codex = codex_copy("codex_history", &sb.tmp.path().join("codex"));
        Home { sb, codex }
    }

    fn index(&self) -> Db {
        let mut db = Db::open(&self.sb.db_path()).unwrap();
        self.scan(&mut db);
        db
    }

    fn scan(&self, db: &mut Db) {
        Indexer::new(self.sb.claude.clone(), None).with_codex(self.codex.clone()).scan(db, &mut |_| {}).unwrap();
    }

    /// Codex's history database, writable: the tests play Codex.
    fn history(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.codex.root().join("thread_history_1.sqlite")).unwrap()
    }

    fn read(&self, db: &Db, native: &str, query: &str) -> Conversation {
        read_conversation(&self.codex, &view(db, native), Some(&Matcher::regex(query, false))).unwrap()
    }

    fn find(&self, db: &Db, native: &str, query: &str, opts: &RegexOptions) -> Vec<Match> {
        search_thread(&self.codex, &view(db, native), query, opts).unwrap().matches
    }
}

fn view(db: &Db, native: &str) -> HistoryView {
    let s = db.session(&SessionId::codex(native)).unwrap().unwrap_or_else(|| panic!("no row for {native}"));
    s.history_view().unwrap_or_else(|| panic!("{native} is not read from the history database"))
}

/// Prompts, replies and thinking; with `tool`, tool calls and their output too.
fn opts(tool: bool) -> RegexOptions {
    RegexOptions { roles: RoleSet { user: true, assistant: true, tool }, labels: Vec::new(), case_sensitive: false, context: 80, limit: usize::MAX }
}

fn at(m: &Match) -> ItemAddress {
    m.at.clone().unwrap_or_else(|| panic!("a Codex match without an address: {m:?}"))
}

fn ids(matches: &[Match]) -> Vec<String> {
    matches.iter().map(|m| at(m).item_id).collect()
}

/// The full-text search's hit for one thread.
fn fts_hit(db: &Db, native: &str, text: &str) -> Option<SessionHit> {
    let query = FtsQuery {
        text: text.into(),
        roles: FtsRoles::both(),
        project: None,
        since_ms: None,
        sessions: Some([SessionId::codex(native)].into_iter().collect()),
        provider: None,
        limit: 10,
    };
    fts::search_sessions(db, &query).unwrap().into_iter().next()
}

/// The text shown for a hit at `place` (for a tool call: its input line `part`, or its result),
/// and the ranges marked in it.
fn shown(conv: &Conversation, place: &HitPlace, part: u32) -> (String, Vec<Range<usize>>) {
    let ConvItem::Turn(t) = &conv.items[place.item] else { panic!("a hit on a compaction marker: {place:?}") };
    match place.part {
        Part::Prompt => (t.prompt.text.clone(), t.prompt.hits.clone()),
        Part::Reply => {
            let r = t.reply.as_ref().unwrap();
            (r.text.text.clone(), r.text.hits.clone())
        }
        Part::Step(i) => match &t.steps[i].kind {
            StepKind::Text(m) | StepKind::Thinking(m) => (m.text.clone(), m.hits.clone()),
            StepKind::Tool(call) => match call.input.get(part as usize) {
                Some(line) => (line.text.text.clone(), line.text.ranges.clone()),
                None => {
                    let r = call.result.as_ref().unwrap_or_else(|| panic!("part {part} of {} is past its input and it has no result", call.name));
                    (r.output.text.clone(), r.output.hits.clone())
                }
            },
        },
        Part::Summary => panic!("a hit on a compaction marker"),
    }
}

/// The bodies of an export's `<role>` blocks, in order (not the `status="missing"` ones).
fn bodies(export: &str, role: &str) -> Vec<String> {
    let re = regex::Regex::new(&format!("(?s)<{role}>\n(.*?)\n</{role}>")).unwrap();
    re.captures_iter(export).map(|c| c[1].to_string()).collect()
}

fn turn(conv: &Conversation, item: usize) -> &agent_session_core::model::Turn {
    match &conv.items[item] {
        ConvItem::Turn(t) => t,
        ConvItem::Compact(_) => panic!("item {item} is a compaction"),
    }
}

// ---- R1: the scan points where the index, the reading and the export point --------------------

/// Without the Tools scope a scan reads prompts, replies and thinking; the index's full-text
/// search has the prompts and replies (thinking is not in the app's text mode). For one-word
/// queries both find the same pieces of every thread, at the same addresses, in the same order,
/// so the first hit (the table's snippet) is the same one; a fork's include its prefix.
#[test]
fn a_scan_finds_what_the_index_finds_at_the_same_addresses() {
    let h = Home::new();
    let db = h.index();
    for query in ["解析器", "tests", "Spawned", "compaction", "fork", "answer", "prompt", "parser"] {
        let matcher = Matcher::regex(query, false);
        for id in with_history() {
            let found: Vec<Match> = h.find(&db, &id, query, &opts(false)).into_iter().filter(|m| m.detail != "thinking").collect();
            let rows: Vec<ItemAddress> = db
                .messages(&SessionId::codex(&id))
                .unwrap()
                .into_iter()
                .filter(|m| m.kind != TextKind::Thinking && matcher.is_match(&m.text))
                .map(|m| match m.at {
                    MessageAt::Item(a) => a,
                    MessageAt::Offset => panic!("{m:?}"),
                })
                .collect();
            assert_eq!(found.iter().map(at).collect::<Vec<_>>(), rows, "{query:?} in {id}");
            match fts_hit(&db, &id, query) {
                None => assert!(found.is_empty(), "{query:?} in {id}: the scan finds {:?}, the index nothing", ids(&found)),
                Some(hit) => {
                    assert_eq!(hit.count as usize, found.len(), "{query:?} in {id}");
                    assert_eq!(hit.first_at, MessageAt::Item(at(&found[0])), "{query:?} in {id}: the first hit");
                }
            }
        }
    }
    // a fork's prefix hits are its ancestor's items
    assert_eq!(ids(&h.find(&db, &r_fork(), "解析器", &opts(false))), ["u1", "a1"]);
    assert_eq!(ids(&h.find(&db, &r_fork2(), "fork", &opts(false))), ["f1", "f1-a", "g1", "g1-a"]);
}

/// Every hit of a scan, with the Tools scope too, leads through the reading's anchors to the card
/// and part that show its text marked; a prompt's to its `<user>` block in the export, a reply's to
/// its `<agent>` block, a tool's to the turn's count of that tool. A fork's hits in its prefix are
/// on the cards before its own.
#[test]
fn every_scan_hit_leads_to_the_card_and_part_that_show_it() {
    let h = Home::new();
    let db = h.index();
    let mut seen = 0;
    for query in ["解析器", "tests", "cat [ab]", "contents of", "parser", "compaction", "/Users/me/Code/alpha", "deeper", "Docs", "wide"] {
        for id in with_history() {
            let conv = h.read(&db, &id, query);
            let export = read_transcript(&h.codex, &view(&db, &id)).unwrap().text;
            let reading = conv.codex.as_ref().unwrap();
            for m in h.find(&db, &id, query, &opts(true)) {
                let a = at(&m);
                let anchor = reading.anchors.iter().find(|x| x.item_id == a.item_id && x.turn_id == a.turn_id).unwrap_or_else(|| panic!("{id}: no anchor for {a:?}"));
                let place = anchor.place.clone().unwrap_or_else(|| panic!("{id}: {a:?} is shown nowhere"));
                let (text, marked) = shown(&conv, &place, a.part);
                assert!(!marked.is_empty(), "{query:?} in {id}: {a:?} shows {text:?} unmarked");
                let card = turn(&conv, place.item);
                match (m.role, place.part) {
                    (MatchRole::User, Part::Prompt) => {
                        let n = card.number.expect("a prompt opens a numbered card") as usize;
                        assert_eq!(bodies(&export, "user")[n - 1], card.prompt.text, "{id}: {a:?}");
                    }
                    (MatchRole::Assistant, Part::Reply) => {
                        let replied = (0..=place.item).filter(|i| matches!(&conv.items[*i], ConvItem::Turn(t) if t.reply.is_some())).count();
                        assert_eq!(bodies(&export, "agent")[replied - 1], card.reply.as_ref().unwrap().text.text, "{id}: {a:?}");
                    }
                    (MatchRole::Assistant, Part::Step(_)) => assert!(matches!(m.detail.as_str(), "" | "thinking"), "{m:?}"),
                    (MatchRole::Tool, Part::Step(i)) => {
                        let StepKind::Tool(call) = &card.steps[i].kind else { panic!("{id}: {a:?} is no tool step") };
                        let counted = regex::Regex::new(&format!(r"(?m)^Called (.*, )?{} \d+ times?[,.]", regex::escape(&call.name))).unwrap();
                        assert!(counted.is_match(&export), "{id}: {} not counted in the export", call.name);
                    }
                    other => panic!("{id}: {a:?} of {:?} shown at {other:?}", m.role),
                }
                if id == r_fork() && a.turn_id == "t1" {
                    assert!(place.item < reading.own_from, "a prefix hit is on a card before the fork's own");
                }
                seen += 1;
            }
        }
    }
    assert!(seen > 60, "the queries hit enough to check: {seen}");
}

// ---- R2 --------------------------------------------------------------------------------------

/// Chinese and English; text with quotes and backslashes, matched as the JSON decodes it; the same
/// tool called twice in one turn, each call and each output at its own address; text before and
/// after a compaction, each on its own card.
#[test]
fn both_scripts_escapes_the_same_tool_twice_and_both_sides_of_a_compaction_are_found_and_placed() {
    let h = Home::new();
    let db = h.index();
    let main = r_main();
    let place = |query: &str, item: &str| -> HitPlace {
        let conv = h.read(&db, &main, query);
        conv.codex.as_ref().unwrap().anchors.iter().find(|a| a.item_id == item).unwrap().place.clone().unwrap()
    };

    let cjk = h.find(&db, &main, "解析器", &opts(false));
    assert_eq!(ids(&cjk), ["u1", "a1"]);
    assert_eq!((cjk[0].role, cjk[1].role), (MatchRole::User, MatchRole::Assistant));
    assert_eq!(at(&cjk[0]), ItemAddress { turn_id: "t1".into(), item_id: "u1".into(), part: 0 });
    assert_eq!(ids(&h.find(&db, &main, "PARSER\\.rs", &opts(false))), ["u1", "r1"], "English, any case; thinking too");

    // `"quoted" and \back\slash`: the JSON has \" and \\
    let escaped = h.find(&db, &main, r#""quoted" and \\back\\slash"#, &opts(false));
    assert_eq!(ids(&escaped), ["a1"]);
    let Snippet::Text(snippet) = &escaped[0].snippet else { panic!("{:?}", escaped[0].snippet) };
    assert_eq!(&snippet.text[snippet.ranges[0].clone()], r#""quoted" and \back\slash"#);
    assert!(h.find(&db, &main, r#"\\"quoted"#, &opts(false)).is_empty(), "the escape itself is not text");

    // two `cat` commands of turn 1: two calls, then two outputs
    let cats = h.find(&db, &main, r"cat [ab]\.txt", &opts(true));
    assert_eq!(ids(&cats), ["cmd-b", "cmd-a"]);
    assert!(cats.iter().all(|m| m.detail == "tool_use:commandExecution" && at(m).part == 0 && at(m).turn_id == "t1"), "{cats:?}");
    assert_eq!((place("cat", "cmd-b"), place("cat", "cmd-a")), (HitPlace { item: 0, part: Part::Step(3) }, HitPlace { item: 0, part: Part::Step(4) }));
    let outputs = h.find(&db, &main, "contents of", &opts(true));
    assert_eq!(ids(&outputs), ["cmd-b", "cmd-a"]);
    assert!(outputs.iter().all(|m| m.detail == "tool_result" && at(m).part == 2), "command, cwd, then the output: {outputs:?}");

    // turn 4 is compacted in the middle: its prompt before the marker, its progress after it
    let before = h.find(&db, &main, "summarize everything", &opts(false));
    let after = h.find(&db, &main, "Continuing after the compaction", &opts(false));
    assert_eq!((ids(&before), ids(&after)), (vec!["u4".to_string()], vec!["a4-progress".to_string()]));
    assert_eq!((at(&before[0]).turn_id.as_str(), at(&after[0]).turn_id.as_str()), ("t4", "t4"), "one Codex turn");
    let conv = h.read(&db, &main, "summarize");
    assert!(matches!(conv.items[5], ConvItem::Compact(_)));
    assert_eq!(place("summarize everything", "u4"), HitPlace { item: 4, part: Part::Prompt });
    assert_eq!(place("Continuing", "a4-progress"), HitPlace { item: 6, part: Part::Step(0) });
}

/// Tool text is searched with the Tools scope only: then a command, a field of a call (a working
/// directory, an MCP call's argument) and an output each match at its part, labelled by the tool
/// (`tool_use:<name>`, an MCP call by its own tool) or as `tool_result`. Labels keep only their
/// pieces.
#[test]
fn tool_text_is_searched_with_the_tools_scope_only_command_fields_and_output_each_at_its_part() {
    let h = Home::new();
    let db = h.index();
    let main = r_main();
    for query in ["contents of b", "cargo test", "issue #7", "Code/alpha"] {
        assert!(h.find(&db, &main, query, &opts(false)).is_empty(), "{query:?} without the Tools scope");
    }
    let command = h.find(&db, &main, "cargo test", &opts(true));
    assert_eq!((ids(&command), command[0].detail.as_str(), at(&command[0]).part), (vec!["cmd-test".to_string()], "tool_use:commandExecution", 0));
    let Snippet::ToolUse(lines) = &command[0].snippet else { panic!("{:?}", command[0].snippet) };
    let hit = lines.iter().find(|l| !l.text.ranges.is_empty()).unwrap();
    assert_eq!((&hit.kind, hit.text.text.as_str()), (&ToolLineKind::Command, "cargo test"));
    assert!(lines.iter().any(|l| l.kind == ToolLineKind::Field("cwd".into()) && l.text.ranges.is_empty()), "the call's other fields, unmarked: {lines:?}");

    let cwd = h.find(&db, &main, "Code/alpha", &opts(true));
    let in_cwd: Vec<&Match> = cwd.iter().filter(|m| at(m).item_id == "cmd-rg").collect();
    assert_eq!(in_cwd.len(), 1, "{cwd:?}");
    let Snippet::ToolUse(lines) = &in_cwd[0].snippet else { panic!() };
    assert_eq!(lines.iter().find(|l| !l.text.ranges.is_empty()).unwrap().kind, ToolLineKind::Field("cwd".into()));
    assert_eq!(at(in_cwd[0]).part, 1);

    let mcp = h.find(&db, &main, "parser bug", &opts(true));
    assert_eq!(ids(&mcp), ["mcp-1", "mcp-1"], "an argument, then the result");
    assert_eq!((mcp[0].detail.as_str(), mcp[1].detail.as_str()), ("tool_use:search_issues", "tool_result"));
    assert!(at(&mcp[0]).part < at(&mcp[1]).part);

    let only = |labels: &[&str]| RegexOptions { labels: labels.iter().map(|l| l.to_string()).collect(), ..opts(true) };
    let results = h.find(&db, &main, "parser", &only(&["tool_result"]));
    assert!(results.len() >= 3 && results.iter().all(|m| m.detail == "tool_result" && m.role == MatchRole::Tool), "{results:?}");
    assert_eq!(ids(&h.find(&db, &main, "parser", &only(&["thinking"]))), ["r1"]);
    // the commands' own text, not what they printed (`src/parser.rs:10` is `rg`'s output)
    let commands = h.find(&db, &main, "cat|parser", &only(&["tool_use:commandExecution"]));
    assert_eq!(ids(&commands), ["cmd-b", "cmd-a"]);
    assert!(commands.iter().all(|m| m.detail == "tool_use:commandExecution" && at(m).part == 0), "{commands:?}");
}

/// An item of a type this version does not know is searched by the text found in it, a damaged
/// one by its JSON as written, both labelled by their type.
#[test]
fn unknown_types_and_damaged_items_are_searched_by_their_readable_text() {
    let h = Home::new();
    let db = h.index();
    let deeper = h.find(&db, &r_main(), "deeper text", &opts(true));
    assert_eq!((ids(&deeper), deeper[0].detail.as_str()), (vec!["future-1".to_string()], "tool_use:futureThing"));
    let broken = h.find(&db, &r_main(), "not json", &opts(true));
    assert_eq!((ids(&broken), broken[0].detail.as_str()), (vec!["broken-1".to_string()], "tool_use:reasoning"));
}

// ---- S1 of review-search.md: what a scan counts, a card marks ---------------------------------

/// The phrase across the cut of the command output in `big_output`.
const STRADDLING: &str = "straddling phrase";

/// Codex adds turn t9 to the main thread: a prompt with an image only (no text), a command whose
/// output (3,435 characters, as in the review's real thread) has `STRADDLING` half on each side of
/// the card's 3,000-character cut, and a reply.
fn big_output(h: &Home) {
    let main = r_main();
    let output = format!("{}{STRADDLING}{}", "o".repeat(2992), "p".repeat(3435 - 2992 - STRADDLING.len()));
    let command = serde_json::json!({
        "type": "commandExecution", "id": "cmd-big", "command": "/bin/zsh -lc 'cat big.txt'", "cwd": "/Users/me/Code/alpha",
        "status": "completed", "aggregatedOutput": output, "exitCode": 0, "durationMs": 5
    });
    let prompt = serde_json::json!({"type": "userMessage", "id": "u9", "content": [{"type": "localImage", "path": "/tmp/shot.png"}]});
    let reply = serde_json::json!({"type": "agentMessage", "id": "a9", "text": "printed it", "phase": "final_answer"});
    let conn = h.history();
    conn.execute(
        "INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status, started_at, completed_at, duration_ms) VALUES (?1, 't9', 55, 'completed', 1790000055, 1790000058, 3000)",
        [&main],
    )
    .unwrap();
    for (ordinal, id, kind, json) in [(56, "u9", "userMessage", prompt), (57, "cmd-big", "commandExecution", command), (58, "a9", "agentMessage", reply)] {
        conn.execute(
            "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal) VALUES (?1, 't9', ?2, ?3, ?4, ?5, ?6, ?3)",
            rusqlite::params![main, id, ordinal, 1_790_000_000_000i64 + ordinal * 1000, json.to_string(), kind],
        )
        .unwrap();
    }
    conn.execute("UPDATE thread_history_projection_state SET next_rollout_ordinal = 59 WHERE thread_id = ?1", [&main]).unwrap();
}

/// Every match of `query` a scan finds in every thread (the Tools scope included) leads to a card
/// part that shows a mark; the number of matches.
fn every_match_is_marked(h: &Home, db: &Db, query: &str) -> usize {
    let mut seen = 0;
    for id in with_history() {
        let conv = h.read(db, &id, query);
        let reading = conv.codex.as_ref().unwrap();
        for m in h.find(db, &id, query, &opts(true)) {
            let a = at(&m);
            let anchor = reading.anchors.iter().find(|x| x.item_id == a.item_id && x.turn_id == a.turn_id).unwrap();
            let place = anchor.place.clone().unwrap_or_else(|| panic!("{id}: {a:?} is shown nowhere"));
            let (text, marked) = shown(&conv, &place, a.part);
            assert!(!marked.is_empty(), "{query:?} in {id}: {a:?} ({}) is counted, its card shows {:?} unmarked", m.detail, text.chars().take(80).collect::<String>());
            seen += 1;
        }
    }
    seen
}

/// The review's minimal case: a plain phrase across the cut of a command's output. The scan finds
/// it in the output, at its part, and the card the address leads to shows it whole and marked.
#[test]
fn a_phrase_across_a_card_s_cut_is_found_and_shown_whole_and_marked() {
    let h = Home::new();
    big_output(&h);
    let db = h.index();
    let only_results = RegexOptions { labels: vec!["tool_result".into()], ..opts(true) };
    let found = h.find(&db, &r_main(), STRADDLING, &only_results);
    assert_eq!(found.iter().map(at).collect::<Vec<_>>(), [ItemAddress { turn_id: "t9".into(), item_id: "cmd-big".into(), part: 2 }], "the command, its cwd, then its output");
    let conv = h.read(&db, &r_main(), STRADDLING);
    let anchor = conv.codex.as_ref().unwrap().anchors.iter().find(|a| a.item_id == "cmd-big").unwrap();
    let (text, marked) = shown(&conv, anchor.place.as_ref().unwrap(), 2);
    assert_eq!(marked.iter().map(|r| &text[r.clone()]).collect::<Vec<_>>(), [STRADDLING]);
    assert_eq!(every_match_is_marked(&h, &db, STRADDLING), 1);
}

/// A match longer than the card's window, and empty matches: whatever a scan counts, the card
/// marks (the first window's part of a long one; one character at an empty one). An empty text is
/// not searched: the image-only prompt is no match of `^`.
#[test]
fn long_and_empty_matches_are_counted_where_a_card_marks_them() {
    let h = Home::new();
    big_output(&h);
    let db = h.index();
    let only_results = RegexOptions { labels: vec!["tool_result".into()], ..opts(true) };
    assert_eq!(ids(&h.find(&db, &r_main(), "(?s)^.{3100}", &only_results)), ["cmd-big"]);
    assert!(every_match_is_marked(&h, &db, "(?s)^.{3100}") >= 1);
    let starts = h.find(&db, &r_main(), "^", &opts(false));
    assert!(!ids(&starts).contains(&"u9".to_string()), "the image-only prompt has no text: {:?}", ids(&starts));
    assert!(ids(&starts).contains(&"a9".to_string()));
    assert!(every_match_is_marked(&h, &db, "^") > 60);
    assert!(every_match_is_marked(&h, &db, "$") > 60);
}

// ---- reading what is there, as the reader does -------------------------------------------------

/// Items past the projection's next ordinal wait for Codex to record them, as for the index and the
/// reader; once it does, a scan finds them.
#[test]
fn a_scan_finds_what_codex_added_once_its_projection_has_it() {
    let h = Home::new();
    let db = h.index();
    let live = r_live();
    let conn = h.history();
    conn.execute_batch(&format!(
        "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
           VALUES ('{live}', 'l2', 'l2-a', 8, 1790000008000, '{{\"type\":\"agentMessage\",\"id\":\"l2-a\",\"text\":\"zqxlater answer\",\"phase\":\"final_answer\"}}', 'agentMessage', 8);"
    ))
    .unwrap();
    assert!(h.find(&db, &live, "zqxlater", &opts(false)).is_empty(), "past the projection");
    conn.execute(&format!("UPDATE thread_history_projection_state SET next_rollout_ordinal = 9 WHERE thread_id = '{live}'"), []).unwrap();
    assert_eq!(ids(&h.find(&db, &live, "zqxlater", &opts(false))), ["l2-a"]);
}

/// A thread the history database no longer has gives the reader's reason, not an empty result.
#[test]
fn a_thread_that_is_not_there_says_why() {
    let h = Home::new();
    let missing = HistoryView { thread: rid(0x77), prefix: Vec::new(), gap: None };
    assert_eq!(search_thread(&h.codex, &missing, "x", &opts(true)).unwrap_err(), Unreadable::Gone);
}

// ---- a scan of both sources --------------------------------------------------------------------

fn codex_target(db: &Db, native: &str) -> ScanTarget {
    let s = db.session(&SessionId::codex(native)).unwrap().unwrap();
    ScanTarget::Codex { session_id: s.id.clone(), view: s.history_view().unwrap(), updated_at: s.updated_at }
}

fn claude_targets(h: &Home) -> Vec<ScanTarget> {
    list_transcripts(&h.sb.claude, None, None, None).unwrap().into_iter().map(ScanTarget::Transcript).collect()
}

fn keys(batches: &[FileMatches]) -> Vec<String> {
    batches.iter().map(|f| f.session_id.row_key().to_string()).collect()
}

/// A scan given Claude's transcripts and Codex's threads goes through them in the order given and
/// stops at the session cap; a Codex thread's first match is its first in reading order, with its
/// address and its count.
#[test]
fn a_scan_of_both_sources_keeps_their_order_and_the_cap() {
    let h = Home::new();
    let db = h.index();
    let source = CodexSearch::new(h.codex.clone());
    let mut targets = vec![codex_target(&db, &r_fork())];
    targets.extend(claude_targets(&h));
    targets.push(codex_target(&db, &r_main()));
    let run = |cap: usize| {
        let mut seen = Vec::new();
        let scan = scan_targets("parser|解析器", &targets, Some(&source), &opts(false), cap, &|| false, &mut |b| seen.extend(b));
        (seen, scan)
    };
    let (all, scan) = run(200);
    // Claude's transcripts newest first (S3, S2, S5, S1): S2 and S5 have neither word
    assert_eq!(keys(&all), [SessionId::codex(&r_fork()).row_key().to_string(), S3.to_string(), S1.to_string(), SessionId::codex(&r_main()).row_key().to_string()]);
    assert!(!scan.truncated && !scan.cancelled && scan.unread == 0, "{scan:?}");
    let main = all.last().unwrap();
    assert_eq!((main.match_count, main.matches.len()), (h.find(&db, &r_main(), "parser|解析器", &opts(false)).len(), 1));
    assert_eq!(at(&main.matches[0]), ItemAddress { turn_id: "t1".into(), item_id: "u1".into(), part: 0 });
    assert!(all[1].matches[0].at.is_none(), "a Claude match has no logical address");

    let (two, scan) = run(2);
    assert_eq!(keys(&two), keys(&all[..2]));
    assert!(scan.truncated);
}

/// A new search supersedes the running one: a scan checks between the pages of a thread, so one
/// thread long enough to take several pages stops part-way, and emits nothing.
#[test]
fn a_superseded_scan_stops_between_the_pages_of_a_thread() {
    let h = Home::new();
    let db = h.index();
    let targets = [codex_target(&db, &r_main())];
    let scan = |page: usize| {
        let calls = AtomicUsize::new(0);
        // superseded from the fourth look on: a scan of the thread in one page looks three times
        // (before the thread, before its page, after the batch)
        let cancelled = || calls.fetch_add(1, Ordering::SeqCst) >= 3;
        let mut seen = Vec::new();
        let source = CodexSearch { page, ..CodexSearch::new(h.codex.clone()) };
        let scan = scan_targets("e", &targets, Some(&source), &opts(true), 200, &cancelled, &mut |b| seen.extend(b));
        (seen, scan)
    };
    let (seen, whole) = scan(10_000);
    assert!(!whole.cancelled && seen.len() == 1, "one page: done before the fourth look: {whole:?}");
    let (seen, paged) = scan(1);
    assert!(paged.cancelled && seen.is_empty(), "one item a page: stopped in the thread: {paged:?}");
}

/// A connection holding a WAL database locked until dropped (`codex_history.rs`'s `Locked`).
struct Locked {
    _conn: rusqlite::Connection,
}

impl Locked {
    fn on(path: &Path) -> Locked {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE;").unwrap();
        Locked { _conn: conn }
    }
}

/// The history database cannot be read now (locked, or not a database): its threads are skipped
/// and counted, and Claude's transcripts are scanned all the same.
#[test]
fn threads_the_history_database_cannot_give_are_skipped_and_counted() {
    let h = Home::new();
    let db = h.index();
    let source = CodexSearch::new(h.codex.clone());
    let mut targets = claude_targets(&h);
    targets.push(codex_target(&db, &r_main()));
    targets.push(codex_target(&db, &r_fork()));
    let path = h.codex.root().join("thread_history_1.sqlite");
    let run = || {
        let mut seen = Vec::new();
        let scan = scan_targets("parser", &targets, Some(&source), &opts(false), 200, &|| false, &mut |b| seen.extend(b));
        (keys(&seen), scan)
    };
    let lock = Locked::on(&path);
    let (found, scan) = run();
    assert_eq!((found, scan.unread, scan.cancelled), (vec![S1.to_string()], 2, false));
    drop(lock);

    let kept = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"not a database, not even close to one").unwrap();
    let (found, scan) = run();
    assert_eq!((found, scan.unread), (vec![S1.to_string()], 2));
    std::fs::write(&path, kept).unwrap();
    assert_eq!(run().1.unread, 0);
}

/// Codex deletes the live thread: its turns, items and projection go.
fn lose_live(h: &Home) {
    let live = r_live();
    h.history()
        .execute_batch(&format!(
            "DELETE FROM thread_items WHERE thread_id = '{live}'; DELETE FROM thread_turns WHERE thread_id = '{live}';
             DELETE FROM thread_history_projection_state WHERE thread_id = '{live}';"
        ))
        .unwrap();
}

/// S3: a thread the history database no longer has when the scan gets to it (Codex deleted it
/// after the search was asked for; `search_thread` says it is gone) is counted unread, not taken
/// for a thread without a match.
#[test]
fn a_thread_codex_lost_after_the_request_is_counted_unread() {
    let h = Home::new();
    let db = h.index();
    let targets = [codex_target(&db, &r_live()), codex_target(&db, &r_main())];
    lose_live(&h);
    let mut seen = Vec::new();
    let scan = scan_targets("live|parser", &targets, Some(&CodexSearch::new(h.codex.clone())), &opts(false), 200, &|| false, &mut |b| seen.extend(b));
    assert_eq!((keys(&seen), scan.unread), (vec![SessionId::codex(&r_main()).row_key().to_string()], 1));
}

// ---- decision 19: without the Tools scope, the index's rows ------------------------------------

impl Home {
    /// What the app scans with: the index's rows without the Tools scope (decision 19).
    fn indexed(&self) -> CodexSearch {
        CodexSearch::new(self.codex.clone()).with_index(self.sb.db_path())
    }

    /// Every match of a thread as the app's scan finds them.
    fn found(&self, db: &Db, native: &str, query: &str, opts: &RegexOptions) -> ThreadMatches {
        self.indexed().thread(&SessionId::codex(native), &view(db, native), query, opts).unwrap()
    }

    /// Every match of a thread in Codex's history database.
    fn read_through(&self, db: &Db, native: &str, query: &str, opts: &RegexOptions) -> ThreadMatches {
        search_thread(&self.codex, &view(db, native), query, opts).unwrap()
    }
}

/// The scopes without tools: prompts and replies (thinking too), prompts, replies, thinking.
fn text_scopes() -> Vec<RegexOptions> {
    let roles = |user, assistant| RegexOptions { roles: RoleSet { user, assistant, tool: false }, ..opts(false) };
    vec![opts(false), roles(true, false), roles(false, true), RegexOptions { labels: vec!["thinking".into()], ..opts(false) }]
}

/// A scan's batches as comparable values: each thread's key, count and matches.
fn emitted(batches: &[FileMatches]) -> Vec<(String, usize, Vec<Match>)> {
    batches.iter().map(|f| (f.session_id.row_key().to_string(), f.match_count, f.matches.clone())).collect()
}

/// Without the Tools scope a thread is searched in the index's message rows (prompts, replies and
/// thinking, a fork's prefix included) and finds what a read of the history database finds: the
/// same matches at the same addresses, with the same snippets and times, in the same order, for
/// every scope without tools and a label. A scan of every thread emits the same batches.
#[test]
fn without_the_tools_scope_a_thread_is_searched_in_the_index_rows_as_in_the_history_database() {
    let h = Home::new();
    big_output(&h);
    let db = h.index();
    let queries = ["解析器", "tests", "Spawned", "compaction", "fork", "answer", "prompt", "parser", "^", "e", r#""quoted""#];
    for query in queries {
        for scope in text_scopes() {
            for id in with_history() {
                assert_eq!(h.found(&db, &id, query, &scope), h.read_through(&db, &id, query, &scope), "{query:?} in {id}, {:?} {:?}", scope.roles, scope.labels);
            }
        }
    }
    assert_eq!(ids(&h.found(&db, &r_fork(), "解析器", &opts(false)).matches), ["u1", "a1"], "a fork's prefix");
    let targets: Vec<ScanTarget> = with_history().iter().map(|id| codex_target(&db, id)).collect();
    let scan = |source: &CodexSearch| {
        let mut seen = Vec::new();
        let scan = scan_targets("parser|answer|^", &targets, Some(source), &opts(false), 200, &|| false, &mut |b| seen.extend(b));
        (emitted(&seen), scan.matches, scan.unread)
    };
    let indexed = scan(&h.indexed());
    assert_eq!(indexed, scan(&CodexSearch::new(h.codex.clone())));
    assert_eq!(indexed.0.len(), with_history().len());
}

/// The rows are what is searched: an item rewritten in the history database without its update
/// ordinal moving (Codex does not write so; it tells the two reads apart) is found as the index
/// has it, in its thread and in a fork's prefix, while a read of the history database finds it
/// rewritten. With the Tools scope the history database is read.
#[test]
fn without_the_tools_scope_the_index_rows_are_searched_not_the_items() {
    let h = Home::new();
    let db = h.index();
    h.history().execute("UPDATE thread_items SET item_json = replace(item_json, '解析器', 'zqxrewritten') WHERE item_id = 'u1' AND thread_id = ?1", [r_main()]).unwrap();
    for id in [r_main(), r_fork()] {
        assert_eq!(ids(&h.found(&db, &id, "解析器", &opts(false)).matches), ["u1", "a1"], "{id}");
        assert_eq!(h.found(&db, &id, "zqxrewritten", &opts(false)), ThreadMatches::default(), "{id}");
        assert_eq!(ids(&h.read_through(&db, &id, "zqxrewritten", &opts(false)).matches), ["u1"], "{id}");
    }
    assert_eq!(ids(&h.found(&db, &r_main(), "zqxrewritten", &opts(true)).matches), ["u1"]);
}

/// Codex added to a thread after the index read it: the rows are searched below the ordinal the
/// index read to, the items Codex added since are read from the history database and come after
/// them. When what the rows stand for changed below that ordinal (a late item of an earlier turn,
/// an earlier item changed, a turn row added below, an item gone) the thread is read from the
/// history database instead. Either way the matches are a read of the history database's.
#[test]
fn items_codex_added_after_the_index_read_are_read_from_the_history_database() {
    let live = r_live();
    // turn l3 at 8: a prompt and a reply the index has not read
    let tail = format!(
        "INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status) VALUES ('{live}', 'l3', 8, 'completed');
         INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal) VALUES
           ('{live}', 'l3', 'l3-u', 9, 1790000009000, '{{\"type\":\"userMessage\",\"id\":\"l3-u\",\"content\":[{{\"type\":\"text\",\"text\":\"zqxtail prompt\"}}]}}', 'userMessage', 9),
           ('{live}', 'l3', 'l3-a', 10, 1790000010000, '{{\"type\":\"agentMessage\",\"id\":\"l3-a\",\"text\":\"zqxtail answer\",\"phase\":\"final_answer\"}}', 'agentMessage', 10);
         UPDATE thread_history_projection_state SET next_rollout_ordinal = 11 WHERE thread_id = '{live}';"
    );
    // l2's prompt rewritten in place (no update ordinal): found only when the history database is read
    let secret = format!("UPDATE thread_items SET item_json = replace(item_json, 'live prompt two', 'live prompt zqxsecret') WHERE item_id = 'l2-u' AND thread_id = '{live}';");
    let same = |h: &Home, db: &Db, why: &str| {
        for query in ["zqxtail|answer", "zqxtail|prompt", "^"] {
            for scope in text_scopes() {
                assert_eq!(h.found(db, &live, query, &scope), h.read_through(db, &live, query, &scope), "{why}: {query:?} {:?}", scope.roles);
            }
        }
    };

    let h = Home::new();
    let db = h.index();
    h.history().execute_batch(&format!("{secret}{tail}")).unwrap();
    assert_eq!(ids(&h.found(&db, &live, "zqxtail|answer", &opts(false)).matches), ["l1-a", "l3-u", "l3-a"], "the rows, then the items past them");
    assert_eq!(h.found(&db, &live, "zqxsecret", &opts(false)), ThreadMatches::default(), "below the index's ordinal, the rows");
    let h = Home::new();
    let db = h.index();
    h.history().execute_batch(&tail).unwrap();
    same(&h, &db, "items added");

    for (why, change) in [
        ("a late item of an earlier turn", format!(
            "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal) VALUES
               ('{live}', 'l1', 'l1-late', 11, 1790000011000, '{{\"type\":\"agentMessage\",\"id\":\"l1-late\",\"text\":\"zqxtail late answer\",\"phase\":\"final_answer\"}}', 'agentMessage', 11);
             UPDATE thread_history_projection_state SET next_rollout_ordinal = 12 WHERE thread_id = '{live}';"
        )),
        ("an earlier item changed", format!(
            "UPDATE thread_items SET item_json = replace(item_json, 'live answer one', 'live answer zqxtail'), updated_at_ordinal = 10 WHERE item_id = 'l1-a' AND thread_id = '{live}';"
        )),
        ("a turn row added below", format!("INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status) VALUES ('{live}', 'l0', 0, 'completed');")),
        ("an item gone below", format!("DELETE FROM thread_items WHERE item_id = 'l2-progress' AND thread_id = '{live}';")),
    ] {
        // the rewrite tells which was searched: the history database
        let h = Home::new();
        let db = h.index();
        h.history().execute_batch(&format!("{secret}{tail}{change}")).unwrap();
        assert_eq!(ids(&h.found(&db, &live, "zqxsecret", &opts(false)).matches), ["l2-u"], "{why}: read from the history database");
        // without it, every scope finds what a read of the history database finds
        let h = Home::new();
        let db = h.index();
        h.history().execute_batch(&format!("{tail}{change}")).unwrap();
        same(&h, &db, why);
    }
    let late = Home::new();
    let db = late.index();
    late.history().execute_batch(&format!("{tail}")).unwrap();
    late.history()
        .execute_batch(&format!(
            "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal) VALUES
               ('{live}', 'l1', 'l1-late', 11, 1790000011000, '{{\"type\":\"agentMessage\",\"id\":\"l1-late\",\"text\":\"zqxtail late answer\",\"phase\":\"final_answer\"}}', 'agentMessage', 11);
             UPDATE thread_history_projection_state SET next_rollout_ordinal = 12 WHERE thread_id = '{live}';"
        ))
        .unwrap();
    assert_eq!(ids(&late.found(&db, &live, "zqxtail", &opts(false)).matches), ["l1-late", "l3-u", "l3-a"], "a late item in its turn's place");
}

/// What a fork's rows hold of its ancestor changed: Codex rewrote an item before the fork's base
/// (its update ordinal moved, the ancestor's projection with it). The fork's own items did not
/// change, yet it is read from the history database and finds the item as it is now, as its
/// ancestor does.
#[test]
fn a_fork_whose_ancestor_changed_before_its_base_is_read_from_the_history_database() {
    let h = Home::new();
    let db = h.index();
    let main = r_main();
    h.history()
        .execute_batch(&format!(
            "UPDATE thread_items SET item_json = replace(item_json, '解析器', 'zqxprefix'), updated_at_ordinal = 55 WHERE item_id = 'u1' AND thread_id = '{main}';
             UPDATE thread_history_projection_state SET next_rollout_ordinal = 56 WHERE thread_id = '{main}';"
        ))
        .unwrap();
    for id in [r_main(), r_fork(), r_fork2()] {
        assert_eq!(ids(&h.found(&db, &id, "zqxprefix", &opts(false)).matches), ["u1"], "{id}");
        for query in ["解析器", "^"] {
            for scope in text_scopes() {
                assert_eq!(h.found(&db, &id, query, &scope), h.read_through(&db, &id, query, &scope), "{query:?} in {id}, {:?}", scope.roles);
            }
        }
    }
}

/// Codex's projection of a thread went back before the ordinal the index read to (the items past
/// it are still in the table): the rows hold items a read of the history database no longer
/// shows, so the thread is read from the history database.
#[test]
fn a_projection_behind_the_index_is_read_from_the_history_database() {
    let h = Home::new();
    let db = h.index();
    let live = r_live();
    let before = h.found(&db, &live, "^", &opts(false));
    h.history().execute("UPDATE thread_history_projection_state SET next_rollout_ordinal = 6 WHERE thread_id = ?1", [&live]).unwrap();
    for scope in text_scopes() {
        assert_eq!(h.found(&db, &live, "^", &scope), h.read_through(&db, &live, "^", &scope), "{:?} {:?}", scope.roles, scope.labels);
    }
    assert_eq!(ids(&h.found(&db, &live, "^", &opts(false)).matches), ["l1-u", "l1-a"]);
    assert!(before.count > 2, "the rows had the later items");
}

/// A scan of `targets` as comparable values: the batches, the match count, the threads unread.
fn scan_of(targets: &[ScanTarget], source: &CodexSearch, query: &str) -> (Vec<(String, usize, Vec<Match>)>, usize, usize) {
    let mut seen = Vec::new();
    let scan = scan_targets(query, targets, Some(source), &opts(false), 200, &|| false, &mut |b| seen.extend(b));
    (emitted(&seen), scan.matches, scan.unread)
}

/// S6 of `review-search-r1.md` (decision 18: a damaged thread does not stop a search): Codex's
/// projection of a thread at an extreme ordinal (the lowest an SQLite integer holds, the highest),
/// indexed so. Without the Tools scope the thread finds what a read of the history database finds
/// in it, and the thread next to it in the same batch is found as before.
#[test]
fn a_projection_at_an_extreme_ordinal_neither_stops_the_scan_nor_hides_the_next_thread() {
    for extreme in [i64::MIN, i64::MAX] {
        let h = Home::new();
        let live = r_live();
        h.history().execute("UPDATE thread_history_projection_state SET next_rollout_ordinal = ?1 WHERE thread_id = ?2", rusqlite::params![extreme, live]).unwrap();
        let db = h.index();
        for scope in text_scopes() {
            assert_eq!(h.found(&db, &live, "^", &scope), h.read_through(&db, &live, "^", &scope), "{extreme} {:?}", scope.roles);
        }
        let targets = [codex_target(&db, &live), codex_target(&db, &r_main())];
        let indexed = scan_of(&targets, &h.indexed(), "live|parser|^");
        assert_eq!(indexed, scan_of(&targets, &CodexSearch::new(h.codex.clone()), "live|parser|^"), "{extreme}");
        let main = SessionId::codex(&r_main()).row_key().to_string();
        assert!(indexed.0.iter().any(|(key, ..)| *key == main), "{extreme}: the thread next to it is found");
        assert_eq!(indexed.2, 0, "{extreme}");
    }
}

/// S7 of `review-search-r1.md`: an index the scan opens but cannot query (around a rebuild its
/// tables may be missing: the marks', the rows', all of them) is passed over. Every thread is read
/// from the history database: the same matches at the same addresses, none unread. Only a history
/// database that cannot be read counts its threads unread, with the index as without it.
#[test]
fn an_index_that_cannot_be_queried_is_passed_over_for_the_history_database() {
    let h = Home::new();
    let db = h.index();
    let targets: Vec<ScanTarget> = with_history().iter().map(|id| codex_target(&db, id)).collect();
    let query = "parser|answer|^";
    let direct = scan_of(&targets, &CodexSearch::new(h.codex.clone()), query);
    assert_eq!((direct.0.len(), direct.2), (targets.len(), 0));
    for (name, damage) in [("no marks", Some("DROP TABLE codex_history;")), ("no rows", Some("DROP TABLE messages;")), ("no tables", None)] {
        let path = h.sb.tmp.path().join(format!("index-{}.sqlite", name.replace(' ', "-")));
        match damage {
            Some(sql) => {
                rusqlite::Connection::open(h.sb.db_path()).unwrap().execute("VACUUM INTO ?1", [path.to_str().unwrap()]).unwrap();
                rusqlite::Connection::open(&path).unwrap().execute_batch(sql).unwrap();
            }
            None => std::fs::write(&path, b"").unwrap(),
        }
        let source = CodexSearch::new(h.codex.clone()).with_index(path);
        assert_eq!(scan_of(&targets, &source, query), direct, "{name}");
        for id in with_history() {
            for q in ["解析器", "^"] {
                assert_eq!(source.thread(&SessionId::codex(&id), &view(&db, &id), q, &opts(false)), Ok(h.read_through(&db, &id, q, &opts(false))), "{name}: {q:?} in {id}");
            }
        }
    }
    let lock = Locked::on(&h.codex.root().join("thread_history_1.sqlite"));
    let locked = scan_of(&targets, &h.indexed(), query);
    drop(lock);
    assert_eq!((locked.0.len(), locked.2), (0, targets.len()), "the history database locked: unread, index or not");
}

/// A thread the index has no rows of (not read yet; its rows cleared, as after `codex delete` or a
/// rebuild) is read from the history database. One the history database no longer has is counted
/// unread although the index still has its rows (S3).
#[test]
fn a_thread_the_index_lacks_is_read_from_the_history_database_and_one_codex_lost_is_unread() {
    let h = Home::new();
    let db = h.index();
    let main = SessionId::codex(&r_main());
    let fork = SessionId::codex(&r_fork());
    let index = rusqlite::Connection::open(h.sb.db_path()).unwrap();
    for id in [&main, &fork] {
        index.execute("DELETE FROM messages WHERE session_id = ?1", [id.row_key()]).unwrap();
        index.execute("DELETE FROM codex_history WHERE session_id = ?1", [id.row_key()]).unwrap();
    }
    for native in [r_main(), r_fork()] {
        for query in ["解析器", "parser|answer", "^"] {
            let found = h.found(&db, &native, query, &opts(false));
            assert!(found.count > 0, "{query:?} in {native}");
            assert_eq!(found, h.read_through(&db, &native, query, &opts(false)), "{query:?} in {native}");
        }
    }

    let h = Home::new();
    let db = h.index();
    let targets = [codex_target(&db, &r_live()), codex_target(&db, &r_main())];
    lose_live(&h);
    let mut seen = Vec::new();
    let scan = scan_targets("live|parser", &targets, Some(&h.indexed()), &opts(false), 200, &|| false, &mut |b| seen.extend(b));
    assert_eq!((keys(&seen), scan.unread), (vec![main.row_key().to_string()], 1));
    assert_eq!(h.indexed().thread(&SessionId::codex(&r_live()), &view(&db, &r_live()), "live", &opts(false)).unwrap_err(), Unreadable::Gone);
}

// ---- R4: how long a scan of real threads takes -------------------------------------------------

/// Bytes this process read from disk so far (what the OS cache did not have).
fn disk_read_bytes() -> u64 {
    // SAFETY: a zeroed plain struct the call fills in
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t) };
    assert_eq!(rc, 0);
    info.ri_diskio_bytesread
}

/// Not a behavior test: prints how long scans of real Codex threads take (R4 of
/// `conversation-search.md`), as the app runs them (newest first, first match kept, 200 sessions
/// at most, the index's rows without the Tools scope), and how much they read from disk.
/// `ASM_BENCH_DB=<index> ASM_BENCH_CODEX=<Codex home> cargo test --release -p agent-session-core
/// --test codex_search real_codex_scan_timings -- --ignored --nocapture`. `ASM_BENCH_REGEX`:
/// queries (`|`-free ones comma-separated); `ASM_BENCH_RUNS` (3); `ASM_BENCH_TIERS`: `1` one
/// connection on one thread, `2` a connection per rayon worker (`1,2`); `ASM_BENCH_PAGE`: items a
/// page; `ASM_BENCH_MODES`: `text`, `regex`, `tools`, `cancel` (all); `ASM_BENCH_SOURCE=history`:
/// read every thread from the history database (the scan before decision 19). `first` is when the
/// scan hands over its first batch (`emit`), before the app's channel and frame; `conns` the sets
/// of connections it opened. For a first read, point `ASM_BENCH_CODEX` (and `ASM_BENCH_DB`) at
/// fresh APFS clones (`cp -c`): the OS caches a file's pages per file, so a clone's are not cached.
#[test]
#[ignore]
fn real_codex_scan_timings() {
    let db = Db::open_read_only(Path::new(&std::env::var("ASM_BENCH_DB").expect("ASM_BENCH_DB points to an index"))).unwrap();
    let codex = CodexDir::new(std::env::var("ASM_BENCH_CODEX").expect("ASM_BENCH_CODEX points to a Codex home"));
    let env = |name: &str, default: &str| std::env::var(name).unwrap_or_else(|_| default.to_string());
    let queries = env("ASM_BENCH_REGEX", "解析器,session table,cargo test,zqxnothing");
    let runs: usize = env("ASM_BENCH_RUNS", "3").parse().unwrap();
    let tiers = env("ASM_BENCH_TIERS", "1,2");
    let modes = env("ASM_BENCH_MODES", "text,regex,tools,cancel");
    let page: usize = env("ASM_BENCH_PAGE", &agent_session_core::search::codex::PAGE.to_string()).parse().unwrap();
    let source = match env("ASM_BENCH_SOURCE", "index").as_str() {
        "history" => CodexSearch { page, ..CodexSearch::new(codex) },
        _ => CodexSearch { page, ..CodexSearch::new(codex).with_index(std::env::var("ASM_BENCH_DB").unwrap().into()) },
    };
    let sessions = db.list_sessions(&agent_session_core::index::ListFilter { order: agent_session_core::index::Order::UpdatedDesc, ..Default::default() }).unwrap();
    let targets: Vec<ScanTarget> = sessions
        .iter()
        .filter_map(|s| Some(ScanTarget::Codex { session_id: s.id.clone(), view: s.history_view()?, updated_at: s.updated_at }))
        .collect();
    println!("{} Codex threads read from the history database; {page} items a page; index {}", targets.len(), source.index.is_some());
    let app = |tool: bool| RegexOptions { roles: RoleSet { user: true, assistant: true, tool }, labels: Vec::new(), case_sensitive: false, context: 120, limit: usize::MAX };
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    for query in queries.split(',') {
        if modes.contains("text") {
            let fts = FtsQuery {
                text: query.into(),
                roles: FtsRoles::both(),
                project: None,
                since_ms: None,
                sessions: Some(targets.iter().map(|t| match t { ScanTarget::Codex { session_id, .. } => session_id.clone(), _ => unreachable!() }).collect()),
                provider: None,
                limit: 200,
            };
            for run in 0..runs {
                let (disk, t0) = (disk_read_bytes(), std::time::Instant::now());
                let out = fts::search(&db, &fts).unwrap();
                let done = t0.elapsed();
                println!("{query:>14} text      run {run}: first {:8.1} ms  done {:8.1} ms  {:4} sessions {:6} matches  disk {:7.1} MB", ms(done), ms(done), out.total_sessions, out.total_matches, (disk_read_bytes() - disk) as f64 / 1e6);
            }
        }
        for (mode, tool) in [("regex", false), ("tools", true)] {
            if !modes.split(',').any(|m| m == mode) {
                continue;
            }
            for tier in tiers.split(',') {
                let threads = if tier == "1" { 1 } else { 0 };
                let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
                for run in 0..runs {
                    let (disk, t0) = (disk_read_bytes(), std::time::Instant::now());
                    let mut first = None;
                    let scan = pool.install(|| scan_targets(query, &targets, Some(&source), &app(tool), 200, &|| false, &mut |_| { first.get_or_insert(t0.elapsed()); }));
                    let done = t0.elapsed();
                    println!(
                        "{query:>14} {mode:<6} 档{tier} run {run}: first {:8.1} ms  done {:8.1} ms  {:4} sessions {:6} matches  disk {:7.1} MB  unread {}  conns {}{}",
                        first.map_or(f64::NAN, ms),
                        ms(done),
                        scan.sessions,
                        scan.matches,
                        (disk_read_bytes() - disk) as f64 / 1e6,
                        scan.unread,
                        scan.codex_connections,
                        if scan.truncated { "  (cap)" } else { "" }
                    );
                }
            }
        }
        if modes.contains("cancel") {
            // superseded 100 ms into a scan with the Tools scope: how long until it returns
            let stop = std::sync::atomic::AtomicBool::new(false);
            let t0 = std::time::Instant::now();
            let stopped = std::sync::Mutex::new(None);
            std::thread::scope(|s| {
                s.spawn(|| {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    stop.store(true, Ordering::SeqCst);
                    *stopped.lock().unwrap() = Some(std::time::Instant::now());
                });
                let scan = scan_targets(query, &targets, Some(&source), &app(true), 200, &|| stop.load(Ordering::SeqCst), &mut |_| {});
                let back = stopped.lock().unwrap().map(|at| at.elapsed());
                println!("{query:>14} cancel: returned {:8.1} ms after it began, {:6.1} ms after the new search (cancelled {})", ms(t0.elapsed()), back.map_or(f64::NAN, ms), scan.cancelled);
            });
        }
    }
}

/// Not a behavior test: on real data, which sessions a scan without the Tools scope finds and
/// which the index's full-text search finds, per source, for single-word queries
/// (`ASM_BENCH_REGEX`, comma-separated). A scan reads thinking too, the app's text mode does not:
/// a Codex thread's matches are also counted without its reasoning, to tell the two apart.
/// `ASM_BENCH_DB`, `ASM_BENCH_CODEX` as for `real_codex_scan_timings` (Claude's transcripts are
/// the index rows' record files). Prints the sessions only one side finds, and the Codex threads
/// whose matches in the index's rows (decision 19) are not those of the history database.
#[test]
#[ignore]
fn real_scan_and_index_find_the_same_sessions() {
    use std::collections::BTreeMap;
    let db = Db::open_read_only(Path::new(&std::env::var("ASM_BENCH_DB").expect("ASM_BENCH_DB points to an index"))).unwrap();
    let codex = CodexDir::new(std::env::var("ASM_BENCH_CODEX").expect("ASM_BENCH_CODEX points to a Codex home"));
    let queries = std::env::var("ASM_BENCH_REGEX").unwrap_or_else(|_| "解析器,搜索,parser,worktree,Compiling".into());
    let sessions = db.list_sessions(&agent_session_core::index::ListFilter { order: agent_session_core::index::Order::UpdatedDesc, ..Default::default() }).unwrap();
    let threads: Vec<(SessionId, HistoryView)> = sessions.iter().filter_map(|s| Some((s.id.clone(), s.history_view()?))).collect();
    // the transcripts the app scans: each Claude row's record file, as the table hands it over
    let files: Vec<ScanTarget> = sessions
        .iter()
        .filter(|s| s.id.provider() == Provider::Claude)
        .filter_map(|s| {
            let path = s.locator().record_file()?.to_path_buf();
            Some(ScanTarget::Transcript(agent_session_core::claude::discover::TranscriptFile {
                favorite: false,
                encoded_dir: s.encoded_dir.clone().unwrap_or_default(),
                session_id: s.id.native().to_string(),
                agent: String::new(),
                path,
                size: 0,
                mtime_ms: s.updated_at,
                mtime_ns: 0,
                inode: 0,
            }))
        })
        .collect();
    let no_tools = opts(false);
    let indexed = CodexSearch::new(codex.clone()).with_index(std::env::var("ASM_BENCH_DB").unwrap().into());
    for query in queries.split(',') {
        let fts_of = |provider: Provider| -> BTreeMap<String, u32> {
            let q = FtsQuery { text: query.into(), roles: FtsRoles::both(), project: None, since_ms: None, sessions: None, provider: Some(provider), limit: usize::MAX };
            fts::search_sessions(&db, &q).unwrap().into_iter().map(|h| (h.session_id.row_key().to_string(), h.count)).collect()
        };
        // Codex: every match of each thread, with and without its reasoning; the index's rows
        // (decision 19) find the same matches as the history database
        let mut scan = BTreeMap::new();
        let mut scan_text = BTreeMap::new();
        let mut unread = 0;
        let mut rows_differ = Vec::new();
        for (id, view) in &threads {
            let found = search_thread(&codex, view, query, &no_tools);
            if indexed.thread(id, view, query, &no_tools) != found {
                rows_differ.push(id.row_key().to_string());
            }
            match found {
                Ok(found) => {
                    let text = found.matches.iter().filter(|m| m.detail != "thinking").count();
                    if found.count > 0 {
                        scan.insert(id.row_key().to_string(), found.count);
                    }
                    if text > 0 {
                        scan_text.insert(id.row_key().to_string(), text);
                    }
                }
                Err(_) => unread += 1,
            }
        }
        let fts = fts_of(Provider::Codex);
        let only = |a: &BTreeMap<String, usize>, b: &BTreeMap<String, u32>| a.keys().filter(|k| !b.contains_key(*k)).cloned().collect::<Vec<_>>();
        let counts_differ: Vec<String> = scan_text.iter().filter(|(k, n)| fts.get(*k).is_some_and(|f| *f as usize != **n)).map(|(k, n)| format!("{k}: scan {n} index {}", fts[k])).collect();
        println!(
            "{query:>10} Codex: index {} sessions / {} matches; scan {} sessions / {} matches ({} / {} without thinking); unread {unread}",
            fts.len(),
            fts.values().sum::<u32>(),
            scan.len(),
            scan.values().sum::<usize>(),
            scan_text.len(),
            scan_text.values().sum::<usize>()
        );
        println!("{:>10}   scan only (without thinking): {:?}", "", only(&scan_text, &fts));
        println!("{:>10}   index only: {:?}", "", fts.keys().filter(|k| !scan_text.contains_key(*k)).collect::<Vec<_>>());
        println!("{:>10}   thinking only: {:?}", "", scan.keys().filter(|k| !scan_text.contains_key(*k)).collect::<Vec<_>>());
        println!("{:>10}   counts differ: {counts_differ:?}", "");
        println!("{:>10}   the index's rows and the history database differ: {} {:?}", "", rows_differ.len(), rows_differ.iter().take(12).collect::<Vec<_>>());

        // Claude: the transcripts' scan as the app runs it (first match kept, all counted)
        let mut claude_scan = BTreeMap::new();
        let mut thinking_first = Vec::new();
        scan_targets(query, &files, None, &no_tools, usize::MAX, &|| false, &mut |batch| {
            for f in batch {
                if f.matches.first().is_some_and(|m| m.detail == "thinking") {
                    thinking_first.push(f.session_id.row_key().to_string());
                }
                claude_scan.insert(f.session_id.row_key().to_string(), f.match_count);
            }
        });
        let fts = fts_of(Provider::Claude);
        println!("{query:>10} Claude: index {} sessions / {} matches; scan {} sessions / {} matches", fts.len(), fts.values().sum::<u32>(), claude_scan.len(), claude_scan.values().sum::<usize>());
        let scan_only = only(&claude_scan, &fts);
        println!("{:>10}   scan only: {} {:?}", "", scan_only.len(), scan_only.iter().take(12).collect::<Vec<_>>());
        println!("{:>10}     of them, first match in thinking: {}", "", scan_only.iter().filter(|k| thinking_first.contains(k)).count());
        let index_only: Vec<&String> = fts.keys().filter(|k| !claude_scan.contains_key(*k)).collect();
        println!("{:>10}   index only: {} {:?}", "", index_only.len(), index_only.iter().take(12).collect::<Vec<_>>());
    }
}

// ---- the CLI answers from Claude's sessions only (decision 16) ---------------------------------

fn asm_with(sb: &Sandbox, codex: &Path, db: &Path) -> assert_cmd::Command {
    let mut cmd = assert_cmd::Command::cargo_bin("asm").unwrap();
    cmd.env("ASM_CLAUDE_DIR", sb.root())
        .env("ASM_CODEX_DIR", codex)
        .env("ASM_DB", db)
        .env("TZ", "UTC")
        .env("NO_COLOR", "1")
        .env_remove("CODEX_SQLITE_HOME")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CLAUDE_CODE_SESSION_ID");
    cmd
}

/// With Codex threads' text in the index (prompts and replies that have the queried words), `asm
/// search` prints what it prints without them, in both engines and as JSON.
#[test]
fn asm_search_answers_as_without_codex_threads_in_the_index() {
    let h = Home::new();
    let with = h.sb.tmp.path().join("with/index.sqlite");
    let without = h.sb.tmp.path().join("without/index.sqlite");
    let none = h.sb.tmp.path().join("no-codex");
    for args in [
        vec!["search", "parser", "--include-self", "-d", "0"],
        vec!["search", "解析器", "-d", "0"],
        vec!["search", "tests", "--in", "all", "-d", "0"],
        vec!["search", "cargo", "--in", "tool", "-d", "0"],
        vec!["search", "parser|answer", "--json", "-d", "0"],
        vec!["search-old", "parser"],
        vec!["search-old", "--index", "parser"],
    ] {
        let a = asm_with(&h.sb, h.codex.root(), &with).args(&args).output().unwrap();
        let z = asm_with(&h.sb, &none, &without).args(&args).output().unwrap();
        let timing = regex::Regex::new(r#"\(\d+(\.\d+)? ?m?s\)|\d+\.\d+s\b|"(elapsed|took)[a-z_]*": ?[0-9.]+"#).unwrap();
        let norm = |out: &std::process::Output, db: &Path| {
            let text = String::from_utf8_lossy(&out.stdout).replace(&db.display().to_string(), "<DB>");
            timing.replace_all(&text, "<T>").into_owned()
        };
        assert_eq!((a.status.code(), norm(&a, &with)), (z.status.code(), norm(&z, &without)), "{args:?}");
    }
    let db = Db::open(&with).unwrap();
    assert!(db.stats_for(Some(Provider::Codex)).unwrap().messages > 0, "the index has the Codex threads' text");
}
