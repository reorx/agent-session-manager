//! An agy conversation's log read three ways that must agree (plan `2026-11-24-agy-integration`,
//! P2 `conversation-search.md`, R1): the cards of the detail panel (`agy::conversation`), the TXT
//! export, and the index's message rows and row facts (`index::agy_transcript`). Fixture:
//! `fixtures/agy_conv/` (`gen_fixtures.py::agy_conv_main`).

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use agent_session_core::agy::AgyDir;
use agent_session_core::agy::conversation::{
    ERROR_STEP, RESULT_STEP, SYSTEM_ORIGIN, SYSTEM_STEP, conversation_from_history, read_conversation, read_transcript,
};
use agent_session_core::claude::paths::ClaudeDir;
use agent_session_core::index::{AgyScanReport, Db, Indexer};
use agent_session_core::model::{
    ConvItem, Conversation, ExportSource, MessageRow, Origin, Reader, SessionId, SessionSummary, StepKind, TextKind, Turn, TurnEnd,
    Unreadable,
};
use common::agy_copy;

fn aid(n: u32) -> String {
    format!("a100{n:04x}-a999-4000-8000-{n:012x}")
}

fn c_rich() -> String { aid(0x31) }
fn c_sub() -> String { aid(0x32) }
fn c_partial() -> String { aid(0x33) }
fn c_empty() -> String { aid(0x34) }
fn c_gone() -> String { aid(0x35) }
fn c_hist() -> String { aid(0x36) }
fn c_nolog() -> String { aid(0x37) }
fn c_retry() -> String { aid(0x39) }

const ALPHA: &str = "/Users/me/Code/alpha";
const WRAPPERS: [&str; 6] = ["USER_REQUEST", "ADDITIONAL_METADATA", "USER_SETTINGS_CHANGE", "SYSTEM_MESSAGE", "<SKILL>", "The following is a"];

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

    fn indexer(&self) -> Indexer {
        Indexer::new(ClaudeDir::new(self.tmp.path().join("claude")), None).with_agy(self.agy.clone())
    }

    fn open(&self) -> Db {
        Db::open(&self.tmp.path().join("index.sqlite")).unwrap()
    }

    fn scan(&self, db: &mut Db) -> AgyScanReport {
        self.indexer().scan(db, &mut |_| {}).unwrap().agy.unwrap()
    }

    fn log(&self, id: &str) -> PathBuf {
        self.agy.root().join("brain").join(id).join(".system_generated/logs/transcript_full.jsonl")
    }

    fn summary_db(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(self.agy.root().join("conversation_summaries.db")).unwrap()
    }
}

fn row(db: &Db, native: &str) -> SessionSummary {
    db.session(&SessionId::agy(native)).unwrap().unwrap_or_else(|| panic!("no agy row for {native}"))
}

fn messages(db: &Db, native: &str) -> Vec<MessageRow> {
    db.messages(&SessionId::agy(native)).unwrap()
}

fn turns(conv: &Conversation) -> Vec<&Turn> {
    conv.items.iter().map(|i| match i { ConvItem::Turn(t) => t, ConvItem::Compact(_) => panic!("agy has no compaction") }).collect()
}

fn numbered(conv: &Conversation) -> Vec<&Turn> {
    turns(conv).into_iter().filter(|t| t.number.is_some()).collect()
}

/// A step as a short label: `text:…`, `thinking:…`, `tool:<name>=<arg>` with its result.
fn step_labels(t: &Turn) -> Vec<String> {
    t.steps
        .iter()
        .map(|s| match &s.kind {
            StepKind::Text(m) => format!("text:{}", m.text),
            StepKind::Thinking(m) => format!("thinking:{}", m.text),
            StepKind::Tool(c) => {
                let result = match &c.result {
                    None => "…".to_string(),
                    Some(r) if r.is_error => format!("ERR {}", r.output.text),
                    Some(r) => r.output.text.clone(),
                };
                format!("tool:{}={} -> {}", c.name, c.arg, result)
            }
        })
        .collect()
}

type Facts = (u32, String, Option<String>, Option<String>, u32, u32, BTreeMap<String, u32>, BTreeSet<String>, BTreeSet<String>, Option<u64>);
type Rows = Vec<(String, String, String, i64, String, u64, u64, Option<String>, Option<i64>, Option<i64>)>;

/// The row facts that come from the log.
fn log_facts(s: &SessionSummary) -> Facts {
    (
        s.user_msg_count,
        s.first_prompt.clone(),
        s.last_prompt.clone(),
        s.last_message.clone(),
        s.assistant_msg_count,
        s.tool_use_count,
        s.tool_counts.clone(),
        s.files_touched.clone(),
        s.models.clone(),
        s.file_size,
    )
}

/// The index's rows of a conversation without their database ids.
fn row_tuples(rows: &[MessageRow]) -> Rows {
    rows.iter()
        .map(|m| {
            (m.uuid.clone(), m.role.as_str().to_string(), m.kind.as_str().to_string(), m.ts, m.text.clone(), m.byte_offset, m.byte_len, m.model.clone(), m.input_tokens, m.output_tokens)
        })
        .collect()
}

// ---- the cards ---------------------------------------------------------------------------------

#[test]
fn cards_follow_the_log_record_by_record() {
    let c = Conv::new();
    let conv = read_conversation(&c.log(&c_rich()), None).unwrap();
    assert_eq!(conv.skipped_lines, 1, "the broken line");
    let cards = turns(&conv);
    assert_eq!(cards.iter().map(|t| t.number).collect::<Vec<_>>(), [None, Some(1), None, Some(2), Some(3), Some(4)]);

    // a system message before the first input and one between turns: automatic cards with its text
    let (start, between) = (cards[0], cards[2]);
    assert_eq!((start.origin.as_deref(), start.prompt.text.as_str()), (Some(SYSTEM_ORIGIN), "Session started in /Users/me/Code/alpha"));
    assert_eq!((between.origin.as_deref(), between.prompt.text.as_str()), (Some(SYSTEM_ORIGIN), "Background task finished: cargo build"));
    assert!(start.steps.is_empty() && between.steps.is_empty());

    let t1 = cards[1];
    assert_eq!(t1.prompt.text, "Fix the parser\nplease");
    assert_eq!(
        step_labels(t1),
        [
            "thinking:Need to look at the parser first".to_string(),
            "text:Let me read the parser.".into(),
            format!("tool:read_file={ALPHA}/src/parse.rs L1-40 -> Created At: 2026-11-20T10:00:03Z\nCompleted At: 2026-11-20T10:00:03Z\nfn parse() {{}}"),
            "tool:run_command=Run parser tests -> ERR exit status 101".into(),
            format!("tool:{SYSTEM_STEP}=Reminder: keep edits small. -> Reminder: keep edits small."),
            format!("tool:edit_file={ALPHA}/src/parse.rs -> ERR target not found"),
            format!("tool:write_file={ALPHA}/src/parse_new.rs -> Wrote file"),
        ]
    );
    assert_eq!(t1.reply.as_ref().map(|r| r.text.text.as_str()), Some("Fixed: the parser now handles empty input."));
    assert!(matches!(t1.end, TurnEnd::Completed));
    // a call's input: its summary, its command, then the rest as agy wrote them
    let StepKind::Tool(run) = &t1.steps[3].kind else { panic!() };
    let input: Vec<String> = run.input.iter().map(|l| format!("{:?}={}", l.kind, l.text.text)).collect();
    assert_eq!(input, ["Description=Run parser tests", "Command=cargo test parse", "Field(\"WaitMsBeforeAsync\")=500"]);

    let t2 = cards[3];
    assert_eq!(t2.prompt.text, "Now add tests for <b>empty</b> input", "the skill in its metadata is not the prompt");
    assert_eq!(
        step_labels(t2),
        [
            "text:Building first.".to_string(),
            "tool:run_command=Build in background -> Tool is running as a background task".into(),
            format!("tool:edit_file={ALPHA}/Cargo.toml -> Tool is running as a background task"),
            format!("tool:{ERROR_STEP}=API error (attempt 1): 503 overloaded -> ERR API error (attempt 1): 503 overloaded"),
            format!("tool:edit_file={ALPHA}/tests/parse.rs -> Edited\n[image/png: step_18_media_0.png]"),
            "tool:CHECKPOINT=Checkpoint saved -> Checkpoint saved".into(),
            format!("tool:{RESULT_STEP}=orphan output -> orphan output"),
            "thinking:Tests pass now".into(),
        ]
    );
    assert_eq!(t2.reply.as_ref().map(|r| r.text.text.as_str()), Some("Tests added."));

    // the turn ends on an API error; the second call never had its result
    let t3 = cards[4];
    assert_eq!(t3.prompt.text, "Ship it");
    assert_eq!(step_labels(t3), ["tool:mcp_weather_get_weather=Check weather -> Sunny", "tool:search_web=agy release notes -> …"]);
    assert!(matches!(&t3.end, TurnEnd::ApiError { text, .. } if text == "API error (attempt 3): quota exceeded"), "{:?}", t3.end);
    assert!(t3.reply.is_none());

    // only wrappers: a turn without text; the agent was still working when the log ends
    let t4 = cards[5];
    assert_eq!((t4.prompt.text.as_str(), step_labels(t4)), ("", vec!["tool:run_command=git status -> …".to_string()]));
    assert!(matches!(t4.end, TurnEnd::InProgress));

    for t in &cards {
        let texts = std::iter::once(t.prompt.text.clone()).chain(step_labels(t)).chain(t.reply.iter().map(|r| r.text.text.clone()));
        for text in texts {
            assert!(!WRAPPERS.iter().any(|w| text.contains(w)), "a wrapper is left in {text:?}");
        }
    }
    assert_eq!(t1.ts, Some(ms("2026-11-20T10:00:01Z")));
    assert_eq!(t2.last_ts, Some(ms("2026-11-20T10:00:28Z")));
}

/// An API error agy retried, then a reply of text alone, no thinking and no call (the frozen
/// copy's `0f6c4843`, agy-p2-verify): the reply is the card's, the error a step of it, as when the
/// retry thinks first. The cards had ended on the error and kept the reply aside, which the panel
/// did not show while the row, the export and a search had it (agy-p2-search-r2).
#[test]
fn a_plain_reply_after_a_retried_api_error_is_the_card_s_reply() {
    let c = Conv::new();
    let id = c_retry();
    let conv = read_conversation(&c.log(&id), None).unwrap();
    let cards = turns(&conv);
    assert_eq!(cards.len(), 1);
    let t = cards[0];
    assert_eq!((t.number, t.prompt.text.as_str()), (Some(1), "Reply with exactly: pong"));
    let error = "API error (attempt 1): request failed: EOF";
    assert_eq!(step_labels(t), [format!("tool:{ERROR_STEP}={error} -> ERR {error}")]);
    assert_eq!(t.reply.as_ref().map(|r| r.text.text.as_str()), Some("pong"));
    assert!(matches!(t.end, TurnEnd::Completed), "{:?}", t.end);

    // what the row and the export say
    let mut db = c.open();
    c.scan(&mut db);
    assert_eq!(row(&db, &id).last_message.as_deref(), Some("pong"));
    let export = read_transcript(&c.log(&id), &id).unwrap();
    assert!(export.text.contains("<agent>\npong\n</agent>"), "{}", export.text);
}

#[test]
fn the_export_is_the_numbered_turns_of_the_cards() {
    let c = Conv::new();
    let id = c_rich();
    let export = read_transcript(&c.log(&id), &id).unwrap();
    let want = format!(
        "<transcript session_id=\"{id}\">\n\n\
         <user>\nFix the parser\nplease\n</user>\n\n\
         <turn-summary>\nCalled edit_file 1 time, read_file 1 time, run_command 1 time, write_file 1 time.\n</turn-summary>\n\
         <agent>\nFixed: the parser now handles empty input.\n</agent>\n\n\
         <user>\nNow add tests for <b>empty</b> input\n</user>\n\n\
         <turn-summary>\nCalled edit_file 2 times, run_command 1 time.\n</turn-summary>\n\
         <agent>\nTests added.\n</agent>\n\n\
         <user>\nShip it\n</user>\n\n\
         <turn-summary>\nCalled mcp_weather_get_weather 1 time, search_web 1 time.\n</turn-summary>\n\
         <agent status=\"missing\">\n[No final response recorded]\n</agent>\n\n\
         <user>\n\n</user>\n\n\
         <turn-summary>\nCalled run_command 1 time.\n</turn-summary>\n\
         <agent status=\"missing\">\n[No final response recorded]\n</agent>\n\n\
         </transcript>\n"
    );
    assert_eq!(export.text, want);
    assert_eq!(export.skipped_lines, 1);
    let conv = read_conversation(&c.log(&id), None).unwrap();
    assert_eq!(export.text.matches("<user>").count(), numbered(&conv).len());

    // a subagent of system messages only: nothing to export; neither has an empty log
    for id in [c_sub(), c_empty()] {
        assert_eq!(read_transcript(&c.log(&id), &id).unwrap().text, format!("<transcript session_id=\"{id}\">\n\n</transcript>\n"));
    }
}

#[test]
fn a_log_that_is_not_there_is_gone() {
    let c = Conv::new();
    let missing = c.agy.root().join("brain/nope/.system_generated/logs/transcript_full.jsonl");
    assert_eq!(read_conversation(&missing, None).err(), Some(Unreadable::Gone));
    assert_eq!(read_transcript(&missing, "nope").err(), Some(Unreadable::Gone));
}

#[test]
fn a_subagent_of_system_messages_and_an_empty_log() {
    let c = Conv::new();
    let sub = read_conversation(&c.log(&c_sub()), None).unwrap();
    let cards = turns(&sub);
    assert_eq!(cards.len(), 1);
    assert_eq!((cards[0].number, cards[0].origin.as_deref()), (None, Some(SYSTEM_ORIGIN)));
    assert_eq!(cards[0].prompt.text, "You are a subagent. Run the shell command for your parent.");
    assert_eq!(step_labels(cards[0]), [format!("tool:{SYSTEM_STEP}=Reminder: report back when done. -> Reminder: report back when done.")]);

    let empty = read_conversation(&c.log(&c_empty()), None).unwrap();
    assert!(empty.items.is_empty());
    assert_eq!((empty.bytes, empty.skipped_lines), (0, 0));
}

// ---- the index agrees with the cards (R1) ------------------------------------------------------

#[test]
fn the_index_counts_the_turns_the_cards_number_and_previews_their_prompts() {
    let c = Conv::new();
    let mut db = c.open();
    let report = c.scan(&mut db);
    assert_eq!((report.transcripts_full, report.transcripts_appended), (7, 0), "every log is read once, in full");

    let id = c_rich();
    let s = row(&db, &id);
    let conv = read_conversation(&c.log(&id), None).unwrap();
    let cards = numbered(&conv);
    let export = read_transcript(&c.log(&id), &id).unwrap();
    assert_eq!(s.user_msg_count as usize, cards.len());
    assert_eq!(export.text.matches("<user>").count(), cards.len());
    let prompts: Vec<&str> = cards.iter().map(|t| t.prompt.text.as_str()).filter(|p| !p.is_empty()).collect();
    assert_eq!(s.first_prompt, prompts[0], "the log's first input, not agy's summary of it");
    assert_eq!(s.last_prompt.as_deref(), prompts.last().copied(), "the last input with text");
    let last_reply = turns(&conv).iter().rev().find_map(|t| t.reply.as_ref()).map(|r| r.text.text.clone());
    assert_eq!(s.last_message, last_reply);
    assert_eq!(s.assistant_msg_count, 4, "responses with text");
    assert_eq!(s.tool_use_count, 10);
    let tools: BTreeMap<String, u32> =
        [("edit_file", 3), ("mcp_weather_get_weather", 1), ("read_file", 1), ("run_command", 3), ("search_web", 1), ("write_file", 1)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
    assert_eq!(s.tool_counts, tools);
    let files: BTreeSet<String> = [format!("{ALPHA}/src/parse_new.rs"), format!("{ALPHA}/tests/parse.rs")].into_iter().collect();
    assert_eq!(s.files_touched, files, "only edits and writes that succeeded");
    // the edit of Cargo.toml was still running in the background when its result was written:
    // agy reports its end later in a system message, which says nothing of a file
    assert!(!s.files_touched.contains(&format!("{ALPHA}/Cargo.toml")), "a background edit touched no file yet");
    assert_eq!(s.models, ["gemini-3-flash", "gemini-3-pro"].into_iter().map(String::from).collect());
    assert_eq!(s.file_size, Some(std::fs::metadata(c.log(&id)).unwrap().len()));

    // a prompt row for each numbered card, in order; system messages are other user text
    let rows = messages(&db, &id);
    let of = |kind: TextKind| rows.iter().filter(|m| m.kind == kind).map(|m| m.text.clone()).collect::<Vec<_>>();
    assert_eq!(of(TextKind::Prompt), cards.iter().map(|t| t.prompt.text.clone()).collect::<Vec<_>>());
    assert_eq!(
        of(TextKind::Other),
        ["Session started in /Users/me/Code/alpha", "Reminder: keep edits small.", "Background task finished: cargo build"]
    );
    assert!(rows.iter().filter(|m| m.kind == TextKind::Other).all(|m| m.role.as_str() == "user"));
    assert_eq!(of(TextKind::Thinking), ["Need to look at the parser first", "Tests pass now"]);
    // a response's text is a step or the reply of a card
    let mut card_texts = Vec::new();
    for t in turns(&conv) {
        for step in &t.steps {
            if let StepKind::Text(m) = &step.kind {
                card_texts.push(m.text.clone());
            }
        }
        card_texts.extend(t.reply.iter().map(|r| r.text.text.clone()));
    }
    let mut replies = of(TextKind::Reply);
    replies.sort();
    card_texts.sort();
    assert_eq!(replies, card_texts);
    for m in &rows {
        assert!(!WRAPPERS.iter().any(|w| m.text.contains(w)), "a wrapper is left in {:?}", m.text);
    }

    // each row points at its own line, of the step it names
    let bytes = std::fs::read(c.log(&id)).unwrap();
    for m in &rows {
        let line = &bytes[m.byte_offset as usize..(m.byte_offset + m.byte_len) as usize];
        let record: serde_json::Value = serde_json::from_slice(line).unwrap();
        let step = m.uuid.split(':').nth(1).unwrap();
        assert_eq!(record["step_index"].to_string(), step, "{}", m.uuid);
        assert_eq!(bytes.get((m.byte_offset + m.byte_len) as usize), Some(&b'\n'));
    }
    let planner = rows.iter().find(|m| m.uuid == "agy:2:r").unwrap();
    assert_eq!((planner.model.as_deref(), planner.input_tokens, planner.output_tokens), (Some("gemini-3-pro"), Some(1200), Some(80)));
}

#[test]
fn a_subagent_of_system_messages_has_no_turn_and_an_empty_log_keeps_agys_preview() {
    let c = Conv::new();
    let mut db = c.open();
    c.scan(&mut db);
    let sub = row(&db, &c_sub());
    assert_eq!((sub.user_msg_count, sub.first_prompt.as_str(), sub.last_prompt.as_deref()), (0, "", None));
    assert_eq!(messages(&db, &c_sub()).iter().map(|m| m.kind).collect::<Vec<_>>(), [TextKind::Other, TextKind::Other]);

    // no input in the log yet: agy's preview stands, nothing is counted
    let empty = row(&db, &c_empty());
    assert_eq!((empty.user_msg_count, empty.first_prompt.as_str()), (0, "Typed before the log"));
    assert_eq!(empty.locator().reader(), Reader::AgyTranscript);
    assert!(messages(&db, &c_empty()).is_empty());
}

#[test]
fn an_unfinished_last_line_is_read_once_it_is_complete() {
    let c = Conv::new();
    let mut db = c.open();
    c.scan(&mut db);
    let id = c_partial();
    let s = row(&db, &id);
    assert_eq!((s.user_msg_count, s.last_prompt.as_deref()), (1, Some("Start the job")));
    assert!(!messages(&db, &id).iter().any(|m| m.text.contains("half")));
    let conv = read_conversation(&c.log(&id), None).unwrap();
    assert_eq!((numbered(&conv).len(), conv.skipped_lines), (1, 0), "the unfinished line is no broken line");
    assert_eq!(conv.bytes, std::fs::metadata(c.log(&id)).unwrap().len());

    let mut f = std::fs::OpenOptions::new().append(true).open(c.log(&id)).unwrap();
    f.write_all(b"ish\\n</USER_REQUEST>\"}\n").unwrap();
    drop(f);
    let report = c.scan(&mut db);
    assert_eq!((report.transcripts_full, report.transcripts_appended), (0, 1));
    let s = row(&db, &id);
    assert_eq!((s.user_msg_count, s.last_prompt.as_deref()), (2, Some("halfish")));
    assert_eq!(numbered(&read_conversation(&c.log(&id), None).unwrap()).len(), 2);
}

// ---- incremental == full -----------------------------------------------------------------------

/// The facts and rows a fresh index has of a log with `bytes`.
fn fresh(bytes: &[u8]) -> (Facts, Rows) {
    let c = Conv::new();
    std::fs::write(c.log(&c_rich()), bytes).unwrap();
    let mut db = c.open();
    c.scan(&mut db);
    (log_facts(&row(&db, &c_rich())), row_tuples(&messages(&db, &c_rich())))
}

/// Every place a log of `bytes` can be cut: line ends, and the middle of each line.
fn cuts(bytes: &[u8]) -> Vec<usize> {
    let mut out = vec![0];
    let mut start = 0;
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'\n' {
            out.push((start + i) / 2);
            out.push(i + 1);
            start = i + 1;
        }
    }
    out.sort();
    out.dedup();
    out
}

#[test]
fn reading_a_growing_log_on_from_where_it_was_equals_reading_it_whole() {
    let c = Conv::new();
    let full = std::fs::read(c.log(&c_rich())).unwrap();
    let want = fresh(&full);
    for cut in cuts(&full).into_iter().filter(|cut| *cut < full.len()) {
        let c = Conv::new();
        let log = c.log(&c_rich());
        std::fs::write(&log, &full[..cut]).unwrap();
        let mut db = c.open();
        c.scan(&mut db);
        let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        f.write_all(&full[cut..]).unwrap();
        drop(f);
        let report = c.scan(&mut db);
        assert_eq!((report.transcripts_full, report.transcripts_appended), (0, 1), "cut at {cut}: read on");
        let got = (log_facts(&row(&db, &c_rich())), row_tuples(&messages(&db, &c_rich())));
        assert_eq!(got.0, want.0, "facts after a cut at {cut}");
        assert_eq!(got.1, want.1, "rows after a cut at {cut}");
    }
}

#[test]
fn three_reads_of_a_growing_log_equal_one() {
    let full = std::fs::read(Conv::new().log(&c_rich())).unwrap();
    let want = fresh(&full);
    let points = cuts(&full);
    for (i, a) in points.iter().enumerate().step_by(3) {
        let b = points[(i + points.len()) / 2];
        if b <= *a {
            continue;
        }
        let c = Conv::new();
        let log = c.log(&c_rich());
        let mut db = c.open();
        std::fs::write(&log, &full[..*a]).unwrap();
        c.scan(&mut db);
        std::fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(&full[*a..b]).unwrap();
        c.scan(&mut db);
        std::fs::OpenOptions::new().append(true).open(&log).unwrap().write_all(&full[b..]).unwrap();
        c.scan(&mut db);
        assert_eq!((log_facts(&row(&db, &c_rich())), row_tuples(&messages(&db, &c_rich()))), want, "cuts at {a} and {b}");
    }
}

#[test]
fn a_log_cut_short_rewritten_or_replaced_is_read_again_whole() {
    let c = Conv::new();
    let log = c.log(&c_rich());
    let full = std::fs::read(&log).unwrap();
    let mut db = c.open();
    c.scan(&mut db);

    // cut short: what is left is all there is
    let three = full.iter().enumerate().filter(|(_, b)| **b == b'\n').nth(2).unwrap().0 + 1;
    std::fs::write(&log, &full[..three]).unwrap();
    let report = c.scan(&mut db);
    assert_eq!((report.transcripts_full, report.transcripts_appended), (1, 0));
    assert_eq!((log_facts(&row(&db, &c_rich())), row_tuples(&messages(&db, &c_rich()))), fresh(&full[..three]));

    // the same size, other bytes at the end: no reading on from a place that moved
    std::fs::write(&log, &full).unwrap();
    c.scan(&mut db);
    let other = String::from_utf8(full.clone()).unwrap().replace("Ship it", "Ship us");
    std::fs::write(&log, other.as_bytes()).unwrap();
    bump_mtime(&log);
    let report = c.scan(&mut db);
    assert_eq!((report.transcripts_full, report.transcripts_appended), (1, 0));
    assert_eq!(row(&db, &c_rich()).last_prompt.as_deref(), Some("Ship us"));
    assert_eq!((log_facts(&row(&db, &c_rich())), row_tuples(&messages(&db, &c_rich()))), fresh(other.as_bytes()));

    // another file in its place (agy wrote a new one), longer than the old
    let replaced = log.with_extension("new");
    let mut bytes = full[..three].to_vec();
    bytes.extend_from_slice(b"{\"step_index\":99,\"type\":\"USER_INPUT\",\"content\":\"A new start, long enough to pass the old size easily\"}\n");
    bytes.extend_from_slice(&full);
    std::fs::write(&replaced, &bytes).unwrap();
    std::fs::rename(&replaced, &log).unwrap();
    let report = c.scan(&mut db);
    assert_eq!((report.transcripts_full, report.transcripts_appended), (1, 0));
    assert_eq!((log_facts(&row(&db, &c_rich())), row_tuples(&messages(&db, &c_rich()))), fresh(&bytes));

    // nothing changed: the log is not opened again
    let report = c.scan(&mut db);
    assert_eq!((report.transcripts_counted, report.transcripts_full, report.transcripts_appended, report.written), (0, 0, 0, 0));
}

fn bump_mtime(path: &Path) {
    let later = std::fs::metadata(path).unwrap().modified().unwrap() + std::time::Duration::from_secs(5);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(later).unwrap();
}

#[test]
fn a_rebuild_writes_the_same_rows_and_files_again() {
    let c = Conv::new();
    let mut db = c.open();
    c.scan(&mut db);
    let before = (log_facts(&row(&db, &c_rich())), row_tuples(&messages(&db, &c_rich())));
    c.indexer().rebuild(&mut db, &mut |_| {}).unwrap();
    assert_eq!((log_facts(&row(&db, &c_rich())), row_tuples(&messages(&db, &c_rich()))), before);
    assert_eq!(db.session(&SessionId::agy(&c_rich())).unwrap().unwrap().files_touched.len(), 2);
}

// ---- deleted and history-only conversations ----------------------------------------------------

#[test]
fn a_deleted_conversation_whose_log_is_there_stays_readable() {
    let c = Conv::new();
    let mut db = c.open();
    c.scan(&mut db);
    let id = c_gone();
    let rows_before = row_tuples(&messages(&db, &id));
    assert_eq!(rows_before.len(), 2);

    // agy removed its summary row only (C8): the log is still there and still read
    c.summary_db().execute("DELETE FROM conversation_summaries WHERE conversation_id = ?1", [&id]).unwrap();
    c.scan(&mut db);
    let s = row(&db, &id);
    assert_eq!(s.origin, Origin::History);
    let log = c.log(&id);
    assert_eq!(s.agy.as_ref().unwrap().transcript_path.as_deref(), Some(log.as_path()));
    assert_eq!(s.file_path.as_deref(), Some(log.as_path()));
    let locator = s.locator();
    assert_eq!((locator.reader(), locator.unreadable()), (Reader::AgyTranscript, None));
    assert_eq!(locator.export_source(), Some(ExportSource::Agy(log.clone())));
    assert_eq!(locator.reveal_path(), Some(log.as_path()));
    assert_eq!((s.user_msg_count, s.first_prompt.as_str(), s.last_message.as_deref()), (1, "Remember this", Some("Noted")));
    assert_eq!(row_tuples(&messages(&db, &id)), rows_before);

    // then its log too: only what ASM kept of it
    std::fs::remove_dir_all(c.agy.root().join("brain").join(&id)).unwrap();
    c.scan(&mut db);
    let s = row(&db, &id);
    let locator = s.locator();
    assert_eq!((locator.reader(), locator.unreadable()), (Reader::Unsupported, Some(Unreadable::Deleted)));
    assert_eq!(locator.export_source(), None);
    assert_eq!((s.user_msg_count, s.first_prompt.as_str()), (1, "Remember this"), "the ledger keeps the log's facts");
    assert!(messages(&db, &id).is_empty(), "no rows of a log that is gone");
}

#[test]
fn a_conversation_left_only_in_history_reads_its_prompts() {
    let c = Conv::new();
    let mut db = c.open();
    c.scan(&mut db);

    let hist = row(&db, &c_hist());
    let locator = hist.locator();
    assert_eq!((locator.reader(), locator.unreadable()), (Reader::AgyHistory, Some(Unreadable::Deleted)));
    assert_eq!(locator.export_source(), None);
    let conv = conversation_from_history(&c.agy, &c_hist(), None).unwrap();
    assert!(conv.history_only);
    let cards = numbered(&conv);
    assert_eq!(cards.iter().map(|t| t.prompt.text.as_str()).collect::<Vec<_>>(), ["Only history knows 1", "Only history knows 2"]);
    assert_eq!((cards[0].ts, cards[1].ts), (Some(ms("2026-11-10T09:00:00Z")), None), "no time is no 1970");

    // agy has it but no log: its follow-ups
    let nolog = row(&db, &c_nolog());
    let locator = nolog.locator();
    assert_eq!((locator.reader(), locator.unreadable()), (Reader::AgyHistory, Some(Unreadable::NoTranscript)));
    let conv = conversation_from_history(&c.agy, &c_nolog(), None).unwrap();
    assert_eq!(numbered(&conv).iter().map(|t| t.prompt.text.as_str()).collect::<Vec<_>>(), ["Follow-up of the early one"]);

    // a live conversation with its log reads the log
    let rich = row(&db, &c_rich());
    let locator = rich.locator();
    assert_eq!((locator.reader(), locator.unreadable()), (Reader::AgyTranscript, None));
    assert_eq!(locator.export_source(), Some(ExportSource::Agy(c.log(&c_rich()))));
    assert_eq!(locator.record_file(), None, "no Claude record file");
}

/// The calls the export lists after each turn (`Called a 1 time, b 2 times.`), added up by tool.
fn export_calls(text: &str) -> BTreeMap<String, usize> {
    let mut calls = BTreeMap::new();
    for line in text.lines().filter_map(|l| l.strip_prefix("Called ")?.strip_suffix('.')) {
        for call in line.split(", ") {
            let mut words = call.rsplitn(3, ' ');
            let (_times, count, name) = (words.next(), words.next().unwrap(), words.next().unwrap());
            *calls.entry(name.to_string()).or_default() += count.parse::<usize>().unwrap();
        }
    }
    calls
}

/// The calls of the cards, by tool: their tool steps that are no record shown as a step.
fn card_calls(conv: &Conversation) -> BTreeMap<String, usize> {
    let mut calls = BTreeMap::new();
    for t in turns(conv) {
        for step in &t.steps {
            if let StepKind::Tool(call) = &step.kind
                && !call.record
            {
                *calls.entry(call.name.clone()).or_default() += 1;
            }
        }
    }
    calls
}

/// r1 (agy-p2-app, review P2): a tool step of the cards is a call when the export counts it
/// (`ToolStep::call`, carried out as `ToolCall::record`), whatever its name: a call agy wrote
/// without a name or arguments is one, a record of a type no version knows is none, even in
/// lower case; the system messages, API errors and results no call waited for are records.
#[test]
fn a_tool_step_is_a_call_when_the_export_counts_it() {
    let c = Conv::new();
    let mut compared = 0;
    for entry in std::fs::read_dir(c.agy.root().join("brain")).unwrap() {
        let id = entry.unwrap().file_name().to_string_lossy().into_owned();
        let log = c.log(&id);
        if !log.exists() {
            continue;
        }
        let conv = read_conversation(&log, None).unwrap();
        assert_eq!(card_calls(&conv), export_calls(&read_transcript(&log, &id).unwrap().text), "{id}");
        compared += 1;
    }
    assert!(compared >= 5, "{compared} logs");
    let rich = read_conversation(&c.log(&c_rich()), None).unwrap();
    let records: BTreeSet<String> = turns(&rich)
        .iter()
        .flat_map(|t| &t.steps)
        .filter_map(|s| match &s.kind {
            StepKind::Tool(call) if call.record => Some(call.name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(records, [SYSTEM_STEP, ERROR_STEP, RESULT_STEP, "CHECKPOINT"].map(String::from).into(), "the rich log's records");

    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("transcript_full.jsonl");
    let steps = |lines: &[&str]| {
        std::fs::write(&log, lines.join("\n") + "\n").unwrap();
        let conv = read_conversation(&log, None).unwrap();
        let steps: Vec<(String, bool)> = turns(&conv).iter().flat_map(|t| &t.steps).filter_map(|s| match &s.kind {
            StepKind::Tool(call) => Some((call.name.clone(), call.record)),
            _ => None,
        }).collect();
        (steps, card_calls(&conv) == export_calls(&read_transcript(&log, "x").unwrap().text))
    };
    let prompt = r#"{"step_index":0,"type":"USER_INPUT","created_at":"2026-11-20T10:00:00Z","content":"<USER_REQUEST>go</USER_REQUEST>"}"#;
    let done = r#"{"step_index":9,"type":"PLANNER_RESPONSE","created_at":"2026-11-20T10:00:09Z","content":"done"}"#;
    let nameless = [prompt, r#"{"step_index":1,"type":"PLANNER_RESPONSE","created_at":"2026-11-20T10:00:01Z","tool_calls":[7]}"#,
        r#"{"step_index":2,"type":"GENERIC","created_at":"2026-11-20T10:00:02Z","content":"ok"}"#, done];
    assert_eq!(steps(&nameless), (vec![("?".to_string(), false)], true), "a call without a name or arguments");
    let lower = [prompt, r#"{"step_index":1,"type":"checkpoint","created_at":"2026-11-20T10:00:01Z","content":"saved"}"#, done];
    assert_eq!(steps(&lower), (vec![("checkpoint".to_string(), true)], true), "a record of a type no version knows");
}

/// r1 (agy-p2-app, review P5): when agy's `history.jsonl` cannot be read, the reason names it,
/// not the conversation's transcript log.
#[test]
fn history_that_cannot_be_read_is_said_to_be_the_input_history() {
    let c = Conv::new();
    let history = c.agy.history_file();
    std::fs::remove_file(&history).unwrap();
    std::fs::create_dir(&history).unwrap();
    let err = conversation_from_history(&c.agy, &c_hist(), None).unwrap_err();
    assert!(matches!(err, Unreadable::HistoryUnavailable(_)), "{err:?}");
    let reason = err.reason_for(agent_session_core::model::Provider::Agy);
    assert!(reason.starts_with("Antigravity's input history (history.jsonl) cannot be read now: "), "{reason}");
    assert!(!reason.contains("transcript"), "{reason}");
    assert!(err.reason_for(agent_session_core::model::Provider::Codex).contains("history.jsonl"));
}

fn ms(iso: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(iso).unwrap().timestamp_millis()
}

/// R1 on a frozen copy of `~/.gemini/antigravity-cli` (read only): for every row with a log, the
/// index's turns and prompt rows, the numbered cards and the export's turns and replies agree, and
/// no card keeps a reply behind an API error box; prints the cards whose reply follows a retried
/// error, and how long the largest log takes to read into cards and into the export.
/// `ASM_REAL_AGY=<root> cargo test --release -p agent-session-core --test agy_conversation real_agy_logs -- --ignored --nocapture`
#[test]
#[ignore]
fn real_agy_logs_agree_with_their_rows() {
    let root = PathBuf::from(std::env::var("ASM_REAL_AGY").expect("set ASM_REAL_AGY"));
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("claude/projects")).unwrap();
    let mut db = Db::open(&tmp.path().join("index.sqlite")).unwrap();
    let started = std::time::Instant::now();
    let report = Indexer::new(ClaudeDir::new(tmp.path().join("claude")), None).with_agy(AgyDir::new(&root)).scan(&mut db, &mut |_| {}).unwrap();
    let agy = report.agy.unwrap();
    println!("scan: {:?}, {} logs read in full, {} message rows", started.elapsed(), agy.transcripts_full, agy.transcript_rows);
    let rows = db.list_sessions(&agent_session_core::index::ListFilter { provider: Some(agent_session_core::model::Provider::Agy), ..Default::default() }).unwrap();
    let mut largest: Option<(u64, PathBuf, String)> = None;
    let mut checked = 0;
    for s in &rows {
        let Some(log) = s.locator().agy_log().map(Path::to_path_buf) else { continue };
        let id = s.id.native().to_string();
        let conv = read_conversation(&log, None).unwrap();
        let cards = numbered(&conv);
        let export = read_transcript(&log, &id).unwrap();
        let prompt_rows: Vec<String> = messages(&db, &id).into_iter().filter(|m| m.kind == TextKind::Prompt).map(|m| m.text).collect();
        assert_eq!(s.user_msg_count as usize, cards.len(), "{id}");
        assert_eq!(export.text.matches("<user>\n").count(), cards.len(), "{id}");
        assert_eq!(prompt_rows, cards.iter().map(|t| t.prompt.text.clone()).collect::<Vec<_>>(), "{id}");
        let first = cards.iter().map(|t| t.prompt.text.as_str()).find(|p| !p.is_empty());
        if let Some(first) = first {
            assert_eq!(s.first_prompt, first, "{id}");
        }
        // a card with a reply shows it: it does not end on an API error, whose box the panel
        // would show in its place (agy-p2-search-r2); the export's replies are the cards'
        let all = turns(&conv);
        assert!(!all.iter().any(|t| t.reply.is_some() && matches!(t.end, TurnEnd::ApiError { .. })), "{id}: a reply behind an error box");
        assert_eq!(export.text.matches("<agent>\n").count(), all.iter().filter(|t| t.reply.is_some()).count(), "{id}");
        let retried = all.iter().filter(|t| t.reply.is_some() && t.steps.last().is_some_and(|s| matches!(&s.kind, StepKind::Tool(c) if c.name == ERROR_STEP))).count();
        if retried > 0 {
            println!("{id}: {retried} card(s) whose reply follows a retried API error");
        }
        let size = std::fs::metadata(&log).unwrap().len();
        println!("{id} {size:>8} B  turns {:>2}  cards {:>3}  skipped {}", cards.len(), conv.items.len(), conv.skipped_lines);
        if largest.as_ref().is_none_or(|(n, _, _)| size > *n) {
            largest = Some((size, log, id));
        }
        checked += 1;
    }
    println!("{checked} rows with a log agree");
    let (size, log, id) = largest.expect("a log");
    let time = |f: &dyn Fn()| {
        let mut runs: Vec<std::time::Duration> = (0..7).map(|_| { let t = std::time::Instant::now(); f(); t.elapsed() }).collect();
        runs.sort();
        (runs[0], runs[3])
    };
    let read = time(&|| drop(std::fs::read(&log).unwrap()));
    let cards = time(&|| drop(read_conversation(&log, None).unwrap()));
    let export = time(&|| drop(read_transcript(&log, &id).unwrap()));
    println!("largest log {id}: {size} B; read min {:?} median {:?}; read + cards min {:?} median {:?}; read + export min {:?} median {:?}", read.0, read.1, cards.0, cards.1, export.0, export.1);
}
