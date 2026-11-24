//! Codex conversations from Codex's thread history database (plan
//! `2026-11-23-codex-integration`, P2 `conversation-search.md`): the reader's turns and cards,
//! forks and their missing parts, what cannot be read and why, the index's message rows with
//! their logical addresses, incremental reading by projection ordinal, changed files, the export,
//! and R1: the index, the reading and the export point to the same content.
//!
//! The fixture is `tests/fixtures/codex_history` (`gen_fixtures.py`, `codex_history_main`).

mod common;

use agent_session_core::codex::CodexDir;
use agent_session_core::codex::conversation::{read_conversation, read_transcript};
use agent_session_core::index::{CodexScanReport, Db, HistoryScan, Indexer, ScanReport};
use agent_session_core::model::{
    ConvItem, Conversation, HistoryGap, HistorySegment, HistoryView, HitPlace, MessageAt, MessageRow, Part, Provider, Reader, SessionId,
    SessionSummary, StepKind, TextKind, Turn, TurnEnd, Unreadable,
};
use agent_session_core::search::Matcher;
use agent_session_core::search::fts::{self, FtsQuery, FtsRoles};
use agent_session_core::search::regex::ToolLineKind;
use agent_session_core::session::files_touched;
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
fn r_nohist() -> String { rid(0x48) }
fn r_live() -> String { rid(0x49) }
fn r_gone() -> String { rid(0x98) }

/// The threads with turns in the history database.
const WITH_HISTORY: usize = 8;

struct Home {
    sb: Sandbox,
    codex: CodexDir,
}

impl Home {
    fn new() -> Home {
        Home::of("codex_history")
    }

    fn of(fixture: &str) -> Home {
        let sb = sandbox();
        let codex = codex_copy(fixture, &sb.tmp.path().join("codex"));
        Home { sb, codex }
    }

    fn indexer(&self) -> Indexer {
        Indexer::new(self.sb.claude.clone(), None).with_codex(self.codex.clone())
    }

    /// The index on disk, scanned once.
    fn index(&self) -> Db {
        let mut db = Db::open(&self.sb.db_path()).unwrap();
        self.scan(&mut db);
        db
    }

    fn scan(&self, db: &mut Db) -> ScanReport {
        self.indexer().scan(db, &mut |_| {}).unwrap()
    }

    fn codex_scan(&self, db: &mut Db) -> CodexScanReport {
        self.scan(db).codex.unwrap()
    }

    /// A new index of the data as it is now: a full read of every thread.
    fn fresh(&self) -> Db {
        let mut db = Db::open_in_memory().unwrap();
        self.scan(&mut db);
        db
    }

    /// Codex's history database, writable: the tests play Codex.
    fn history(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.codex.root().join("thread_history_1.sqlite")).unwrap()
    }

    fn read(&self, db: &Db, native: &str, matcher: Option<&Matcher>) -> Conversation {
        read_conversation(&self.codex, &view(db, native), matcher).unwrap()
    }
}

fn codex(native: &str) -> SessionId {
    SessionId::codex(native)
}

fn row(db: &Db, native: &str) -> SessionSummary {
    db.session(&codex(native)).unwrap().unwrap_or_else(|| panic!("no row for {native}"))
}

fn view(db: &Db, native: &str) -> HistoryView {
    row(db, native).history_view().unwrap_or_else(|| panic!("{native} is not read from the history database"))
}

fn messages(db: &Db, native: &str) -> Vec<MessageRow> {
    db.messages(&codex(native)).unwrap()
}

/// (kind, item id) of a thread's rows, in reading order.
fn kinds(db: &Db, native: &str) -> Vec<(TextKind, String)> {
    messages(db, native)
        .into_iter()
        .map(|m| match m.at {
            MessageAt::Item(a) => (m.kind, a.item_id),
            MessageAt::Offset => panic!("a Codex row with a byte offset: {m:?}"),
        })
        .collect()
}

/// The facts of a row that come from its conversation.
fn facts(db: &Db, native: &str) -> (u32, String, Option<String>, Vec<String>) {
    let s = row(db, native);
    (s.user_msg_count, s.first_prompt.clone(), s.last_prompt.clone(), files_touched(&s))
}

fn turns(conv: &Conversation) -> Vec<&Turn> {
    conv.items.iter().filter_map(|i| match i { ConvItem::Turn(t) => Some(t), ConvItem::Compact(_) => None }).collect()
}

fn end(t: &Turn) -> String {
    match &t.end {
        TurnEnd::Completed => "completed".into(),
        TurnEnd::NoReply => "no reply".into(),
        TurnEnd::Interrupted { .. } => "interrupted".into(),
        TurnEnd::ApiError { text, .. } => format!("failed: {text}"),
        TurnEnd::InProgress => "in progress".into(),
    }
}

/// One line per card: its label and prompt, the kinds of its steps, its reply and how it ended.
fn shape(conv: &Conversation) -> Vec<String> {
    conv.items
        .iter()
        .map(|item| {
            let ConvItem::Turn(t) = item else { return "compaction".to_string() };
            let label = match t.number {
                Some(n) => format!("#{n} {:?}", t.prompt.text),
                None => format!("AUTO {}", t.origin.as_deref().unwrap_or("")),
            };
            let steps: Vec<String> = t
                .steps
                .iter()
                .map(|s| match &s.kind {
                    StepKind::Thinking(_) => "think".to_string(),
                    StepKind::Text(_) => "text".to_string(),
                    StepKind::Tool(call) => format!("tool:{}", call.name),
                })
                .collect();
            let reply = t.reply.as_ref().map_or("-".to_string(), |r| format!("{:?}", r.text.text));
            format!("{label} [{}] -> {reply} {}", steps.join(", "), end(t))
        })
        .collect()
}

/// The text shown at a place of a conversation.
fn text_at(conv: &Conversation, place: &HitPlace) -> String {
    let ConvItem::Turn(t) = &conv.items[place.item] else { return String::new() };
    match place.part {
        Part::Prompt => t.prompt.text.clone(),
        Part::Reply => t.reply.as_ref().unwrap().text.text.clone(),
        Part::Step(i) => match &t.steps[i].kind {
            StepKind::Text(m) | StepKind::Thinking(m) => m.text.clone(),
            StepKind::Tool(call) => call.arg.clone(),
        },
        Part::Summary => String::new(),
    }
}

/// The bodies of an export's `<role>` blocks, in order (not the `status="missing"` ones).
fn bodies(export: &str, role: &str) -> Vec<String> {
    let re = regex::Regex::new(&format!("(?s)<{role}>\n(.*?)\n</{role}>")).unwrap();
    re.captures_iter(export).map(|c| c[1].to_string()).collect()
}

fn tool<'a>(t: &'a Turn, step: usize) -> &'a agent_session_core::model::ToolCall {
    match &t.steps[step].kind {
        StepKind::Tool(call) => call,
        other => panic!("step {step} is no tool call: {other:?}"),
    }
}

fn field<'a>(call: &'a agent_session_core::model::ToolCall, key: &str) -> Option<&'a str> {
    call.input.iter().find(|l| matches!(&l.kind, ToolLineKind::Field(k) if k == key)).map(|l| l.text.text.as_str())
}

const FIX: &str = "Fix the 解析器 bug in parser.rs";
const FIXED: &str = r#"Fixed the 解析器 bug: "quoted" and \back\slash"#;

// ---- the reader: turns, cards, status --------------------------------------------------------

/// Each user input opens a numbered turn, the same sentence typed twice included; a Codex turn
/// without one is an automatic card; a compaction is a marker and the turn goes on after it in
/// a card of its own. A Codex turn's status is on its last card.
#[test]
fn turns_are_numbered_by_user_input_and_a_turn_without_one_is_an_automatic_card() {
    let h = Home::new();
    let db = h.index();
    let conv = h.read(&db, &r_main(), None);
    let tools6 = "tool:commandExecution, tool:commandExecution, tool:commandExecution, tool:fileChange, tool:fileChange, tool:commandExecution";
    assert_eq!(
        shape(&conv),
        [
            format!("#1 {FIX:?} [think, text, {tools6}] -> {FIXED:?} completed"),
            r#"#2 "run the tests" [tool:commandExecution] -> - no reply"#.to_string(),
            r#"#3 "run the tests" [tool:search_issues, tool:webSearch] -> "Tests pass now." completed"#.to_string(),
            r#"AUTO automatic [tool:collabAgentToolCall, tool:subAgentActivity] -> "Spawned a helper." completed"#.to_string(),
            r#"#4 "summarize everything" [] -> - no reply"#.to_string(),
            "compaction".to_string(),
            r#"AUTO continued [text, tool:plan, tool:imageView, tool:sleep, tool:futureThing, tool:commandExecution, tool:reasoning] -> "Summary done." completed"#.to_string(),
            r#"#5 "start a long job" [tool:commandExecution] -> - interrupted"#.to_string(),
            r#"#6 "try again" [] -> - failed: You have hit your usage limit."#.to_string(),
            "AUTO automatic [] -> - interrupted".to_string(),
            r#"#7 "last question" [text] -> - no reply"#.to_string(),
            r#"#8 "still running" [think] -> - in progress"#.to_string(),
        ]
    );
    let t1 = turns(&conv)[0];
    let attached: Vec<&str> = t1.attachments.iter().map(|a| a.kind.as_str()).collect();
    assert_eq!(attached, ["skill herdr", "image"], "a skill and an image go with the prompt, not into its text");
    assert_eq!((conv.history_only, conv.skipped_lines), (false, 1), "one item whose JSON could not be read");
    let reading = conv.codex.as_ref().unwrap();
    assert_eq!((reading.own_from, &reading.gap), (0, &None));
}

/// Tool items keep their own fields; two calls that ran at once keep the order Codex recorded
/// them in (the later one finished first), each with its own output.
#[test]
fn tool_items_keep_their_fields_and_parallel_results_stay_with_their_calls() {
    let h = Home::new();
    let db = h.index();
    let conv = h.read(&db, &r_main(), None);
    let all = turns(&conv);
    let t1 = all[0];
    let rg = tool(t1, 2);
    assert_eq!((rg.arg.as_str(), field(rg, "cwd")), (r#"rg -n "fn parse" src"#, Some("/Users/me/Code/alpha")));
    assert!(rg.input.iter().any(|l| l.kind == ToolLineKind::Command && l.text.text == r#"rg -n "fn parse" src"#), "{:?}", rg.input);
    let (b, a) = (tool(t1, 3), tool(t1, 4));
    assert_eq!((b.arg.as_str(), b.result.as_ref().unwrap().output.text.as_str()), ("cat b.txt", "contents of b"));
    assert_eq!((a.arg.as_str(), a.result.as_ref().unwrap().output.text.as_str()), ("cat a.txt", "contents of a"));
    let change = tool(t1, 5);
    assert_eq!(change.arg, "/Users/me/Code/alpha/src/parser.rs, /Users/me/Code/alpha/src/new.rs");
    assert!(change.result.as_ref().unwrap().output.text.contains("+new"), "the diff is the change's output");
    assert!(!change.result.as_ref().unwrap().is_error);
    assert!(tool(t1, 6).result.as_ref().unwrap().is_error, "a failed file change");

    let failed = tool(all[1], 0);
    assert_eq!(failed.arg, "cargo test");
    assert!(failed.result.as_ref().unwrap().is_error && failed.result.as_ref().unwrap().output.text.contains("1 test failed"));

    let mcp = tool(all[2], 0);
    assert_eq!((mcp.name.as_str(), field(mcp, "server"), mcp.arg.as_str()), ("search_issues", Some("github"), "parser bug"));
    assert_eq!(mcp.result.as_ref().unwrap().output.text, "issue #7: parser bug");
    let web = tool(all[2], 1);
    assert_eq!(web.arg, "rust parser crates");
    assert!(web.result.as_ref().unwrap().output.text.contains("https://crates.io/crates/nom"));

    let collab = tool(all[3], 0);
    assert_eq!((collab.arg.as_str(), field(collab, "prompt")), ("spawn_agent", Some("check the docs")));
    assert_eq!(field(collab, "receiverThreadIds"), Some(r_spawn().as_str()), "the thread it reached, to go to");
    let activity = tool(all[3], 1);
    assert_eq!((activity.arg.as_str(), field(activity, "agentThreadId")), ("started /root/docs", Some(r_spawn().as_str())));

    let after = all[5];
    let plan = tool(after, 1);
    assert_eq!((plan.arg.as_str(), plan.result.as_ref().unwrap().output.text.as_str()), ("# Plan", "# Plan\n1. read\n2. write"));
    assert_eq!((tool(after, 2).arg.as_str(), tool(after, 3).arg.as_str()), ("/tmp/shot-2.png", "2500 ms"));
    // the late command of turn 5, recorded after turn 6 began, is in its own turn
    assert_eq!(tool(all[6], 0).arg, "sleep 100");
}

/// What the reader does not know, or cannot read, it still shows: an unknown item type by its
/// name and the text in it, a field no JSON reader holds as that field unknown, an item whose
/// JSON is damaged by its type (and counted). The thread is read all the same.
#[test]
fn unknown_types_and_damaged_items_degrade_to_their_type_and_readable_text() {
    let h = Home::new();
    let db = h.index();
    let conv = h.read(&db, &r_main(), None);
    let after = turns(&conv)[5];
    let future = tool(after, 4);
    assert_eq!((future.name.as_str(), future.arg.as_str()), ("futureThing", "a text nobody knows"));
    let texts: Vec<&str> = future.input.iter().map(|l| l.text.text.as_str()).collect();
    assert!(texts.contains(&"a text nobody knows") && texts.contains(&"deeper text"), "{texts:?}");
    let wide = tool(after, 5);
    assert_eq!((wide.arg.as_str(), wide.result.as_ref().unwrap().output.text.as_str()), ("echo wide", "wide"));
    assert!(!wide.result.as_ref().unwrap().is_error, "an exit code no reader holds is not known, not a failure");
    let broken = tool(after, 6);
    assert_eq!((broken.name.as_str(), broken.arg.as_str()), ("reasoning", ""));
    assert_eq!(field(broken, "item_json"), Some("{not json"));
}

/// The matcher's hits are marked where they are shown, and every item's logical address leads
/// to the card and part that show it: what a hit of the index resolves through.
#[test]
fn hits_and_item_addresses_resolve_to_cards_and_parts() {
    let h = Home::new();
    let db = h.index();
    let matcher = Matcher::words("解析器").unwrap();
    let conv = h.read(&db, &r_main(), Some(&matcher));
    assert_eq!(conv.hit_places(), [HitPlace { item: 0, part: Part::Prompt }, HitPlace { item: 0, part: Part::Reply }]);
    let reading = conv.codex.as_ref().unwrap();
    let place = |item: &str| reading.anchors.iter().find(|a| a.item_id == item).unwrap_or_else(|| panic!("no anchor for {item}")).place.clone();
    assert_eq!(place("u1"), Some(HitPlace { item: 0, part: Part::Prompt }));
    assert_eq!(place("r1"), Some(HitPlace { item: 0, part: Part::Step(0) }));
    assert_eq!(place("r1-empty"), None, "a reasoning item with no summary shows nowhere");
    assert_eq!(place("a1-progress"), Some(HitPlace { item: 0, part: Part::Step(1) }));
    assert_eq!(place("a1"), Some(HitPlace { item: 0, part: Part::Reply }));
    assert_eq!(place("u3"), Some(HitPlace { item: 2, part: Part::Prompt }));
    assert_eq!(place("compact-1"), Some(HitPlace { item: 5, part: Part::Summary }));
    assert_eq!(place("cmd-late"), Some(HitPlace { item: 7, part: Part::Step(0) }));
    assert!(reading.anchors.iter().all(|a| a.turn_id.starts_with('t')));
}

// ---- forks ---------------------------------------------------------------------------------

/// A fork's conversation starts with its parent's items before the point it was forked at,
/// then has its own; a fork of a fork follows the chain up.
#[test]
fn a_fork_reads_its_ancestors_items_before_its_base_then_its_own() {
    let h = Home::new();
    let db = h.index();
    let main3 = [
        format!("#1 {FIX:?}"),
        r#"#2 "run the tests""#.to_string(),
        r#"#3 "run the tests""#.to_string(),
    ];
    let labels = |conv: &Conversation| -> Vec<String> { shape(conv).into_iter().map(|s| s.split(" [").next().unwrap().to_string()).collect() };

    let fork = h.read(&db, &r_fork(), None);
    let mut expected: Vec<String> = main3.to_vec();
    expected.push(r#"#4 "fork: try another approach""#.into());
    assert_eq!(labels(&fork), expected);
    assert_eq!(view(&db, &r_fork()).prefix, [HistorySegment { thread: r_main(), below: 22 }]);
    let reading = fork.codex.as_ref().unwrap();
    assert_eq!((reading.own_from, &reading.gap), (3, &None));

    let fork2 = h.read(&db, &r_fork2(), None);
    expected.push(r#"#5 "fork of the fork""#.into());
    assert_eq!(labels(&fork2), expected);
    assert_eq!(view(&db, &r_fork2()).prefix, [HistorySegment { thread: r_main(), below: 22 }, HistorySegment { thread: r_fork(), below: 26 }]);
    assert_eq!(fork2.codex.as_ref().unwrap().own_from, 4);
}

/// A parent the history database does not have leaves a gap at the start, and the fork's own
/// turns still show; forks forked from each other are followed once round and the loop noted.
#[test]
fn a_missing_parent_or_a_loop_of_forks_is_a_gap_before_the_own_turns() {
    let h = Home::new();
    let db = h.index();
    let orphan = h.read(&db, &r_orphan(), None);
    assert_eq!(shape(&orphan), [r#"#1 "orphan question" [] -> "Orphan answer." completed"#]);
    assert_eq!(orphan.codex.as_ref().unwrap().gap, Some(HistoryGap::Missing { thread: r_gone() }));
    assert_eq!(view(&db, &r_orphan()).gap, Some(HistoryGap::Missing { thread: r_gone() }));

    let looped = h.read(&db, &r_loop_a(), None);
    assert_eq!(shape(&looped), [r#"#1 "loop b prompt" [] -> "Loop b answer." completed"#, r#"#2 "loop a prompt" [] -> "Loop a answer." completed"#]);
    let reading = looped.codex.as_ref().unwrap();
    assert_eq!((reading.own_from, &reading.gap), (1, &Some(HistoryGap::Cycle { thread: r_loop_a() })));
    // each side of the loop is followed once round from where it stands
    let other = view(&db, &r_loop_b());
    assert_eq!((other.prefix, other.gap), (vec![HistorySegment { thread: r_loop_a(), below: 20 }], Some(HistoryGap::Cycle { thread: r_loop_b() })));
}

/// A subagent spawned with a copy of its parent's context is forked without a base: the copy is
/// in its own rollout, not in the history database, so there is no prefix and no gap.
#[test]
fn a_subagent_spawned_with_its_parent_s_context_has_no_prefix() {
    let h = Home::new();
    let db = h.index();
    let s = row(&db, &r_spawn());
    let t = s.codex.as_ref().unwrap();
    assert_eq!((t.forked_from.as_deref(), t.fork_base), (Some(r_main().as_str()), None));
    let conv = h.read(&db, &r_spawn(), None);
    assert_eq!(shape(&conv), [r#"AUTO automatic [] -> "Docs checked." completed"#]);
    assert_eq!((conv.codex.as_ref().unwrap().own_from, &conv.codex.as_ref().unwrap().gap), (0, &None));
}

// ---- what can be read, and why not ---------------------------------------------------------

/// The locator gives the Codex reader to rows the history database has; the others say why
/// their conversation cannot be read.
#[test]
fn codex_rows_in_the_history_database_get_the_codex_reader_and_the_others_a_reason() {
    let h = Home::new();
    let db = h.index();
    let main = row(&db, &r_main());
    assert_eq!((main.locator().reader(), main.locator().unreadable()), (Reader::CodexHistory, None));
    assert_eq!(main.history_view(), Some(HistoryView { thread: r_main(), prefix: Vec::new(), gap: None }));
    let only_state = row(&db, &r_nohist());
    assert_eq!((only_state.locator().reader(), only_state.locator().unreadable()), (Reader::Unsupported, Some(Unreadable::NotInHistory)));
    assert_eq!(only_state.history_view(), None);
    assert!(Unreadable::NotInHistory.reason().contains("history database"), "{}", Unreadable::NotInHistory.reason());

    // a thread Codex deleted: only its prompts in history.jsonl are left
    let p1 = Home::of("codex");
    let p1_db = p1.index();
    let deleted = row(&p1_db, &format!("019a{:04x}-c0de-7000-8000-{:012x}", 20, 20));
    assert_eq!((deleted.locator().reader(), deleted.locator().unreadable()), (Reader::Unsupported, Some(Unreadable::Deleted)));
}

/// Reading a thread the history database no longer has, or a home without one, fails with the
/// reason, not with an empty conversation.
#[test]
fn reading_what_is_not_there_gives_the_reason() {
    let h = Home::new();
    let missing = HistoryView { thread: rid(0x77), prefix: Vec::new(), gap: None };
    assert_eq!(read_conversation(&h.codex, &missing, None).unwrap_err(), Unreadable::Gone);
    assert_eq!(read_transcript(&h.codex, &missing).unwrap_err(), Unreadable::Gone);
    let old = Home::of("codex_minimal");
    assert_eq!(read_conversation(&old.codex, &missing, None).unwrap_err(), Unreadable::NoDatabase);
    for why in [Unreadable::Gone, Unreadable::NoDatabase, Unreadable::Deleted] {
        assert!(!why.reason().is_empty());
    }
}

/// A history database without a column this version reads (a Codex of another version) is not
/// read: the reader says which column, and a scan keeps every thread's rows and says why.
#[test]
fn a_history_database_of_another_layout_is_not_read() {
    let h = Home::new();
    let mut db = h.index();
    let before = messages(&db, &r_main());
    h.history()
        .execute_batch(
            "DROP INDEX IF EXISTS idx_thread_items_updated_page;
             ALTER TABLE thread_items DROP COLUMN updated_at_ordinal;
             UPDATE thread_history_projection_state SET next_rollout_ordinal = next_rollout_ordinal + 1;",
        )
        .unwrap();
    match read_conversation(&h.codex, &view(&db, &r_main()), None).unwrap_err() {
        Unreadable::Unrecognized(missing) => assert!(missing.contains("thread_items.updated_at_ordinal"), "{missing}"),
        other => panic!("{other:?}"),
    }
    let report = h.codex_scan(&mut db).conversations;
    assert!(report.unread.as_deref().is_some_and(|why| why.contains("thread_items.updated_at_ordinal")), "{report:?}");
    assert_eq!((report.full, report.appended, report.cleared), (0, 0, 0));
    assert_eq!(messages(&db, &r_main()), before);
}

/// Reading and indexing change nothing of Codex's files (a read-only connection may leave
/// `-wal` / `-shm` files, which the snapshot leaves out).
#[test]
fn the_reader_and_the_index_leave_codex_s_files_as_they_are() {
    let h = Home::new();
    let before = tree_snapshot(h.codex.root());
    let db = h.index();
    for id in [r_main(), r_fork2(), r_loop_a(), r_orphan()] {
        h.read(&db, &id, None);
        read_transcript(&h.codex, &view(&db, &id)).unwrap();
    }
    assert_eq!(tree_snapshot(h.codex.root()), before);
}

// ---- the index -----------------------------------------------------------------------------

/// User input is a `prompt` row, an agent message a `reply`, a reasoning summary `thinking`,
/// each at its logical address (turn, item, part) in reading order; tool items have no row.
/// Claude's rows keep their byte offsets.
#[test]
fn codex_text_is_indexed_by_logical_address_in_reading_order() {
    let h = Home::new();
    let db = h.index();
    use TextKind::*;
    let expected: Vec<(TextKind, String)> = [
        (Prompt, "u1"), (Thinking, "r1"), (Reply, "a1-progress"), (Reply, "a1"),
        (Prompt, "u2"), (Prompt, "u3"), (Reply, "a2"),
        (Reply, "a3"),
        (Prompt, "u4"), (Reply, "a4-progress"), (Reply, "a4"),
        (Prompt, "u5"), (Prompt, "u6"),
        (Prompt, "u7"), (Reply, "a7-progress"),
        (Prompt, "u8"), (Thinking, "r8"),
    ]
    .into_iter()
    .map(|(k, id)| (k, id.to_string()))
    .collect();
    assert_eq!(kinds(&db, &r_main()), expected);
    let rows = messages(&db, &r_main());
    let first = &rows[0];
    assert_eq!((first.role, first.text.as_str(), first.is_meta), (agent_session_core::model::Role::User, FIX, false));
    let MessageAt::Item(at) = &first.at else { unreachable!() };
    assert_eq!((at.turn_id.as_str(), at.item_id.as_str(), at.part), ("t1", "u1", 0));
    assert!(rows.iter().all(|m| m.byte_len == 0 && m.ts > 0));
    // one prompt row per numbered turn
    let numbered = turns(&h.read(&db, &r_main(), None)).iter().filter(|t| t.number.is_some()).count();
    assert_eq!(rows.iter().filter(|m| m.kind == Prompt).count(), numbered);

    // a fork's rows begin with its parent's prefix
    let fork: Vec<String> = kinds(&db, &r_fork()).into_iter().map(|(_, id)| id).collect();
    assert_eq!(fork, ["u1", "r1", "a1-progress", "a1", "u2", "u3", "a2", "f1", "f1-a"]);

    let claude = db.messages(&SessionId::claude(S1)).unwrap();
    assert!(!claude.is_empty() && claude.iter().all(|m| m.at == MessageAt::Offset));
}

/// Codex's text is found by the index's full-text search; tool output is not in it. A query for
/// Claude's sessions (what `asm` asks) finds none of it, and Claude's counts are what a
/// Claude-only index has.
#[test]
fn full_text_search_finds_codex_text_and_claude_s_queries_do_not() {
    let h = Home::new();
    let db = h.index();
    let query = |text: &str, provider: Option<Provider>| FtsQuery {
        text: text.into(),
        roles: FtsRoles::both(),
        project: None,
        since_ms: None,
        sessions: None,
        provider,
        limit: 50,
    };
    let found: Vec<SessionId> = fts::search_sessions(&db, &query("Spawned a helper", None)).unwrap().into_iter().map(|h| h.session_id).collect();
    assert_eq!(found, [codex(&r_main())]);
    // the words, not the phrase: a Claude session has all three too
    let mut in_fork: Vec<SessionId> =
        fts::search_sessions(&db, &query("Tests pass now", Some(Provider::Codex))).unwrap().into_iter().map(|h| h.session_id).collect();
    in_fork.sort_by(|a, b| a.row_key().cmp(b.row_key()));
    assert_eq!(in_fork, [codex(&r_main()), codex(&r_fork()), codex(&r_fork2())], "the thread and the two forks whose prefix has it");
    assert!(fts::search_sessions(&db, &query("contents of b", None)).unwrap().is_empty(), "tool output is not indexed");
    assert!(fts::search_sessions(&db, &query("Spawned a helper", Some(Provider::Claude))).unwrap().is_empty());

    let mut claude_only = Db::open_in_memory().unwrap();
    Indexer::new(h.sb.claude.clone(), None).scan(&mut claude_only, &mut |_| {}).unwrap();
    assert_eq!(db.stats_for(Some(Provider::Claude)).unwrap().messages, claude_only.stats().unwrap().messages);
}

/// A row's prompt count and its first and last prompt are its conversation's: the history
/// database's user input, a fork's prefix counted (its first prompt is its own, as Codex keeps
/// it). A thread the history database lacks keeps what `history.jsonl` says.
#[test]
fn a_row_s_prompts_come_from_its_conversation() {
    let h = Home::new();
    let db = h.index();
    assert_eq!(facts(&db, &r_main()).0, 8);
    let main = row(&db, &r_main());
    assert_eq!((main.first_prompt.as_str(), main.last_prompt.as_deref()), (FIX, Some("still running")));
    let fork = row(&db, &r_fork());
    assert_eq!((fork.user_msg_count, fork.first_prompt.as_str(), fork.last_prompt.as_deref()), (4, "fork: try another approach", Some("fork: try another approach")));
    assert_eq!(row(&db, &r_spawn()).user_msg_count, 0);
    let only_state = row(&db, &r_nohist());
    assert_eq!((only_state.user_msg_count, only_state.last_prompt.as_deref()), (2, Some("a prompt history.jsonl has")));
}

/// Changed files are the paths of the file changes that completed, nothing taken from command
/// text (`rm src/gone.rs`), nothing of a change that failed.
#[test]
fn changed_files_come_from_completed_file_changes_only() {
    let h = Home::new();
    let db = h.index();
    assert_eq!(files_touched(&row(&db, &r_main())), ["src/new.rs", "src/parser.rs"]);
    assert!(files_touched(&row(&db, &r_live())).is_empty());
}

// ---- R1: the index, the reading and the export point to the same content -------------------

#[test]
fn the_index_the_reading_and_the_export_point_to_the_same_content() {
    let h = Home::new();
    let db = h.index();
    for id in [r_main(), r_fork(), r_fork2(), r_loop_a(), r_live()] {
        agree(&h, &db, &id);
    }
}

/// R1 for one thread: its prompt rows are its numbered cards, its export's `<user>` blocks and
/// its prompt count; its replies are the export's; every row's address leads to the place that
/// shows its text.
fn agree(h: &Home, db: &Db, id: &str) {
    let conv = h.read(db, id, None);
    let export = read_transcript(&h.codex, &view(db, id)).unwrap();
    let rows = messages(db, id);
    let prompts: Vec<String> = rows.iter().filter(|m| m.kind == TextKind::Prompt).map(|m| m.text.clone()).collect();
    let cards: Vec<String> = turns(&conv).iter().filter(|t| t.number.is_some()).map(|t| t.prompt.text.clone()).collect();
    assert_eq!(prompts, cards, "{id}");
    assert_eq!(prompts, bodies(&export.text, "user"), "{id}");
    assert_eq!(prompts.len() as u32, row(db, id).user_msg_count, "{id}");
    let replies: Vec<String> = turns(&conv).iter().filter_map(|t| t.reply.as_ref()).map(|r| r.text.text.clone()).collect();
    assert_eq!(replies, bodies(&export.text, "agent"), "{id}");
    let anchors = &conv.codex.as_ref().unwrap().anchors;
    for m in &rows {
        let MessageAt::Item(at) = &m.at else { panic!("{m:?}") };
        let anchor = anchors.iter().find(|a| a.item_id == at.item_id && a.turn_id == at.turn_id).unwrap_or_else(|| panic!("{id}: no card for {at:?}"));
        assert_eq!(text_at(&conv, anchor.place.as_ref().unwrap()), m.text, "{id}: {at:?}");
    }
}

/// The Codex threads whose rows have `text`, by full-text search.
fn hits(db: &Db, text: &str) -> Vec<SessionId> {
    let query = FtsQuery { text: text.into(), roles: FtsRoles::both(), project: None, since_ms: None, sessions: None, provider: Some(Provider::Codex), limit: 50 };
    let mut found: Vec<SessionId> = fts::search_sessions(db, &query).unwrap().into_iter().map(|h| h.session_id).collect();
    found.sort_by(|a, b| a.row_key().cmp(b.row_key()));
    found
}

/// The type column is empty (the history database's default) and the JSON says what the item
/// is: the index reads it as the reader and the export do, in a full read and when appended.
#[test]
fn an_item_with_an_empty_type_column_is_what_its_json_says_everywhere() {
    let h = Home::new();
    let conn = h.history();
    let (main, live) = (r_main(), r_live());
    conn.execute(
        "UPDATE thread_items SET item_type = '', item_json = json_set(item_json, '$.content[0].text', 'zqxemptytype') WHERE thread_id = ?1 AND item_id = 'u2'",
        [&main],
    )
    .unwrap();
    let mut db = h.index();
    assert!(kinds(&db, &main).contains(&(TextKind::Prompt, "u2".into())), "{:?}", kinds(&db, &main));
    for id in [&main, &r_fork(), &r_fork2()] {
        agree(&h, &db, id);
    }
    assert_eq!(hits(&db, "zqxemptytype"), [codex(&main), codex(&r_fork()), codex(&r_fork2())]);
    // one appended without its type column
    conn.execute_batch(&format!(
        "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
           VALUES ('{live}', 'l2', 'l2-a', 8, 1790000008000, '{{\"type\":\"agentMessage\",\"id\":\"l2-a\",\"text\":\"zqxemptyreply\",\"phase\":\"final_answer\"}}', '', 8);
         UPDATE thread_history_projection_state SET next_rollout_ordinal = 9 WHERE thread_id = '{live}';"
    ))
    .unwrap();
    let scan = h.codex_scan(&mut db).conversations;
    assert_eq!((scan.full, scan.appended), (0, 1));
    assert!(kinds(&db, &live).contains(&(TextKind::Reply, "l2-a".into())));
    assert_eq!(messages(&db, &live), messages(&h.fresh(), &live));
    agree(&h, &db, &live);
}

/// The export reads like Claude's: each numbered turn's input, the tools it called, its final
/// answer or a note that none was recorded.
#[test]
fn a_codex_export_is_the_cards_as_compact_text() {
    let h = Home::new();
    let db = h.index();
    let export = read_transcript(&h.codex, &view(&db, &r_fork())).unwrap();
    let expected = format!(
        "<transcript session_id=\"{}\">\n\n\
         <user>\n{FIX}\n</user>\n\n\
         <turn-summary>\nCalled commandExecution 4 times, fileChange 2 times.\n</turn-summary>\n\
         <agent>\n{FIXED}\n</agent>\n\n\
         <user>\nrun the tests\n</user>\n\n\
         <turn-summary>\nCalled commandExecution 1 time.\n</turn-summary>\n\
         <agent status=\"missing\">\n[No final response recorded]\n</agent>\n\n\
         <user>\nrun the tests\n</user>\n\n\
         <turn-summary>\nCalled search_issues 1 time, webSearch 1 time.\n</turn-summary>\n\
         <agent>\nTests pass now.\n</agent>\n\n\
         <user>\nfork: try another approach\n</user>\n\n\
         <agent>\nFork answer.\n</agent>\n\n\
         </transcript>\n",
        r_fork()
    );
    assert_eq!(export.text, expected);
    assert_eq!((export.skipped_lines, export.tool_hits_hidden), (0, 0));
    let main = read_transcript(&h.codex, &view(&db, &r_main())).unwrap();
    assert_eq!(main.skipped_lines, 1);
    assert!(main.text.contains("<turn-summary>\nCalled collabAgentToolCall 1 time, subAgentActivity 1 time.\n</turn-summary>\n<agent>\nSpawned a helper.\n</agent>"));
}

// ---- incremental reading -------------------------------------------------------------------

/// The first scan reads every thread of the history database in full; a scan with nothing new
/// reads no item.
#[test]
fn a_rescan_with_nothing_new_reads_no_item() {
    let h = Home::new();
    let mut db = Db::open(&h.sb.db_path()).unwrap();
    let first = h.codex_scan(&mut db).conversations;
    assert_eq!((first.full, first.appended, first.cleared), (WITH_HISTORY, 0, 0));
    assert_eq!(h.codex_scan(&mut db).conversations, HistoryScan::default());
}

/// What Codex adds below its projection's next ordinal is read on the next scan, nothing else;
/// the rows are those a full read gives.
#[test]
fn items_added_to_the_projection_are_appended() {
    let h = Home::new();
    let mut db = h.index();
    let live = r_live();
    let conn = h.history();
    // turn two finishes, a third begins
    conn.execute_batch(&format!(
        "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
           VALUES ('{live}', 'l2', 'l2-a', 8, 1790000008000, '{{\"type\":\"agentMessage\",\"id\":\"l2-a\",\"text\":\"live answer two\",\"phase\":\"final_answer\"}}', 'agentMessage', 8);
         UPDATE thread_turns SET status = 'completed', rollout_end_ordinal = 9, final_agent_item_id = 'l2-a' WHERE thread_id = '{live}' AND turn_id = 'l2';
         INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status) VALUES ('{live}', 'l3', 10, 'inProgress');
         INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
           VALUES ('{live}', 'l3', 'l3-u', 11, 1790000011000, '{{\"type\":\"userMessage\",\"id\":\"l3-u\",\"content\":[{{\"type\":\"text\",\"text\":\"live prompt three\"}}]}}', 'userMessage', 11);
         UPDATE thread_history_projection_state SET next_rollout_ordinal = 12 WHERE thread_id = '{live}';"
    ))
    .unwrap();
    let scan = h.codex_scan(&mut db).conversations;
    assert_eq!((scan.full, scan.appended), (0, 1));
    let ids: Vec<String> = kinds(&db, &live).into_iter().map(|(_, id)| id).collect();
    assert_eq!(ids, ["l1-u", "l1-a", "l2-u", "l2-progress", "l2-a", "l3-u"]);
    let fresh = h.fresh();
    assert_eq!(messages(&db, &live), messages(&fresh, &live));
    assert_eq!(facts(&db, &live), facts(&fresh, &live));
    assert_eq!(facts(&db, &live).0, 3);
    assert_eq!(row(&db, &live).last_prompt.as_deref(), Some("live prompt three"));
}

/// Codex may write items before it moves its projection: they wait for it.
#[test]
fn items_past_the_projection_wait_until_codex_records_them() {
    let h = Home::new();
    let mut db = h.index();
    let live = r_live();
    let before = messages(&db, &live);
    let conn = h.history();
    conn.execute_batch(&format!(
        "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
           VALUES ('{live}', 'l2', 'l2-a', 8, 1790000008000, '{{\"type\":\"agentMessage\",\"id\":\"l2-a\",\"text\":\"live answer two\",\"phase\":\"final_answer\"}}', 'agentMessage', 8);"
    ))
    .unwrap();
    h.scan(&mut db);
    assert_eq!(messages(&db, &live), before, "the projection has not reached it");
    conn.execute(&format!("UPDATE thread_history_projection_state SET next_rollout_ordinal = 9 WHERE thread_id = '{live}'"), []).unwrap();
    assert_eq!(h.codex_scan(&mut db).conversations.appended, 1);
    assert_eq!(messages(&db, &live).len(), before.len() + 1);
    assert_eq!(messages(&db, &live), messages(&h.fresh(), &live));
}

/// Codex rolled the thread back: the projection's next ordinal moved back and items are gone.
/// The thread is read again in full.
#[test]
fn an_ordinal_moving_back_reads_the_thread_again_in_full() {
    let h = Home::new();
    let mut db = h.index();
    let live = r_live();
    h.history()
        .execute_batch(&format!(
            "DELETE FROM thread_items WHERE thread_id = '{live}' AND turn_id = 'l2';
             DELETE FROM thread_turns WHERE thread_id = '{live}' AND turn_id = 'l2';
             UPDATE thread_history_projection_state SET next_rollout_ordinal = 5 WHERE thread_id = '{live}';"
        ))
        .unwrap();
    let scan = h.codex_scan(&mut db).conversations;
    assert_eq!((scan.full, scan.appended), (1, 0));
    assert_eq!(messages(&db, &live), messages(&h.fresh(), &live));
    assert_eq!(facts(&db, &live), (1, "live prompt one".into(), Some("live prompt one".into()), Vec::new()));
}

/// Items gone while the ordinal moved on (a rollback written as new lines): the count does not
/// add up, and the thread is read again in full.
#[test]
fn items_gone_below_the_ordinal_read_the_thread_again_in_full() {
    let h = Home::new();
    let mut db = h.index();
    let live = r_live();
    h.history()
        .execute_batch(&format!(
            "DELETE FROM thread_items WHERE thread_id = '{live}' AND item_id = 'l2-progress';
             UPDATE thread_history_projection_state SET next_rollout_ordinal = 9 WHERE thread_id = '{live}';"
        ))
        .unwrap();
    assert_eq!(h.codex_scan(&mut db).conversations.full, 1);
    assert_eq!(messages(&db, &live), messages(&h.fresh(), &live));
    assert!(!kinds(&db, &live).iter().any(|(_, id)| id == "l2-progress"));
}

/// A thread gone from the projection table is read again in full, each scan, as it is.
#[test]
fn a_thread_gone_from_the_projection_is_read_again_in_full() {
    let h = Home::new();
    let mut db = h.index();
    let live = r_live();
    let before = messages(&db, &live);
    h.history().execute(&format!("DELETE FROM thread_history_projection_state WHERE thread_id = '{live}'"), []).unwrap();
    assert_eq!(h.codex_scan(&mut db).conversations.full, 1);
    assert_eq!(messages(&db, &live), before);
}

/// A thread the history database lost has no message rows any more, and its prompts are what
/// `history.jsonl` says (none here); its conversation cannot be read.
#[test]
fn a_thread_the_history_database_lost_keeps_no_rows() {
    let h = Home::new();
    let mut db = h.index();
    let live = r_live();
    h.history()
        .execute_batch(&format!(
            "DELETE FROM thread_items WHERE thread_id = '{live}'; DELETE FROM thread_turns WHERE thread_id = '{live}';
             DELETE FROM thread_history_projection_state WHERE thread_id = '{live}';"
        ))
        .unwrap();
    assert_eq!(h.codex_scan(&mut db).conversations.cleared, 1);
    assert!(messages(&db, &live).is_empty());
    let s = row(&db, &live);
    assert_eq!((s.locator().unreadable(), s.user_msg_count), (Some(Unreadable::NotInHistory), 0));
}

/// A reply recorded late in an earlier turn takes its place in reading order, as a full read
/// puts it.
#[test]
fn a_late_reply_of_an_earlier_turn_keeps_reading_order() {
    let h = Home::new();
    let mut db = h.index();
    let live = r_live();
    h.history()
        .execute_batch(&format!(
            "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
               VALUES ('{live}', 'l1', 'l1-late', 8, 1790000008000, '{{\"type\":\"agentMessage\",\"id\":\"l1-late\",\"text\":\"a late word\",\"phase\":\"commentary\"}}', 'agentMessage', 8);
             UPDATE thread_history_projection_state SET next_rollout_ordinal = 9 WHERE thread_id = '{live}';"
        ))
        .unwrap();
    h.scan(&mut db);
    let ids: Vec<String> = kinds(&db, &live).into_iter().map(|(_, id)| id).collect();
    assert_eq!(ids, ["l1-u", "l1-a", "l1-late", "l2-u", "l2-progress"]);
    assert_eq!(messages(&db, &live), messages(&h.fresh(), &live));
}

/// Full and incremental reads agree (differential): the main thread is given back to the
/// history database one ordinal at a time, as Codex writes it, and after every step the index
/// that read along has the rows and the facts of a new index of the same data.
#[test]
fn full_and_incremental_reads_agree_at_every_cut() {
    let h = Home::new();
    let main = r_main();
    let conn = h.history();
    let items: Vec<Vec<rusqlite::types::Value>> = taken(&conn, "thread_items", &main);
    let turns: Vec<Vec<rusqlite::types::Value>> = taken(&conn, "thread_turns", &main);
    conn.execute_batch(&format!(
        "DELETE FROM thread_items WHERE thread_id = '{main}'; DELETE FROM thread_turns WHERE thread_id = '{main}';
         UPDATE thread_history_projection_state SET next_rollout_ordinal = 1 WHERE thread_id = '{main}';"
    ))
    .unwrap();
    let mut db = h.index();
    let ordinal = |r: &Vec<rusqlite::types::Value>| match r[3] { rusqlite::types::Value::Integer(n) => n, _ => unreachable!() };
    let turn_ordinal = |r: &Vec<rusqlite::types::Value>| match r[2] { rusqlite::types::Value::Integer(n) => n, _ => unreachable!() };
    let last = items.iter().map(ordinal).max().unwrap() + 2;
    let mut appended = 0;
    for cut in 1..=last {
        for t in turns.iter().filter(|t| turn_ordinal(t) == cut - 1) {
            put(&conn, "thread_turns", t);
        }
        for i in items.iter().filter(|i| ordinal(i) == cut - 1) {
            put(&conn, "thread_items", i);
        }
        conn.execute(&format!("UPDATE thread_history_projection_state SET next_rollout_ordinal = {cut} WHERE thread_id = '{main}'"), []).unwrap();
        appended += h.codex_scan(&mut db).conversations.appended;
        let fresh = h.fresh();
        assert_eq!(messages(&db, &main), messages(&fresh, &main), "cut {cut}");
        assert_eq!(facts(&db, &main), facts(&fresh, &main), "cut {cut}");
        // the forks of it see their prefix grow with it
        assert_eq!(messages(&db, &r_fork()), messages(&fresh, &r_fork()), "cut {cut}");
    }
    assert!(appended > 10, "most steps were appended, not read in full: {appended}");
    assert_eq!(kinds(&db, &main), kinds(&Home::new().index(), &main));
}

fn taken(conn: &rusqlite::Connection, table: &str, thread: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let mut stmt = conn.prepare(&format!("SELECT * FROM {table} WHERE thread_id = ?1")).unwrap();
    let n = stmt.column_count();
    stmt.query_map([thread], |r| (0..n).map(|i| r.get::<_, rusqlite::types::Value>(i)).collect()).unwrap().map(Result::unwrap).collect()
}

fn put(conn: &rusqlite::Connection, table: &str, values: &[rusqlite::types::Value]) {
    let marks = vec!["?"; values.len()].join(", ");
    conn.execute(&format!("INSERT INTO {table} VALUES ({marks})"), rusqlite::params_from_iter(values)).unwrap();
}

/// A connection holding a WAL database locked until dropped: in exclusive locking mode with a
/// write transaction open, no other connection can read it (a plain `BEGIN EXCLUSIVE` keeps
/// none out in WAL mode, which the test copies are in, as Codex's are).
struct Locked {
    _conn: rusqlite::Connection,
}

impl Locked {
    fn on(path: &std::path::Path) -> Locked {
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE;").unwrap();
        let probe = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        probe.busy_timeout(std::time::Duration::ZERO).unwrap();
        assert!(probe.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(())).is_err(), "the lock keeps a reader out");
        Locked { _conn: conn }
    }
}

fn next_of(conn: &rusqlite::Connection, thread: &str) -> i64 {
    conn.query_row("SELECT next_rollout_ordinal FROM thread_history_projection_state WHERE thread_id = ?1", [thread], |r| r.get(0)).unwrap()
}

/// Differential: after an item appended with its update ordinal, one appended with the column's
/// default (0), and an earlier one changed in place, the scan's rows and facts are a new
/// index's, and the scan after it reads nothing.
#[test]
fn appends_and_changes_in_place_are_read_as_a_new_index_reads_them() {
    let live = r_live();
    let insert = |item: &str, text: &str, updated: &str| {
        let (column, value) = match updated {
            "" => (String::new(), String::new()),
            n => (", updated_at_ordinal".to_string(), format!(", {n}")),
        };
        format!(
            "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type{column})
               VALUES ('{live}', 'l2', '{item}', 8, 1790000008000, '{{\"type\":\"agentMessage\",\"id\":\"{item}\",\"text\":\"{text}\",\"phase\":\"final_answer\"}}', 'agentMessage'{value});
             UPDATE thread_history_projection_state SET next_rollout_ordinal = 9 WHERE thread_id = '{live}';"
        )
    };
    let cases = [
        ("an append", "zqxappended", insert("l2-a", "zqxappended", "8")),
        ("an append with the default update ordinal", "zqxdefault", insert("l2-a", "zqxdefault", "")),
        (
            "a change in place",
            "zqxchanged",
            format!(
                "UPDATE thread_items SET item_json = json_set(item_json, '$.text', 'zqxchanged'), updated_at_ordinal = 8 WHERE thread_id = '{live}' AND item_id = 'l1-a';
                 UPDATE thread_history_projection_state SET next_rollout_ordinal = 9 WHERE thread_id = '{live}';"
            ),
        ),
    ];
    for (case, text, sql) in cases {
        let h = Home::new();
        let mut db = h.index();
        h.history().execute_batch(&sql).unwrap();
        h.codex_scan(&mut db);
        let fresh = h.fresh();
        assert_eq!(messages(&db, &live), messages(&fresh, &live), "{case}");
        assert_eq!(facts(&db, &live), facts(&fresh, &live), "{case}");
        assert_eq!(hits(&db, text), [codex(&live)], "{case}");
        let again = h.codex_scan(&mut db).conversations;
        assert_eq!((again.full, again.appended), (0, 0), "{case}: the scan after it");
    }
}

/// An ancestor's item before a fork's base changes after the fork was indexed (the ancestor's
/// projection moves on, the item's update ordinal with it): every fork through it, a fork of
/// the fork included, is read again, its rows and full-text hits as a new index has them. An
/// ancestor that only goes on after the base reads none of its forks.
#[test]
fn an_ancestor_s_item_changed_before_the_base_reads_its_forks_again() {
    let h = Home::new();
    let mut db = h.index();
    let conn = h.history();
    let main = r_main();
    let next = next_of(&conn, &main);
    let last_turn: String =
        conn.query_row("SELECT turn_id FROM thread_turns WHERE thread_id = ?1 ORDER BY rollout_ordinal DESC LIMIT 1", [&main], |r| r.get(0)).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
           VALUES ('{main}', '{last_turn}', 'a-late', {next}, 1790000099000, '{{\"type\":\"agentMessage\",\"id\":\"a-late\",\"text\":\"zqxmainlater\",\"phase\":\"commentary\"}}', 'agentMessage', {next});
         UPDATE thread_history_projection_state SET next_rollout_ordinal = {} WHERE thread_id = '{main}';",
        next + 1
    ))
    .unwrap();
    let scan = h.codex_scan(&mut db).conversations;
    assert_eq!((scan.full, scan.appended), (0, 1), "only the parent is read on");
    assert_eq!(hits(&db, "zqxmainlater"), [codex(&main)]);
    let steps = [
        (r_main(), "a1", "zqxmainchanged", vec![r_main(), r_fork(), r_fork2()]),
        (r_fork(), "f1-a", "zqxforkchanged", vec![r_fork(), r_fork2()]),
    ];
    for (ancestor, item, text, found) in steps {
        let next = next_of(&conn, &ancestor);
        conn.execute(
            "UPDATE thread_items SET item_json = json_set(item_json, '$.text', ?3), updated_at_ordinal = ?4 WHERE thread_id = ?1 AND item_id = ?2",
            rusqlite::params![ancestor, item, text, next],
        )
        .unwrap();
        conn.execute("UPDATE thread_history_projection_state SET next_rollout_ordinal = ?2 WHERE thread_id = ?1", rusqlite::params![ancestor, next + 1])
            .unwrap();
        h.codex_scan(&mut db);
        let fresh = h.fresh();
        for id in [r_main(), r_fork(), r_fork2()] {
            assert_eq!(messages(&db, &id), messages(&fresh, &id), "{id} after {text}");
            assert_eq!(facts(&db, &id), facts(&fresh, &id), "{id} after {text}");
        }
        let found: Vec<SessionId> = found.iter().map(|id| codex(id)).collect();
        assert_eq!(hits(&db, text), found, "{text}");
        assert_eq!(hits(&fresh, text), found, "{text}");
        let again = h.codex_scan(&mut db).conversations;
        assert_eq!((again.full, again.appended), (0, 0), "the scan after {text}");
    }
}

/// Copy Codex's history database aside (`VACUUM INTO`), as a backup.
fn backup(conn: &rusqlite::Connection, to: &std::path::Path) {
    conn.execute("VACUUM INTO ?1", [to.to_string_lossy()]).unwrap();
}

/// Put `threads`' turns, items and projection back as `backup` has them.
fn restore(conn: &rusqlite::Connection, backup: &std::path::Path, threads: &[String]) {
    conn.execute("ATTACH ?1 AS backup", [backup.to_string_lossy()]).unwrap();
    for table in ["thread_items", "thread_turns", "thread_history_projection_state"] {
        for thread in threads {
            conn.execute(&format!("DELETE FROM main.{table} WHERE thread_id = ?1"), [thread]).unwrap();
            conn.execute(&format!("INSERT INTO main.{table} SELECT * FROM backup.{table} WHERE thread_id = ?1"), [thread]).unwrap();
        }
    }
    conn.execute("DETACH backup", []).unwrap();
}

/// Codex's history database goes back to a backup taken before items of two ancestors changed
/// before their forks' bases (the text, the update ordinals and the projections all go back):
/// every fork through them, a fork of the fork included, is read again at the first scan and
/// agrees with a new index at that one and the next. An ancestor gone from the projection table
/// reads its forks again too.
#[test]
fn a_history_database_restored_from_a_backup_reads_the_forks_again() {
    let h = Home::new();
    let mut db = h.index();
    let conn = h.history();
    let (main, fork, fork2) = (r_main(), r_fork(), r_fork2());
    let saved = h.sb.tmp.path().join("history-backup.sqlite");
    backup(&conn, &saved);
    for (ancestor, item) in [(&main, "a1"), (&fork, "f1-a")] {
        let next = next_of(&conn, ancestor);
        conn.execute(
            "UPDATE thread_items SET item_json = json_set(item_json, '$.text', 'zqxrolledback'), updated_at_ordinal = ?3 WHERE thread_id = ?1 AND item_id = ?2",
            rusqlite::params![ancestor, item, next],
        )
        .unwrap();
        conn.execute("UPDATE thread_history_projection_state SET next_rollout_ordinal = ?2 WHERE thread_id = ?1", rusqlite::params![ancestor, next + 1])
            .unwrap();
    }
    h.codex_scan(&mut db);
    assert_eq!(hits(&db, "zqxrolledback"), [codex(&main), codex(&fork), codex(&fork2)]);

    restore(&conn, &saved, &[main.clone(), fork.clone()]);
    for scan in 1..=2 {
        let report = h.codex_scan(&mut db).conversations;
        let fresh = h.fresh();
        assert_eq!(hits(&db, "zqxrolledback"), [], "scan {scan}");
        assert_eq!(hits(&fresh, "zqxrolledback"), [], "scan {scan}");
        for id in [&main, &fork, &fork2] {
            assert_eq!(messages(&db, id), messages(&fresh, id), "{id}, scan {scan}");
            assert_eq!(facts(&db, id), facts(&fresh, id), "{id}, scan {scan}");
        }
        let read = if scan == 1 { 3 } else { 0 };
        assert_eq!((report.full, report.appended), (read, 0), "scan {scan}");
    }

    conn.execute("DELETE FROM thread_history_projection_state WHERE thread_id = ?1", [&main]).unwrap();
    let report = h.codex_scan(&mut db).conversations;
    assert_eq!((report.full, report.appended), (3, 0), "the thread and its two forks");
    let fresh = h.fresh();
    for id in [&main, &fork, &fork2] {
        assert_eq!(messages(&db, id), messages(&fresh, id), "{id}");
    }
}

/// An ordinal that is no whole number (an INTEGER column keeps 2.5 as it is) has no place in
/// the reading order: a reader going one item a page passes it and comes to an empty page, and
/// the index, the reading, the export and a new index all leave the item out.
#[test]
fn an_ordinal_that_is_no_whole_number_is_left_out_everywhere() {
    use agent_session_core::codex::history::{HistoryDb, ItemFilter};
    let h = Home::new();
    let mut db = h.index();
    let live = r_live();
    h.history()
        .execute_batch(&format!(
            "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
               VALUES ('{live}', 'l1', 'l-half', 2.5, 1790000002500, '{{\"type\":\"agentMessage\",\"id\":\"l-half\",\"text\":\"zqxhalf\",\"phase\":\"final_answer\"}}', 'agentMessage', 8),
                      ('{live}', 'l2', 'l2-a', 8, 1790000008000, '{{\"type\":\"agentMessage\",\"id\":\"l2-a\",\"text\":\"zqxwhole\",\"phase\":\"final_answer\"}}', 'agentMessage', 8);
             UPDATE thread_history_projection_state SET next_rollout_ordinal = 9 WHERE thread_id = '{live}';"
        ))
        .unwrap();

    let history = HistoryDb::open(&h.codex).unwrap().unwrap();
    let (mut after, mut seen, mut ended) = (None, Vec::new(), false);
    for _ in 0..20 {
        let page = history.items(&live, ItemFilter { after, ..Default::default() }, Some(1)).unwrap();
        let Some(item) = page.first() else {
            ended = true;
            break;
        };
        seen.push(item.item_id.clone());
        after = Some(item.ordinal);
    }
    assert_eq!(seen, ["l1-u", "l1-a", "l2-u", "l2-progress", "l2-a"]);
    assert!(ended, "the reader came to an empty page");

    let scan = h.codex_scan(&mut db).conversations;
    assert_eq!((scan.full, scan.appended), (0, 1));
    let fresh = h.fresh();
    assert_eq!(messages(&db, &live), messages(&fresh, &live));
    assert_eq!(facts(&db, &live), facts(&fresh, &live));
    assert!(!kinds(&db, &live).iter().any(|(_, id)| id == "l-half"), "{:?}", kinds(&db, &live));
    assert_eq!(hits(&db, "zqxhalf"), []);
    assert_eq!(hits(&db, "zqxwhole"), [codex(&live)]);
    agree(&h, &db, &live);
    assert!(!shape(&h.read(&db, &live, None)).concat().contains("zqxhalf"));
    assert!(!read_transcript(&h.codex, &view(&db, &live)).unwrap().text.contains("zqxhalf"));
}

/// `review-reader-r2.md` D8: two turns added to the live thread, A's turn row given by `turn_a`
/// (an ordinal that is no whole number, or no row at all) and B's at 12. A has a command at 10
/// and a user input at 14, B a user input at 13. A takes the place of its first item of any type
/// (10), so it comes before B for every reader, whichever types the reader takes: the index's
/// rows, the cards and their numbers, the last input and the export, appended or new.
fn a_turn_placed_by_its_first_item(turn_a: &str) {
    let h = Home::new();
    let mut db = h.index();
    let live = r_live();
    let input = |id: &str, turn: &str, at: i64, text: &str| {
        format!(
            "('{live}', '{turn}', '{id}', {at}, {}, '{{\"type\":\"userMessage\",\"id\":\"{id}\",\"clientId\":null,\"content\":[{{\"type\":\"text\",\"text\":\"{text}\",\"text_elements\":[]}}]}}', 'userMessage', {at})",
            1790845200000 + at * 1000
        )
    };
    h.history()
        .execute_batch(&format!(
            "{turn_a}
             INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status, started_at) VALUES ('{live}', 'l-b', 12, 'completed', 1790845212);
             INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal) VALUES
               ('{live}', 'l-a', 'l-a-cmd', 10, 1790845210000, '{{\"type\":\"commandExecution\",\"id\":\"l-a-cmd\",\"command\":\"ls\",\"cwd\":\"/tmp\",\"status\":\"completed\",\"aggregatedOutput\":\"\",\"exitCode\":0}}', 'commandExecution', 10),
               {},
               {};
             UPDATE thread_history_projection_state SET next_rollout_ordinal = 15 WHERE thread_id = '{live}';",
            input("l-a-u", "l-a", 14, "zqxturna"),
            input("l-b-u", "l-b", 13, "zqxturnb"),
        ))
        .unwrap();

    let scan = h.codex_scan(&mut db).conversations;
    let fresh = h.fresh();
    for (name, index) in [("appended", &db), ("new", &fresh)] {
        let prompts: Vec<String> = messages(index, &live).into_iter().filter(|m| m.kind == TextKind::Prompt).map(|m| m.text).collect();
        assert_eq!(prompts[prompts.len() - 2..], ["zqxturna", "zqxturnb"], "{name} index");
        assert_eq!(row(index, &live).last_prompt.as_deref(), Some("zqxturnb"), "{name} index");
    }
    assert_eq!(messages(&db, &live), messages(&fresh, &live));
    assert_eq!(facts(&db, &live), facts(&fresh, &live));
    let conv = h.read(&db, &live, None);
    let cards: Vec<(Option<u32>, String)> = turns(&conv).iter().map(|t| (t.number, t.prompt.text.clone())).collect();
    assert_eq!(cards[cards.len() - 2..], [(Some(3), "zqxturna".to_string()), (Some(4), "zqxturnb".to_string())]);
    let export = read_transcript(&h.codex, &view(&db, &live)).unwrap();
    assert_eq!(bodies(&export.text, "user")[2..], ["zqxturna", "zqxturnb"]);
    agree(&h, &db, &live);
    agree(&h, &fresh, &live);
    assert_eq!((scan.full, scan.appended), (1, 0), "a placed turn's items are read in full");

    // A's row comes with a whole ordinal (9) as Codex projects one more line: A's rows take the
    // row's place, as in a new index
    h.history()
        .execute_batch(&format!(
            "DELETE FROM thread_turns WHERE thread_id = '{live}' AND turn_id = 'l-a';
             INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status, started_at) VALUES ('{live}', 'l-a', 9, 'completed', 1790845209);
             UPDATE thread_history_projection_state SET next_rollout_ordinal = 16 WHERE thread_id = '{live}';"
        ))
        .unwrap();
    let scan = h.codex_scan(&mut db).conversations;
    let fresh = h.fresh();
    assert_eq!(messages(&db, &live), messages(&fresh, &live), "after A's row came");
    assert_eq!(facts(&db, &live), facts(&fresh, &live));
    assert_eq!((scan.full, scan.appended), (1, 0));
    agree(&h, &db, &live);
}

#[test]
fn a_turn_whose_ordinal_is_no_whole_number_takes_its_first_item_s_place_for_every_reader() {
    let live = r_live();
    a_turn_placed_by_its_first_item(&format!(
        "INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status, started_at) VALUES ('{live}', 'l-a', 9.5, 'completed', 1790845209);"
    ));
}

#[test]
fn a_turn_missing_from_the_turns_table_takes_its_first_item_s_place_for_every_reader() {
    a_turn_placed_by_its_first_item("");
}

/// `review-reader-r3.md` D9, with its ordinals: A's turn row given by `turn_a` (no whole ordinal,
/// or none), so A is placed at its first item, a command at 20; B's row is at 20 too, with a user
/// input at 23, and A's input is at 24. Tied turns go in one order everywhere, a placed one first
/// (it began at or before its first item): every reader has A's items, then B's, together. The
/// index (appended or new), the cards and their numbers, the last input, the export and a scan of
/// the items agree; and they still do once A's row comes, at 19.
fn tied_turns_keep_their_items_together(turn_a: &str) {
    use agent_session_core::search::codex::search_thread;
    use agent_session_core::search::regex::{RegexOptions, RoleSet};
    let h = Home::new();
    let mut db = h.index();
    let live = r_live();
    let input = |id: &str, turn: &str, at: i64, text: &str| {
        format!(
            "('{live}', '{turn}', '{id}', {at}, {}, '{{\"type\":\"userMessage\",\"id\":\"{id}\",\"clientId\":null,\"content\":[{{\"type\":\"text\",\"text\":\"{text}\",\"text_elements\":[]}}]}}', 'userMessage', {at})",
            1790845200000 + at * 1000
        )
    };
    h.history()
        .execute_batch(&format!(
            "{turn_a}
             INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status, started_at) VALUES ('{live}', 'l-b', 20, 'completed', 1790845220);
             INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal) VALUES
               ('{live}', 'l-a', 'l-a-cmd', 20, 1790845220000, '{{\"type\":\"commandExecution\",\"id\":\"l-a-cmd\",\"command\":\"ls\",\"cwd\":\"/tmp\",\"status\":\"completed\",\"aggregatedOutput\":\"\",\"exitCode\":0}}', 'commandExecution', 20),
               {},
               {};
             UPDATE thread_history_projection_state SET next_rollout_ordinal = 25 WHERE thread_id = '{live}';",
            input("l-a-u", "l-a", 24, "zqxturna"),
            input("l-b-u", "l-b", 23, "zqxturnb"),
        ))
        .unwrap();

    let all = RegexOptions { roles: RoleSet::all(), labels: Vec::new(), case_sensitive: false, context: 80, limit: usize::MAX };
    let check = |db: &Db, when: &str| {
        let fresh = h.fresh();
        for (name, index) in [("appended", db), ("new", &fresh)] {
            let rows: Vec<(String, String)> = kinds(index, &live).into_iter().map(|(k, id)| (format!("{k:?}"), id)).collect();
            let at = |id: &str| rows.iter().position(|(_, i)| i == id).unwrap();
            assert_eq!(at("l-b-u"), at("l-a-u") + 1, "{name} index {when}: A's rows, then B's: {rows:?}");
            let prompts: Vec<String> = messages(index, &live).into_iter().filter(|m| m.kind == TextKind::Prompt).map(|m| m.text).collect();
            assert_eq!(prompts[prompts.len() - 2..], ["zqxturna", "zqxturnb"], "{name} index {when}");
            assert_eq!(row(index, &live).last_prompt.as_deref(), Some("zqxturnb"), "{name} index {when}");
        }
        assert_eq!(messages(db, &live), messages(&fresh, &live), "{when}");
        assert_eq!(facts(db, &live), facts(&fresh, &live), "{when}");
        let conv = h.read(db, &live, None);
        let cards: Vec<(Option<u32>, String)> = turns(&conv).iter().map(|t| (t.number, t.prompt.text.clone())).collect();
        assert_eq!(cards[cards.len() - 2..], [(Some(3), "zqxturna".to_string()), (Some(4), "zqxturnb".to_string())], "{when}");
        let export = read_transcript(&h.codex, &view(db, &live)).unwrap();
        assert_eq!(bodies(&export.text, "user")[2..], ["zqxturna", "zqxturnb"], "{when}");
        let found = search_thread(&h.codex, &view(db, &live), "zqxturn|^ls$", &all).unwrap();
        let ids: Vec<String> = found.matches.iter().map(|m| m.at.clone().unwrap().item_id).collect();
        assert_eq!(ids, ["l-a-cmd", "l-a-u", "l-b-u"], "{when}: the scan reads in the same order");
        agree(&h, db, &live);
        agree(&h, &fresh, &live);
    };
    h.codex_scan(&mut db);
    check(&db, "tied");

    // A's row comes with a whole ordinal (19) as Codex projects one more line
    h.history()
        .execute_batch(&format!(
            "DELETE FROM thread_turns WHERE thread_id = '{live}' AND turn_id = 'l-a';
             INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status, started_at) VALUES ('{live}', 'l-a', 19, 'completed', 1790845219);
             UPDATE thread_history_projection_state SET next_rollout_ordinal = 26 WHERE thread_id = '{live}';"
        ))
        .unwrap();
    let scan = h.codex_scan(&mut db).conversations;
    assert_eq!((scan.full, scan.appended), (1, 0), "a placed turn's thread is read in full");
    check(&db, "after A's row came");
}

#[test]
fn a_turn_placed_at_another_turn_s_ordinal_comes_first_with_its_items_together_for_every_reader() {
    let live = r_live();
    tied_turns_keep_their_items_together(&format!(
        "INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status, started_at) VALUES ('{live}', 'l-a', 19.5, 'completed', 1790845219);"
    ));
    tied_turns_keep_their_items_together("");
}

/// Turns appended after a thread was read go after its turns, whatever their ordinals tie with:
/// an index that read along has the rows of a new one. Here a turn row is put back below the
/// ordinal the thread was read to (Codex does not write this; the index reads it all again).
#[test]
fn a_turn_row_added_below_where_a_thread_was_read_reads_it_again_in_full() {
    let h = Home::new();
    let mut db = h.index();
    let live = r_live();
    let conn = h.history();
    let next = next_of(&conn, &live);
    conn.execute_batch(&format!(
        "INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status, started_at) VALUES ('{live}', 'l-early', 0, 'completed', 1790845100);
         INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
           VALUES ('{live}', 'l2', 'l2-a', {next}, 1790000008000, '{{\"type\":\"agentMessage\",\"id\":\"l2-a\",\"text\":\"zqxafter\",\"phase\":\"final_answer\"}}', 'agentMessage', {next});
         UPDATE thread_history_projection_state SET next_rollout_ordinal = {} WHERE thread_id = '{live}';",
        next + 1
    ))
    .unwrap();
    let scan = h.codex_scan(&mut db).conversations;
    assert_eq!((scan.full, scan.appended), (1, 0));
    assert_eq!(messages(&db, &live), messages(&h.fresh(), &live));
    agree(&h, &db, &live);
}

/// A value of another type in an optional column (a text timestamp, a text duration) leaves
/// that field unknown: the item's thread is read and indexed as before, and so is every other.
#[test]
fn a_column_of_another_type_leaves_that_field_unknown() {
    let main = r_main();
    let before = Home::new();
    let had = before.index();
    let h = Home::new();
    h.history()
        .execute_batch(&format!(
            "UPDATE thread_items SET created_at_ms = 'unknown' WHERE thread_id = '{main}' AND item_id = 'a1';
             UPDATE thread_turns SET started_at = 'soon', completed_at = x'00', duration_ms = 'long' WHERE thread_id = '{main}';"
        ))
        .unwrap();
    let mut db = h.index();
    let scan = h.codex_scan(&mut Db::open_in_memory().unwrap()).conversations;
    assert_eq!(scan.unread, None, "{scan:?}");
    for id in [r_main(), r_fork(), r_fork2(), r_loop_a(), r_live()] {
        assert_eq!(kinds(&db, &id), kinds(&had, &id), "{id}");
        assert_eq!(facts(&db, &id), facts(&had, &id), "{id}");
    }
    assert_eq!(shape(&h.read(&db, &main, None)), shape(&before.read(&had, &main, None)));
    agree(&h, &db, &main);
    assert_eq!(h.codex_scan(&mut db).conversations.full, 0);
}

/// The history database cannot be opened now (not a database; locked by a writer): every thread
/// keeps its rows and its reader, and the scan says why.
#[test]
fn a_history_database_that_cannot_be_opened_keeps_the_rows_and_says_why() {
    let h = Home::new();
    let mut db = h.index();
    let main = r_main();
    let before = messages(&db, &main);
    let path = h.codex.root().join("thread_history_1.sqlite");

    let lock = Locked::on(&path);
    let scan = h.codex_scan(&mut db);
    let report = scan.conversations.clone();
    assert!(report.unread.as_deref().is_some_and(|why| why.contains("thread_history_1.sqlite")), "{scan:?}");
    assert_eq!((report.full, report.appended, report.cleared), (0, 0, 0));
    assert_eq!(messages(&db, &main), before);
    assert_eq!(row(&db, &main).locator().reader(), Reader::CodexHistory);
    drop(lock);

    let kept = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"not a database, not even close to one").unwrap();
    let report = h.codex_scan(&mut db).conversations;
    assert!(report.unread.as_deref().is_some_and(|why| why.contains("thread_history_1.sqlite")), "{report:?}");
    assert_eq!(messages(&db, &main), before);
    assert_eq!(row(&db, &main).locator().reader(), Reader::CodexHistory);

    std::fs::write(&path, kept).unwrap();
    let report = h.codex_scan(&mut db).conversations;
    assert_eq!((report.unread, report.full), (None, 0));
}

// ---- the scan's own time -------------------------------------------------------------------

/// The Codex part of a scan counts the time of its own reads and writes, not Claude's parsing
/// and writing between them.
#[test]
fn the_codex_time_is_its_own_reads_and_writes() {
    let h = Home::new();
    let mut db = Db::open(&h.sb.db_path()).unwrap();
    let report = h.scan(&mut db);
    let codex = report.codex.unwrap();
    assert_eq!(codex.elapsed, codex.read + codex.write);
    assert!(codex.elapsed <= report.elapsed);
}

// ---- real data ------------------------------------------------------------------------------

/// On a frozen copy of a real Codex home: cold-build an index of Codex alone (an empty Claude
/// home), scan it again three times with nothing changed, then read every thread the history
/// database has and reconcile it. Per thread: prompt rows = `user_msg_count` = numbered cards =
/// the export's `<user>` bodies = a plain SQL count of its `userMessage` items (its own below
/// the projection's next ordinal, and for a fork each ancestor's below the base, the chain
/// followed here from the rows' `forked_from` / `fork_base`); every row's item has a place.
/// Prints the mismatches with what they are, and times.
///
/// `ASM_RECON_CODEX=<codex home> ASM_RECON_OUT=<new directory> cargo test --release -p agent-session-core --test codex_history real_codex_conversations -- --ignored --nocapture`
#[test]
#[ignore = "reads a real Codex home; see the doc comment"]
fn real_codex_conversations() {
    use agent_session_core::claude::paths::ClaudeDir;
    use agent_session_core::codex::store;
    use rusqlite::{Connection, OpenFlags, OptionalExtension};
    use std::collections::{BTreeMap, HashMap, HashSet};
    use std::time::{Duration, Instant};

    let codex = CodexDir::new(std::env::var("ASM_RECON_CODEX").unwrap());
    let out = std::path::PathBuf::from(std::env::var("ASM_RECON_OUT").unwrap());
    let claude = out.join("no-claude");
    std::fs::create_dir_all(&claude).unwrap();
    let path = out.join("index-codex-only.sqlite");
    assert!(!path.exists(), "a new directory for each run");
    let indexer = Indexer::new(ClaudeDir::new(claude), None).with_codex(codex.clone());
    let mut db = Db::open(&path).unwrap();
    let started = Instant::now();
    let cold = indexer.scan(&mut db, &mut |_| {}).unwrap();
    let c = cold.codex.unwrap();
    println!("cold: wall {:.3}s · codex {:.3}s (read {:.3}s, write {:.3}s) · rows written {} · {:?}", started.elapsed().as_secs_f64(), c.elapsed.as_secs_f64(), c.read.as_secs_f64(), c.write.as_secs_f64(), c.written, c.conversations);
    for i in 1..=3 {
        let started = Instant::now();
        let again = indexer.scan(&mut db, &mut |_| {}).unwrap().codex.unwrap();
        println!("rescan {i}: wall {:.3}s · codex {:.3}s (read {:.3}s, write {:.3}s) · rows written {} · {:?}", started.elapsed().as_secs_f64(), again.elapsed.as_secs_f64(), again.read.as_secs_f64(), again.write.as_secs_f64(), again.written, again.conversations);
        assert_eq!((again.written, &again.conversations), (0, &HistoryScan::default()), "nothing changed");
    }
    db.conn().execute_batch("PRAGMA wal_checkpoint(TRUNCATE);").unwrap();
    println!("index (Codex only): {} bytes", std::fs::metadata(&path).unwrap().len());
    let count = |sql: &str| db.conn().query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    println!(
        "messages {} (prompt {}, reply {}, thinking {}) · fts rows {} · marks {}",
        count("SELECT count(*) FROM messages"),
        count("SELECT count(*) FROM messages WHERE kind = 'prompt'"),
        count("SELECT count(*) FROM messages WHERE kind = 'reply'"),
        count("SELECT count(*) FROM messages WHERE kind = 'thinking'"),
        count("SELECT count(*) FROM messages_fts"),
        count("SELECT count(*) FROM codex_history"),
    );

    // the history database as a plain SQL reader sees it
    let file = store::find_db(&codex.db_dir().0, "thread_history").unwrap();
    let h = Connection::open_with_flags(format!("file:{}?immutable=1", file.display()), OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI).unwrap();
    let mut types = h.prepare("SELECT item_type, count(*) FROM thread_items GROUP BY 1 ORDER BY 2 DESC").unwrap();
    let types: Vec<(String, i64)> = types.query_map([], |r| Ok((r.get::<_, Option<String>>(0)?.unwrap_or_default(), r.get(1)?))).unwrap().map(Result::unwrap).collect();
    println!("item types: {types:?}");
    let next = |thread: &str| -> Option<i64> {
        h.query_row("SELECT next_rollout_ordinal FROM thread_history_projection_state WHERE thread_id = ?1", [thread], |r| r.get(0)).optional().unwrap()
    };
    let has_turns = |thread: &str| h.query_row("SELECT 1 FROM thread_turns WHERE thread_id = ?1 LIMIT 1", [thread], |_| Ok(())).optional().unwrap().is_some();
    // an empty type column is the JSON's type
    let user_items = |thread: &str, below: i64| -> u32 {
        h.query_row(
            "SELECT count(*) FROM thread_items WHERE thread_id = ?1 AND rollout_ordinal < ?2
               AND (item_type = 'userMessage' OR (item_type = '' AND json_extract(item_json, '$.type') = 'userMessage'))",
            rusqlite::params![thread, below],
            |r| r.get(0),
        )
        .unwrap()
    };

    let rows: Vec<SessionSummary> = db.list_sessions(&agent_session_core::index::ListFilter { provider: Some(Provider::Codex), ..Default::default() }).unwrap();
    let by_id: HashMap<String, &SessionSummary> = rows.iter().map(|s| (s.id.native().to_string(), s)).collect();
    let mut readers: BTreeMap<String, usize> = BTreeMap::new();
    let mut mismatches = Vec::new();
    let (mut read_total, mut export_total) = (Duration::ZERO, Duration::ZERO);
    let mut slowest = (Duration::ZERO, String::new(), 0usize);
    let (mut threads, mut forks, mut gaps, mut skipped, mut unplaced) = (0, 0, 0, 0, 0);
    for s in &rows {
        let reader = s.locator().reader();
        *readers.entry(format!("{reader:?} / {:?}", s.locator().unreadable())).or_default() += 1;
        let Some(view) = s.history_view() else { continue };
        threads += 1;
        let id = s.id.native();
        // the chain, followed here on its own
        let mut expected = user_items(id, next(id).unwrap_or(i64::MAX));
        let mut seen = HashSet::from([id.to_string()]);
        let (mut at, mut below) = (s.codex.clone().unwrap_or_default(), i64::MAX);
        while let (Some(parent), Some(base)) = (at.forked_from.clone(), at.fork_base) {
            below = below.min(base);
            if !seen.insert(parent.clone()) || !has_turns(&parent) {
                break;
            }
            expected += user_items(&parent, below);
            let Some(p) = by_id.get(&parent) else { break };
            at = p.codex.clone().unwrap_or_default();
        }
        forks += usize::from(!view.prefix.is_empty());
        gaps += usize::from(view.gap.is_some());
        let rows_of = messages(&db, id);
        let prompts = rows_of.iter().filter(|m| m.kind == TextKind::Prompt).count() as u32;
        let t = Instant::now();
        let conv = read_conversation(&codex, &view, None).unwrap_or_else(|e| panic!("{id}: {e}"));
        let took = t.elapsed();
        read_total += took;
        if took > slowest.0 {
            slowest = (took, id.to_string(), conv.items.len());
        }
        let t = Instant::now();
        let export = read_transcript(&codex, &view).unwrap();
        export_total += t.elapsed();
        skipped += conv.skipped_lines;
        let cards = turns(&conv).iter().filter(|t| t.number.is_some()).count() as u32;
        let users = export.text.matches("\n<user>\n").count() as u32;
        let anchors = &conv.codex.as_ref().unwrap().anchors;
        let placed: HashSet<&str> = anchors.iter().filter(|a| a.place.is_some()).map(|a| a.item_id.as_str()).collect();
        unplaced += rows_of.iter().filter(|m| !placed.contains(m.uuid.as_str())).count();
        let got = [prompts, s.user_msg_count, cards, users];
        if got.iter().any(|n| *n != expected) {
            mismatches.push(format!("{id}: expected {expected}, prompt rows / user_msg_count / cards / <user> = {got:?}; prefix {:?}, gap {:?}", view.prefix, view.gap));
        }
    }
    println!("rows by reader: {readers:?}");
    println!("threads read {threads} (forks with a prefix {forks}, with a gap {gaps}) · damaged items {skipped} · rows without a place {unplaced}");
    println!("reading: all {:.3}s, slowest {:.3}s ({} with {} cards) · export: all {:.3}s", read_total.as_secs_f64(), slowest.0.as_secs_f64(), slowest.1, slowest.2, export_total.as_secs_f64());
    println!("mismatches {}:", mismatches.len());
    for m in &mismatches {
        println!("  {m}");
    }
}

/// The review's four counterexamples (`cdx-p2-review/review-reader.md` D1–D4) on a copy of a
/// real Codex home, one after another: index the copy, make the change as Codex would (the
/// projection moves on, a changed item's update ordinal with it), scan again, and compare every
/// Codex row's message rows and facts, and the full-text hits of the changed text, with a new
/// index of the data as it is then.
///
/// - D1: an answer of a fork's ancestor before the fork's base changes;
/// - D2: a user input of that ancestor before the base loses its type column (and changes);
/// - D3: an answer of another thread gets a text `created_at_ms`;
/// - D4: an answer is appended to a third thread with the update ordinal's default (0);
/// - D6 (`review-reader-r1.md`): the two oldest ancestors of the longest fork chain are backed
///   up (their turns, items and projection), an answer of each before the bases changes, the
///   backup is put back, and the copy is scanned once more with nothing changed: the changed
///   text is found while it is there, then nowhere;
/// - D8 (`review-reader-r2.md`): a fourth thread gets a turn A whose ordinal is no whole number,
///   with a command and then, after turn B's input, a user input of its own: the index's inputs
///   and its last one are in the export's order, A's first.
///
/// It writes to the copy: `ASM_RECON_CODEX` is a disposable clone (`cp -c -R`).
/// `ASM_RECON_CODEX=<clone> ASM_RECON_OUT=<new directory> cargo test --release -p agent-session-core --test codex_history real_codex_counterexamples -- --ignored --nocapture`
#[test]
#[ignore = "changes a copy of a real Codex home; see the doc comment"]
fn real_codex_counterexamples() {
    use agent_session_core::claude::paths::ClaudeDir;
    use agent_session_core::codex::store;
    use rusqlite::params;
    use std::time::Instant;

    let codex = CodexDir::new(std::env::var("ASM_RECON_CODEX").unwrap());
    let out = std::path::PathBuf::from(std::env::var("ASM_RECON_OUT").unwrap());
    let claude = out.join("no-claude");
    std::fs::create_dir_all(&claude).unwrap();
    assert!(!out.join("index-0.sqlite").exists(), "a new directory for each run");
    let indexer = Indexer::new(ClaudeDir::new(claude), None).with_codex(codex.clone());
    let scan = |db: &mut Db| indexer.scan(db, &mut |_| {}).unwrap().codex.unwrap();
    let mut db = Db::open(&out.join("index-0.sqlite")).unwrap();
    let cold = scan(&mut db);
    println!("index: {:?}", cold.conversations);
    let h = rusqlite::Connection::open(store::find_db(&codex.db_dir().0, "thread_history").unwrap()).unwrap();
    let next = |thread: &str| -> i64 {
        h.query_row("SELECT next_rollout_ordinal FROM thread_history_projection_state WHERE thread_id = ?1", [thread], |r| r.get(0)).unwrap()
    };
    // as Codex records a change: a new rollout line, its ordinal the item's update ordinal
    let moved = |thread: &str| -> i64 {
        let n = next(thread);
        h.execute("UPDATE thread_history_projection_state SET next_rollout_ordinal = ?2 WHERE thread_id = ?1", params![thread, n + 1]).unwrap();
        n
    };
    let rows = db.list_sessions(&agent_session_core::index::ListFilter { provider: Some(Provider::Codex), ..Default::default() }).unwrap();
    let fork = rows.iter().find(|s| s.history_view().is_some_and(|v| !v.prefix.is_empty())).expect("a fork with a prefix");
    let fork_view = fork.history_view().unwrap();
    let (ancestor, base) = (fork_view.prefix[0].thread.clone(), fork_view.prefix[0].below);
    let others: Vec<String> = rows
        .iter()
        .filter_map(|s| s.history_view())
        .filter(|v| v.prefix.is_empty() && v.thread != ancestor)
        .map(|v| v.thread)
        .filter(|t| h.query_row("SELECT 1 FROM thread_items WHERE thread_id = ?1 AND item_type = 'agentMessage'", [t], |_| Ok(())).is_ok())
        .take(3)
        .collect();
    // the last item of `kind` below `below` (an input whose first part is text)
    let last_item = |thread: &str, kind: &str, below: i64| -> String {
        h.query_row(
            "SELECT item_id FROM thread_items WHERE thread_id = ?1 AND item_type = ?2 AND rollout_ordinal < ?3
               AND (?2 <> 'userMessage' OR json_extract(item_json, '$.content[0].type') = 'text')
             ORDER BY rollout_ordinal DESC LIMIT 1",
            params![thread, kind, below],
            |r| r.get(0),
        )
        .unwrap()
    };
    println!("fork {} (ancestor {ancestor}, base {base}); others {others:?}", fork.id.native());

    let d1 = last_item(&ancestor, "agentMessage", base);
    let d2 = last_item(&ancestor, "userMessage", base);
    let deep = rows.iter().filter_map(|s| s.history_view()).max_by_key(|v| v.prefix.len()).unwrap();
    let chain: Vec<HistorySegment> = deep.prefix.iter().take(2).cloned().collect();
    let chain_threads: Vec<String> = chain.iter().map(|s| s.thread.clone()).collect();
    let saved = out.join("backup.sqlite");
    println!("longest chain: {} with prefix {:?}", deep.thread, deep.prefix);
    let steps: Vec<(&str, &str, bool, Box<dyn Fn()>)> = vec![
        (
            "D1 an answer before a fork's base changes",
            "zqxrealdone",
            true,
            Box::new(|| {
                let at = moved(&ancestor);
                h.execute(
                    "UPDATE thread_items SET item_json = json_set(item_json, '$.text', 'zqxrealdone'), updated_at_ordinal = ?3 WHERE thread_id = ?1 AND item_id = ?2",
                    params![ancestor, d1, at],
                )
                .unwrap();
            }),
        ),
        (
            "D2 an input before the base loses its type column",
            "zqxrealdtwo",
            true,
            Box::new(|| {
                let at = moved(&ancestor);
                h.execute(
                    "UPDATE thread_items SET item_type = '', item_json = json_set(item_json, '$.content[0].text', 'zqxrealdtwo'), updated_at_ordinal = ?3 WHERE thread_id = ?1 AND item_id = ?2",
                    params![ancestor, d2, at],
                )
                .unwrap();
            }),
        ),
        (
            "D3 an answer's created_at_ms is text",
            "zqxrealdthree",
            true,
            Box::new(|| {
                let thread = &others[0];
                let item = last_item(thread, "agentMessage", i64::MAX);
                let at = moved(thread);
                h.execute(
                    "UPDATE thread_items SET created_at_ms = 'unknown', item_json = json_set(item_json, '$.text', 'zqxrealdthree'), updated_at_ordinal = ?3 WHERE thread_id = ?1 AND item_id = ?2",
                    params![thread, item, at],
                )
                .unwrap();
            }),
        ),
        (
            "D4 an answer appended with the default update ordinal",
            "zqxrealdfour",
            true,
            Box::new(|| {
                let thread = &others[1];
                let (turn, last): (String, i64) = h
                    .query_row("SELECT turn_id, max(rollout_ordinal) FROM thread_items WHERE thread_id = ?1", [thread], |r| Ok((r.get(0)?, r.get(1)?)))
                    .unwrap();
                let at = next(thread).max(last + 1);
                h.execute(
                    "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type)
                     VALUES (?1, ?2, 'zqx-d4', ?3, 1790000000000, '{\"type\":\"agentMessage\",\"id\":\"zqx-d4\",\"text\":\"zqxrealdfour\",\"phase\":\"commentary\"}', 'agentMessage')",
                    params![thread, turn, at],
                )
                .unwrap();
                h.execute("UPDATE thread_history_projection_state SET next_rollout_ordinal = ?2 WHERE thread_id = ?1", params![thread, at + 1]).unwrap();
            }),
        ),
        (
            "D6 two ancestors' answers before the bases change, a backup taken first",
            "zqxrealdsix",
            true,
            Box::new(|| {
                h.execute("ATTACH ?1 AS backup", [saved.to_string_lossy()]).unwrap();
                for table in ["thread_items", "thread_turns", "thread_history_projection_state"] {
                    let marks = vec!["?"; chain_threads.len()].join(", ");
                    h.execute(
                        &format!("CREATE TABLE backup.{table} AS SELECT * FROM main.{table} WHERE thread_id IN ({marks})"),
                        rusqlite::params_from_iter(&chain_threads),
                    )
                    .unwrap();
                }
                h.execute("DETACH backup", []).unwrap();
                for segment in &chain {
                    let item = last_item(&segment.thread, "agentMessage", segment.below);
                    let at = moved(&segment.thread);
                    h.execute(
                        "UPDATE thread_items SET item_json = json_set(item_json, '$.text', 'zqxrealdsix'), updated_at_ordinal = ?3 WHERE thread_id = ?1 AND item_id = ?2",
                        params![segment.thread, item, at],
                    )
                    .unwrap();
                }
            }),
        ),
        ("D6 the backup put back", "zqxrealdsix", false, Box::new(|| restore(&h, &saved, &chain_threads))),
        ("D6 the scan after that", "zqxrealdsix", false, Box::new(|| {})),
        (
            "D8 a turn whose ordinal is no whole number, its command before another turn and its input after",
            "zqxrealdeight",
            true,
            Box::new(|| {
                let thread = &others[2];
                let at = next(thread);
                let item = |id: &str, turn: &str, n: i64, kind: &str, json: String| {
                    h.execute(
                        "INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal)
                         VALUES (?1, ?2, ?3, ?4, 1790000000000 + ?4, ?5, ?6, ?4)",
                        params![thread, turn, id, at + n, json, kind],
                    )
                    .unwrap();
                };
                let input = |id: &str, text: &str| format!(r#"{{"type":"userMessage","id":"{id}","content":[{{"type":"text","text":"{text}","text_elements":[]}}]}}"#);
                h.execute("INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status) VALUES (?1, 'zqx-d8-a', ?2, 'completed')", params![thread, at as f64 + 0.5])
                    .unwrap();
                h.execute("INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status) VALUES (?1, 'zqx-d8-b', ?2, 'completed')", params![thread, at + 3]).unwrap();
                item("zqx-d8-cmd", "zqx-d8-a", 1, "commandExecution", r#"{"type":"commandExecution","id":"zqx-d8-cmd","command":"ls","status":"completed","exitCode":0}"#.into());
                item("zqx-d8-b-u", "zqx-d8-b", 4, "userMessage", input("zqx-d8-b-u", "zqxrealdeight b"));
                item("zqx-d8-a-u", "zqx-d8-a", 5, "userMessage", input("zqx-d8-a-u", "zqxrealdeight a"));
                h.execute("UPDATE thread_history_projection_state SET next_rollout_ordinal = ?2 WHERE thread_id = ?1", params![thread, at + 6]).unwrap();
            }),
        ),
    ];
    let mut failures = 0;
    for (i, (step, text, present, change)) in steps.iter().enumerate() {
        change();
        let t = Instant::now();
        let again = scan(&mut db);
        let took = t.elapsed();
        let mut fresh = Db::open(&out.join(format!("index-{}.sqlite", i + 1))).unwrap();
        scan(&mut fresh);
        let ids: Vec<String> = fresh
            .list_sessions(&agent_session_core::index::ListFilter { provider: Some(Provider::Codex), ..Default::default() })
            .unwrap()
            .into_iter()
            .map(|s| s.id.native().to_string())
            .collect();
        let differ: Vec<&String> = ids.iter().filter(|id| messages(&db, id) != messages(&fresh, id) || facts(&db, id) != facts(&fresh, id)).collect();
        let total = |d: &Db| d.conn().query_row("SELECT count(*) FROM messages", [], |r| r.get::<_, i64>(0)).unwrap();
        let (found, expected) = (hits(&db, text), hits(&fresh, text));
        let ok = differ.is_empty() && found == expected && found.is_empty() != *present && again.conversations.unread.is_none() && total(&db) == total(&fresh);
        failures += usize::from(!ok);
        println!(
            "{step}: {} · rescan {:.3}s {:?} · rows differing from a new index {} · messages {} / new {} · hits {} / new {}",
            if ok { "agree" } else { "DIFFER" },
            took.as_secs_f64(),
            again.conversations,
            differ.len(),
            total(&db),
            total(&fresh),
            found.len(),
            expected.len()
        );
    }
    // D8: the index's inputs, its last one and the export's in one order, A's first
    let d8 = &others[2];
    let prompts: Vec<String> = messages(&db, d8).into_iter().filter(|m| m.kind == TextKind::Prompt).map(|m| m.text).collect();
    let exported = bodies(&read_transcript(&codex, &view(&db, d8)).unwrap().text, "user");
    let last = row(&db, d8).last_prompt;
    println!("D8 {d8}: index {:?} · last {last:?} · export {:?}", &prompts[prompts.len() - 2..], &exported[exported.len() - 2..]);
    assert_eq!(prompts, exported);
    assert_eq!(prompts[prompts.len() - 2..], ["zqxrealdeight a", "zqxrealdeight b"]);
    assert_eq!(last.as_deref(), Some("zqxrealdeight b"));
    assert_eq!(failures, 0);
}
