use std::path::Path;
use agent_session_core::claude::conversation::{read_conversation, tool_arg, tool_input_lines, ENTRY_CHARS, RESULT_CHARS};
use agent_session_core::model::*;
use agent_session_core::search::{Matcher, regex::ToolLineKind};
use serde_json::{json, Value};

fn fixture(matcher: Option<&Matcher>) -> Conversation {
    read_conversation(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/conversation.jsonl")), matcher).unwrap()
}
fn turn(c: &Conversation, i: usize) -> &Turn {
    let ConvItem::Turn(t) = &c.items[i] else { panic!("expected turn") }; t
}
fn tool(c: &Conversation, i: usize) -> &ToolCall {
    let StepKind::Tool(t) = &turn(c, 1).steps[i].kind else { panic!("expected tool") }; t
}
#[path = "support/cache_store.rs"]
mod cache_store;

fn read(rows: Vec<Value>) -> Conversation {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.jsonl");
    let text = rows.iter().map(|r| format!("{r}\n")).collect::<String>();
    std::fs::write(&path, &text).unwrap();
    let conversation = read_conversation(&path, None).unwrap();
    cache_store::check(text.as_bytes(), &conversation);
    conversation
}
fn u(s: &str) -> Value { json!({"type":"user","message":{"content":s}}) }
fn a(s: &str) -> Value { json!({"type":"assistant","message":{"content":[{"type":"text","text":s}]}}) }

#[test]
fn turns_start_at_human_inputs_and_are_numbered_from_one() {
    let c = fixture(None);
    assert_eq!(turn(&c, 1).number, Some(1)); assert_eq!(turn(&c, 2).number, Some(2));
    assert_eq!(c.items.len(), 5);
}
#[test]
fn steps_keep_file_order_and_the_last_text_only_message_is_the_reply() {
    let c = fixture(None); let t = turn(&c, 1);
    assert_eq!(t.steps.len(), 5);
    assert!(matches!(t.steps[0].kind, StepKind::Thinking(_)));
    assert!(matches!(&t.steps[1].kind, StepKind::Text(m) if m.text == "working"));
    assert!(matches!(t.end, TurnEnd::Completed));
}
#[test]
fn a_reply_written_as_two_records_of_one_message_is_joined() {
    assert_eq!(turn(&fixture(None), 1).reply.as_ref().unwrap().text.text, "reply needle\n\nsecond block");
}
#[test]
fn a_tool_result_is_attached_to_the_call_it_answers() {
    let c = fixture(None);
    assert!(tool(&c, 2).result.as_ref().unwrap().output.text.starts_with("line\n"));
    assert_eq!(tool(&c, 3).result.as_ref().unwrap().output.text, "array result");
}
#[test]
fn a_tool_result_without_its_call_becomes_a_step_of_its_own() {
    let c = fixture(None); assert_eq!(tool(&c, 4).name, "?");
    assert_eq!(tool(&c, 4).result.as_ref().unwrap().output.text, "orphan");
}
#[test]
fn a_failed_tool_call_is_marked() { assert!(tool(&fixture(None), 2).result.as_ref().unwrap().is_error); }
#[test]
fn an_interruption_ends_the_turn_without_starting_a_new_one() {
    let c = fixture(None); assert!(matches!(turn(&c, 2).end, TurnEnd::Interrupted { .. }));
    assert!(turn(&c, 2).reply.is_none());
}
#[test]
fn an_api_error_ends_the_turn_and_a_later_reply_clears_it() {
    assert!(matches!(turn(&fixture(None), 3).end, TurnEnd::ApiError { .. }));
    let err = json!({"type":"assistant","isApiErrorMessage":true,"message":{"content":"API Error: unavailable"}});
    let c = read(vec![u("hi"), err, a("recovered")]);
    assert!(matches!(turn(&c, 0).end, TurnEnd::Completed));
    assert_eq!(turn(&c, 0).reply.as_ref().unwrap().text.text, "recovered");
}
#[test]
fn a_turn_without_a_reply_ends_as_no_reply() { assert!(matches!(turn(&read(vec![u("pending")]), 0).end, TurnEnd::NoReply)); }
#[test]
fn notifications_form_unnumbered_auto_segments_with_their_origin() {
    let c = fixture(None); assert_eq!(turn(&c, 3).number, None);
    assert_eq!(turn(&c, 3).origin.as_deref(), Some("task-notification"));
}
#[test]
fn activity_before_the_first_input_forms_a_session_start_segment() {
    let c = fixture(None); assert_eq!(turn(&c, 0).origin.as_deref(), Some("session start"));
}
#[test]
fn a_compaction_is_a_divider_carrying_its_summary() {
    let c = fixture(None);
    assert!(matches!(&c.items[4], ConvItem::Compact(c) if c.summary.as_ref().unwrap().text == "summary needle"));
    let c = read(vec![json!({"type":"user","isCompactSummary":true,"message":{"content":"old summary"}})]);
    assert!(matches!(&c.items[0], ConvItem::Compact(_)));
}
#[test]
fn images_in_a_prompt_become_attachments_with_their_size() {
    let c = fixture(None); let t = turn(&c, 1);
    assert_eq!(t.prompt.text, "first needle"); assert_eq!(t.attachments[0].kind, "image"); assert_eq!(t.attachments[0].bytes, 3);
}
#[test]
fn injected_messages_duplicates_and_empty_thinking_are_left_out() {
    let c = fixture(None); assert_eq!(turn(&c, 1).steps.len(), 5);
    assert!(!format!("{c:?}").contains("injected")); assert!(!format!("{c:?}").contains("duplicate"));
}
#[test]
fn turn_durations_add_up() { assert_eq!(turn(&fixture(None), 1).duration_ms, Some(300)); }
#[test]
fn a_half_written_last_line_is_ignored() { assert_eq!(fixture(None).skipped_lines, 1); }
#[test]
fn a_long_tool_result_is_cut_and_keeps_its_real_size_and_line_count() {
    let c = fixture(None); let r = tool(&c, 2).result.as_ref().unwrap();
    assert_eq!(r.bytes, 4506); assert_eq!(r.lines, 901); assert_eq!(r.output.chars, 4506);
    assert!(r.output.text.chars().count() <= RESULT_CHARS + 1);
    assert_eq!(r.output.kept, RESULT_CHARS, "kept: the characters of the original that the text holds");
}
#[test]
fn a_marked_text_counts_the_characters_it_keeps() {
    let whole = Marked::new("short", RESULT_CHARS, None);
    assert_eq!((whole.kept, whole.chars), (5, 5), "nothing cut: everything kept");
    let cut = Marked::new(&"é".repeat(5000), RESULT_CHARS, None);
    assert_eq!((cut.kept, cut.chars), (RESULT_CHARS, 5000), "the trailing ellipsis is not counted");
    let near_hit = format!("{}needle{}", "a".repeat(5000), "b".repeat(10));
    let moved = Marked::new(&near_hit, RESULT_CHARS, Some(&Matcher::regex("needle", true)));
    assert!(moved.moved && moved.text.starts_with('…') && !moved.text.ends_with('…'));
    assert_eq!(moved.kept, 200 + 6 + 10, "a window moved to a hit keeps from the lead to the end");
}
#[test]
fn tool_input_lists_description_command_then_the_other_fields() {
    let v = json!({"timeout":1000,"command":"echo needle","description":"inspect"});
    let lines = tool_input_lines(v.as_object().unwrap(), Some(&Matcher::regex("needle", true)));
    assert_eq!(lines[0].kind, ToolLineKind::Description); assert_eq!(lines[1].kind, ToolLineKind::Command);
    assert_eq!(lines[2].kind, ToolLineKind::Field("timeout".into())); assert!(!lines[1].text.ranges.is_empty());
}
#[test]
fn the_tool_argument_is_the_most_telling_field() {
    for (name, value, expected) in [
        ("Bash", json!({"command":"echo hi\nexit"}), "echo hi"),
        ("Read", json!({"file_path":"/tmp/a"}), "/tmp/a"),
        ("Grep", json!({"pattern":"needle","path":"src"}), "needle src"),
        ("WebFetch", json!({"url":"https://example.com"}), "https://example.com"),
        ("Task", json!({"description":"inspect"}), "inspect"),
        ("Unknown", json!({"n":1,"value":"fallback"}), "fallback"),
    ] { assert_eq!(tool_arg(name, value.as_object().unwrap()), expected); }
}
#[test]
fn search_hits_are_marked_in_prompts_steps_replies_and_summaries() {
    let c = fixture(Some(&Matcher::regex("needle", true))); let t = turn(&c, 1);
    assert!(!t.prompt.hits.is_empty()); assert!(!t.reply.as_ref().unwrap().text.hits.is_empty());
    assert!(matches!(&t.steps[0].kind, StepKind::Thinking(m) if !m.hits.is_empty()));
    assert!(tool(&c, 2).result.as_ref().unwrap().output.moved);
}
#[test]
fn a_hit_past_the_cut_moves_the_cut() {
    let text = format!("{}needle末尾", "中".repeat(ENTRY_CHARS + 100));
    let m = Marked::new(&text, ENTRY_CHARS, Some(&Matcher::regex("needle", true)));
    assert!(m.moved); assert!(m.text.starts_with('…')); assert_eq!(&m.text[m.hits[0].clone()], "needle");
    assert_eq!(m.chars, ENTRY_CHARS + 108);
}
/// S1 of `review-search.md`, its minimal case: a plain phrase half on each side of the cut. A scan
/// matches the whole text, so the window moves to the match (200 characters ahead of it, as for a
/// match past the cut) and the card shows it whole and marked. A match inside the first window
/// leaves the window where it was.
#[test]
fn a_hit_across_the_cut_moves_the_cut_and_is_shown_whole() {
    let text = format!("{}straddling phrase{}", "a".repeat(RESULT_CHARS - 8), "b".repeat(427));
    let m = Marked::new(&text, RESULT_CHARS, Some(&Matcher::regex("straddling phrase", true)));
    assert!(m.moved && m.text.starts_with(&format!("…{}straddling", "a".repeat(200))), "{:?}", &m.text[..240]);
    assert_eq!(m.hits.iter().map(|r| &m.text[r.clone()]).collect::<Vec<_>>(), ["straddling phrase"]);
    let inside = format!("{}needle{}", "a".repeat(100), "b".repeat(5000));
    let m = Marked::new(&inside, RESULT_CHARS, Some(&Matcher::regex("needle", true)));
    assert!(!m.moved && m.hits.len() == 1 && &m.text[m.hits[0].clone()] == "needle");
}
/// A match that fits the window but does not end in the first one is shown whole, however far
/// into the text it starts and however long it is: the window keeps up to 200 characters ahead of
/// it, fewer when the match needs the room (S5 of `review-search-r1.md`: 500 characters, then a
/// 2900-character match, showed only 2800 of it). Characters, not bytes, are counted.
#[test]
fn a_match_that_fits_the_window_is_shown_whole_wherever_it_starts() {
    let shown = |text: &str, query: &str| {
        let m = Marked::new(text, RESULT_CHARS, Some(&Matcher::regex(query, true)));
        assert!(m.moved);
        assert_eq!(m.hits.len(), 1, "{query}");
        (m.text[..m.hits[0].start].to_string(), m.text[m.hits[0].clone()].to_string(), m.text[m.hits[0].end..].to_string())
    };
    let (before, hit, _) = shown(&format!("{}{}", "p".repeat(500), "A".repeat(2900)), "A+");
    assert_eq!((before, hit), (format!("…{}", "p".repeat(100)), "A".repeat(2900)));
    let (before, hit, after) = shown(&format!("{}{}{}", "p".repeat(500), "A".repeat(RESULT_CHARS), "q".repeat(10)), "A+");
    assert_eq!((before.as_str(), hit, after.as_str()), ("…", "A".repeat(RESULT_CHARS), "…"), "exactly the window: no room ahead");
    let (before, hit, _) = shown(&format!("{}{}", "中".repeat(500), "文".repeat(2900)), "文+");
    assert_eq!((before, hit), (format!("…{}", "中".repeat(100)), "文".repeat(2900)));
    // a short one keeps the 200 characters ahead of it
    let (before, hit, _) = shown(&format!("{}needle{}", "中".repeat(RESULT_CHARS - 3), "b".repeat(40)), "needle");
    assert_eq!((before, hit.as_str()), (format!("…{}", "中".repeat(200)), "needle"));
}
/// A match longer than the window is marked from its start as far as the window shows it; when it
/// does not end in the first window, the window begins at it. Matches the cut ends in are marked
/// up to it.
#[test]
fn a_match_longer_than_the_window_is_marked_as_far_as_it_is_shown() {
    let whole = "x".repeat(3435);
    let m = Marked::new(&whole, RESULT_CHARS, Some(&Matcher::regex("(?s)^.{3100}", true)));
    assert!(!m.moved);
    assert_eq!(m.hits, vec![0..RESULT_CHARS]);
    let later = format!("{}{}", "a".repeat(500), "x".repeat(3400));
    let m = Marked::new(&later, RESULT_CHARS, Some(&Matcher::regex("x{3100}", true)));
    assert!(m.moved);
    assert_eq!(m.hits.len(), 1);
    assert_eq!(&m.text[..m.hits[0].start], "…", "the window begins at the match");
    assert_eq!(m.hits[0].end, m.text.len() - '…'.len_utf8(), "marked up to the cut");
    let wide = format!("{}{}", "中".repeat(500), "文".repeat(3400));
    let m = Marked::new(&wide, RESULT_CHARS, Some(&Matcher::regex("文{3100}", true)));
    assert_eq!((&m.text[..m.hits[0].start], &m.text[m.hits[0].clone()]), ("…", "文".repeat(RESULT_CHARS).as_str()));
    let words = format!("{} needle needle", "a".repeat(RESULT_CHARS - 10));
    let m = Marked::new(&words, RESULT_CHARS, Some(&Matcher::regex("needle", true)));
    assert!(!m.moved);
    assert_eq!(m.hits.iter().map(|r| &m.text[r.clone()]).collect::<Vec<_>>(), ["needle", "ne"], "the second one up to the cut");
}
/// A text the query matches only with empty matches (`^`, `$`, `q*`) is marked at the first of
/// them, one character (the one before it at the end of the text): a scan counts the text, so its
/// card shows a mark. A text with a real match is marked only there; an empty text has nothing to
/// mark (and a scan does not search it).
#[test]
fn a_text_matched_only_with_empty_matches_is_marked_at_the_first_of_them() {
    let marked = |text: &str, query: &str| {
        let m = Marked::new(text, RESULT_CHARS, Some(&Matcher::regex(query, true)));
        m.hits.iter().map(|r| m.text[r.clone()].to_string()).collect::<Vec<_>>()
    };
    assert_eq!(marked("hello", "^"), ["h"]);
    assert_eq!(marked("hello", "q*"), ["h"]);
    assert_eq!(marked("héllo", "$"), ["o"]);
    assert_eq!(marked("abxx", "x*"), ["xx"]);
    assert!(marked("", "^").is_empty());
    let long = format!("{}z", "a".repeat(5000));
    let m = Marked::new(&long, RESULT_CHARS, Some(&Matcher::regex("$", true)));
    assert!(m.moved);
    assert_eq!(m.hits.iter().map(|r| &m.text[r.clone()]).collect::<Vec<_>>(), ["z"]);
}
/// A transcript whose Bash output has `straddling phrase` across the card's cut.
fn straddling_transcript(dir: &Path) -> (std::path::PathBuf, String) {
    let output = format!("{}straddling phrase{}", "o".repeat(RESULT_CHARS - 8), "p".repeat(427));
    let rows = [
        json!({"type":"user","uuid":"u1","timestamp":"2026-09-01T10:00:00Z","message":{"role":"user","content":"print the big file"}}),
        json!({"type":"assistant","uuid":"a1","parentUuid":"u1","timestamp":"2026-09-01T10:00:01Z","message":{"id":"m1","role":"assistant","model":"claude-opus-4-1","content":[{"type":"tool_use","id":"tu1","name":"Bash","input":{"command":"cat big.txt"}}]}}),
        json!({"type":"user","uuid":"r1","parentUuid":"a1","timestamp":"2026-09-01T10:00:02Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"tu1","content":output}]}}),
        json!({"type":"assistant","uuid":"a2","parentUuid":"r1","timestamp":"2026-09-01T10:00:03Z","message":{"id":"m2","role":"assistant","model":"claude-opus-4-1","content":[{"type":"text","text":"printed"}]}}),
    ];
    let path = dir.join("11111111-aaaa-4bbb-8ccc-0000000000aa.jsonl");
    let text = rows.iter().map(|r| format!("{r}\n")).collect::<String>();
    std::fs::write(&path, &text).unwrap();
    (path, text)
}
/// The minimal case through a transcript: the phrase across the cut of a Bash output is on the
/// card whole and marked.
#[test]
fn a_tool_output_phrase_across_the_cut_is_on_the_card_whole_and_marked() {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = straddling_transcript(dir.path());
    let matcher = Matcher::regex("straddling phrase", false);
    let c = read_conversation(&path, Some(&matcher)).unwrap();
    let call = c.items.iter().find_map(|i| match i {
        ConvItem::Turn(t) => t.steps.iter().find_map(|s| match &s.kind { StepKind::Tool(call) => Some(call.clone()), _ => None }),
        _ => None,
    }).unwrap();
    let shown = &call.result.as_ref().unwrap().output;
    assert_eq!(shown.hits.iter().map(|r| &shown.text[r.clone()]).collect::<Vec<_>>(), ["straddling phrase"]);
    assert!(c.hit_places().iter().any(|h| matches!(h.part, Part::Step(_))), "the step is a hit place");
}
/// What never reads the card stays as it was for the same transcript (passes before and after the
/// card's fix): the scan counts the output once (the Matches column, `asm search`) with the whole
/// phrase in its snippet; the export has the turn and no tool output.
#[test]
fn a_tool_output_across_the_cut_is_counted_once_and_exported_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let (path, text) = straddling_transcript(dir.path());
    use agent_session_core::claude::discover::TranscriptFile;
    use agent_session_core::search::regex::{search, RegexOptions, Snippet};
    let file = TranscriptFile {
        favorite: false, encoded_dir: "-tmp".into(), session_id: "11111111-aaaa-4bbb-8ccc-0000000000aa".into(), agent: String::new(),
        path: path.clone(), size: text.len() as u64, mtime_ms: 0, mtime_ns: 0, inode: 0,
    };
    let found = search("straddling phrase", &[file], &RegexOptions::default());
    assert_eq!((found.total, found.files[0].match_count), (1, 1), "one output, one match");
    let first = &found.files[0].matches[0];
    let Snippet::Text(snippet) = &first.snippet else { panic!("{:?}", first.snippet) };
    assert_eq!(&snippet.text[snippet.ranges[0].clone()], "straddling phrase");
    let export = agent_session_core::transcript::read_transcript(&path).unwrap().text;
    assert!(export.contains("print the big file") && export.contains("printed") && !export.contains("straddling"), "{export}");
}
#[test]
fn hit_places_list_every_part_with_a_hit_in_file_order() {
    let c = fixture(Some(&Matcher::regex("needle", true)));
    let places: Vec<_> = c.hit_places().into_iter().map(|h| (h.item, h.part)).collect();
    assert_eq!(places, vec![(1, Part::Prompt), (1, Part::Step(0)), (1, Part::Step(2)), (1, Part::Reply), (3, Part::Prompt), (4, Part::Summary)]);
}
#[test]
fn a_subagent_transcript_reads_like_a_session() {
    let dir = tempfile::tempdir().unwrap(); let sub = dir.path().join("subagents"); std::fs::create_dir(&sub).unwrap();
    let path = sub.join("agent.jsonl");
    let text = "{\"type\":\"user\",\"isSidechain\":true,\"message\":{\"content\":\"hello\"}}\n";
    std::fs::write(&path, text).unwrap(); assert_eq!(turn(&read_conversation(&path, None).unwrap(), 0).number, Some(1));
    let parent = dir.path().join("parent.jsonl"); std::fs::write(&parent, text).unwrap();
    assert!(read_conversation(&parent, None).unwrap().items.is_empty());
}

#[test]
fn text_blocks_in_one_legacy_message_without_an_id_form_one_reply() {
    let c = read(vec![u("hi"), json!({"type":"assistant","message":{"content":[
        {"type":"text","text":"first"},{"type":"text","text":"second"}
    ]}})]);
    assert_eq!(turn(&c, 0).reply.as_ref().unwrap().text.text, "first\n\nsecond");
    assert!(turn(&c, 0).steps.is_empty());
}

#[test]
fn tools_in_another_record_of_the_same_message_make_all_its_text_commentary() {
    let c = read(vec![json!({"type":"assistant","message":{"id":"same","content":[{"type":"tool_use","name":"Bash","id":"b"}]}}),
        json!({"type":"assistant","message":{"id":"same","content":[{"type":"text","text":"commentary"}]}})]);
    assert!(turn(&c, 0).reply.is_none());
    assert_eq!(turn(&c, 0).steps.len(), 2);
}

#[test]
fn cli_reads_without_creating_an_index_and_requires_conversation_for_match() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("unused.sqlite");
    let fixture = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/conversation.jsonl");
    assert_cmd::Command::cargo_bin("asm").unwrap().args(["--db", db.to_str().unwrap(), "session-old", fixture, "--conversation", "--match", "needle"])
        .assert().success().stdout(predicates::str::contains("total turns=2 auto=2 compact=1 tools=3 completed=2 interrupted=1 api-error=1 no-reply=0 hits=6 skipped=1"));
    assert!(!db.exists());
    assert_cmd::Command::cargo_bin("asm").unwrap().args(["--db", db.to_str().unwrap(), "session-old", fixture, "--match", "needle"])
        .assert().code(2).stderr(predicates::str::contains("--conversation"));
    assert!(!db.exists(), "a usage error opens no index");
}

#[test]
fn matcher_patterns_distinguish_case_sensitive_searches() {
    assert_ne!(Matcher::regex("needle", true).pattern(), Matcher::regex("needle", false).pattern());
}

#[test]
fn late_tool_results_attach_across_turn_boundaries_and_keep_timestamps() {
    let c = read(vec![u("first"), json!({"type":"assistant","timestamp":"2026-10-26T00:00:01Z","message":{"content":[{"type":"tool_use","name":"Read","id":"call"}]}}),
        u("second"), json!({"type":"user","timestamp":"2026-10-26T00:00:03Z","message":{"content":[{"type":"tool_result","tool_use_id":"call","content":"late"}]}})]);
    let StepKind::Tool(call) = &turn(&c, 0).steps[0].kind else { panic!() };
    assert_eq!(call.result.as_ref().unwrap().output.text, "late");
    assert_eq!(turn(&c, 0).last_ts.unwrap() - turn(&c, 0).steps[0].ts.unwrap(), 2000);
    assert!(turn(&c, 1).steps.is_empty());
}

#[test]
fn all_turns_are_read_without_a_message_limit() {
    let c = read((0..350).flat_map(|i| [u(&format!("question {i}")), a("answer")]).collect());
    assert_eq!(c.items.len(), 350); assert_eq!(turn(&c, 349).number, Some(350));
    assert_eq!(turn(&c, 349).reply.as_ref().unwrap().text.text, "answer");
}

#[test]
fn an_aborted_assistant_and_later_thinking_follow_the_last_activity() {
    let aborted = json!({"type":"assistant","isAbortedMidStream":true,"message":{"content":"unfinished"}});
    let c = read(vec![u("hi"), aborted.clone()]);
    assert!(matches!(turn(&c, 0).end, TurnEnd::Interrupted { .. })); assert!(turn(&c, 0).reply.is_none());
    let c = read(vec![u("hi"), aborted, json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"retry"}]}})]);
    assert!(matches!(turn(&c, 0).end, TurnEnd::NoReply));
}

#[test]
fn long_input_fields_move_to_matches_and_keep_unicode_boundaries() {
    let value = format!("{}needle", "中".repeat(2500));
    let input = json!({"command":value});
    let lines = tool_input_lines(input.as_object().unwrap(), Some(&Matcher::regex("needle", true)));
    assert!(lines[0].text.text.starts_with('…'));
    assert_eq!(&lines[0].text.text[lines[0].text.ranges[0].clone()], "needle");
}

#[test]
fn an_explicit_automatic_origin_is_kept_even_when_the_harness_marks_it_meta() {
    let c = read(vec![json!({"type":"user","isMeta":true,"origin":{"kind":"peer"},"message":{"content":"peer update"}})]);
    assert_eq!(turn(&c, 0).origin.as_deref(), Some("peer"));
    assert_eq!(turn(&c, 0).prompt.text, "peer update");
}

#[test]
fn a_tool_use_stop_reason_prevents_a_prior_text_from_becoming_the_reply() {
    let c = read(vec![u("hi"), json!({"type":"assistant","message":{"id":"m","content":"working"}}),
        json!({"type":"assistant","message":{"id":"m","stop_reason":"tool_use","content":[]}})]);
    assert!(turn(&c, 0).reply.is_none());
    assert!(matches!(turn(&c, 0).end, TurnEnd::NoReply));
}

#[test]
fn a_history_conversation_is_one_prompt_only_turn_per_prompt_with_hits_marked() {
    use agent_session_core::claude::conversation::conversation_from_history;
    use agent_session_core::model::HistoryPrompt;
    let prompts = vec![
        HistoryPrompt { ts: 123, text: "中文 needle".into() },
        HistoryPrompt { ts: 456, text: format!("{}needle", "长".repeat(ENTRY_CHARS + 1)) },
        HistoryPrompt { ts: 789, text: String::new() },
    ];
    let matcher = Matcher::regex("needle", true);
    let c = conversation_from_history(&prompts, Some(&matcher));
    assert!(c.history_only);
    assert!(!fixture(None).history_only);
    assert_eq!(c.items.len(), prompts.len());
    assert_eq!((c.bytes, c.skipped_lines), (0, 0));
    for (i, p) in prompts.iter().enumerate() {
        let t = turn(&c, i);
        assert_eq!(t.number, Some(i as u32 + 1));
        assert_eq!(t.ts, Some(p.ts));
        assert_eq!(t.last_ts, Some(p.ts));
        assert!(t.origin.is_none() && t.duration_ms.is_none());
        assert!(t.attachments.is_empty() && t.steps.is_empty() && t.reply.is_none());
        assert!(matches!(t.end, TurnEnd::NoReply));
    }
    assert_eq!(turn(&c, 0).prompt.hits, vec![7..13]);
    assert!(turn(&c, 1).prompt.moved);
    assert_eq!(c.hit_places(), vec![HitPlace { item: 0, part: Part::Prompt }, HitPlace { item: 1, part: Part::Prompt }]);
    let empty = conversation_from_history(&[], None);
    assert!(empty.history_only && empty.items.is_empty());
    assert!(conversation_from_history(&prompts, None).hit_places().is_empty());
}

// Cache breaks: a main-thread call that reads less than the call before it sent.

const OPUS: &str = "claude-opus-5-5";

/// `secs` after 10:00:00.
fn at(secs: u32) -> String {
    let s = 10 * 3600 + secs;
    format!("2026-11-12T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}
fn prompt_at(text: &str, secs: u32) -> Value { json!({"type":"user","timestamp":at(secs),"message":{"content":text}}) }
/// One API response with 3 uncached input tokens: `read` from the cache, `write` to it (1-hour
/// writes when `hour`).
fn call(id: &str, secs: u32, model: &str, read: u64, write: u64, hour: bool) -> Value {
    let (w5, w1) = if hour { (0, write) } else { (write, 0) };
    json!({"type":"assistant","timestamp":at(secs),"message":{"id":id,"model":model,"content":[{"type":"text","text":"ok"}],
        "usage":{"input_tokens":3,"cache_creation_input_tokens":write,"cache_read_input_tokens":read,"output_tokens":10,
            "cache_creation":{"ephemeral_5m_input_tokens":w5,"ephemeral_1h_input_tokens":w1}}}})
}
/// (item index, break) of every break in the conversation.
fn breaks(c: &Conversation) -> Vec<(usize, &CacheBreak)> {
    c.items.iter().enumerate().flat_map(|(i, item)| match item {
        ConvItem::Turn(t) => t.cache_breaks.iter().map(|b| (i, b)).collect(),
        ConvItem::Compact(_) => Vec::new(),
    }).collect()
}

#[test]
fn calls_that_reuse_the_cache_mark_nothing_and_the_first_call_never_does() {
    let c = read(vec![
        prompt_at("go", 0), call("m1", 1, OPUS, 0, 50_000, true), call("m2", 2, OPUS, 50_003, 2_000, true),
        prompt_at("more", 600), call("m3", 601, OPUS, 52_006, 1_000, true),
    ]);
    assert!(breaks(&c).is_empty());
}

#[test]
fn a_call_after_the_cache_expired_is_a_break_on_its_turn_with_the_idle_time() {
    let c = read(vec![
        prompt_at("go", 0), call("m1", 10, OPUS, 0, 80_000, true),
        prompt_at("back", 7_800), call("m2", 7_810, OPUS, 20_000, 62_000, true),
    ]);
    let found = breaks(&c);
    assert_eq!(found.len(), 1);
    let (item, b) = found[0];
    assert_eq!(item, 1, "on the turn the call belongs to");
    assert_eq!((b.dropped, b.written), (80_003 - 20_000, 62_000));
    assert_eq!(b.cause, CacheBreakCause::Idle { gap_ms: 7_800_000, ttl_ms: 3_600_000 });
    assert!((b.cost_usd.unwrap() - 0.496).abs() < 1e-9, "62k 1-hour writes at $8 per million");
    assert_eq!(b.ts, turn(&c, 1).ts.map(|t| t + 10_000));
}

#[test]
fn five_minute_writes_expire_after_five_minutes() {
    let c = read(vec![
        prompt_at("go", 0), call("m1", 1, OPUS, 0, 30_000, false),
        prompt_at("back", 600), call("m2", 601, OPUS, 0, 31_000, false),
    ]);
    let b = breaks(&c)[0].1;
    assert_eq!(b.cause, CacheBreakCause::Idle { gap_ms: 600_000, ttl_ms: 300_000 });
    assert!((b.cost_usd.unwrap() - 0.155).abs() < 1e-9, "31k 5-minute writes at $5 per million");
}

#[test]
fn a_compaction_a_model_switch_or_nothing_visible_can_break_the_cache() {
    let compacted = read(vec![
        prompt_at("go", 0), call("m1", 1, OPUS, 0, 100_000, true),
        json!({"type":"system","subtype":"compact_boundary","timestamp":at(30)}),
        json!({"type":"user","isCompactSummary":true,"timestamp":at(31),"message":{"content":"summary"}}),
        call("m2", 40, OPUS, 20_000, 15_000, true),
    ]);
    assert_eq!(breaks(&compacted)[0].1.cause, CacheBreakCause::Compaction);
    let switched = read(vec![prompt_at("go", 0), call("m1", 1, "claude-opus-4-7", 0, 40_000, true), prompt_at("go on", 60), call("m2", 61, OPUS, 0, 41_000, true)]);
    assert_eq!(breaks(&switched)[0].1.cause, CacheBreakCause::ModelSwitch { from: "claude-opus-4-7".into() });
    let unknown = read(vec![prompt_at("go", 0), call("m1", 1, OPUS, 29_000, 60_000, true), call("m2", 4, OPUS, 29_000, 61_000, true)]);
    assert_eq!(breaks(&unknown)[0].1.cause, CacheBreakCause::Unknown);
}

#[test]
fn a_response_written_as_two_records_counts_once_and_small_drops_do_not_count() {
    let split = call("m2", 7_810, OPUS, 20_000, 62_000, true);
    let c = read(vec![prompt_at("go", 0), call("m1", 10, OPUS, 0, 80_000, true), prompt_at("back", 7_800), split.clone(), split]);
    assert_eq!(breaks(&c).len(), 1, "the second record repeats the usage of the same response");
    let small = read(vec![prompt_at("go", 0), call("m1", 1, OPUS, 0, 50_000, true), prompt_at("x", 900), call("m2", 901, OPUS, 41_000, 9_500, true)]);
    assert!(breaks(&small).is_empty(), "9,003 tokens dropped is under the 10k bar");
}

#[test]
fn records_claude_code_wrote_itself_are_not_calls() {
    let synthetic = json!({"type":"assistant","timestamp":at(20),"message":{"id":"x","model":"<synthetic>","content":[{"type":"text","text":"No response requested."}],
        "usage":{"input_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"output_tokens":0}}});
    let c = read(vec![prompt_at("go", 0), call("m1", 1, OPUS, 0, 50_000, true), synthetic, call("m2", 30, OPUS, 50_003, 100, true)]);
    assert!(breaks(&c).is_empty());
}

fn linked(mut row: Value, uuid: &str, parent: Option<&str>, request: Option<&str>) -> Value {
    row["uuid"] = json!(uuid); row["parentUuid"] = json!(parent); row["requestRef"] = json!(request);
    row
}
fn request(id: &str, secs: u32, source: &str, shape: &str, betas: Vec<&str>, keep: u32, tail: usize) -> Value {
    json!({"type":"api-request","id":id,"timestamp":at(secs),"querySource":source,"shapeHash":shape,
        "params":{"betas":betas},"keep":keep,"tail":vec!["hash"; tail]})
}

#[test]
fn cache_reader_rewinds_through_attachments_and_split_response_uuids() {
    for idle in [false, true] {
        let first = call("m1", 1, OPUS, 0, 50_000, true);
        let c = read(vec![
            linked(first.clone(), "a", None, None),
            linked(first, "a2", Some("a"), None),
            linked(call("m2", 2, OPUS, 50_003, 100_000, true), "b", Some("a2"), None),
            json!({"type":"attachment","uuid":"bridge","parentUuid":"a2"}),
            linked(prompt_at("rewind", 3), "u", Some("bridge"), None),
            linked(call("m3", if idle { 7201 } else { 4 }, OPUS, if idle { 20_000 } else { 50_003 }, 60_000, true), "c", Some("u"), None),
        ]);
        let found = breaks(&c);
        if idle {
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].1.dropped, 30_003);
            assert_eq!(found[0].1.cause, CacheBreakCause::Idle { gap_ms: 7_200_000, ttl_ms: 3_600_000 });
        } else { assert!(found.is_empty()); }
    }
}

#[test]
fn cache_reader_uses_requests_without_responses_and_separates_query_sources() {
    let c = read(vec![
        request("r1", 0, "repl_main_thread", "shape", vec![], 0, 10),
        linked(call("m1", 1, OPUS, 0, 50_000, true), "a", None, Some("r1")),
        request("interrupted", 2, "repl_main_thread", "shape", vec![], 10, 10),
        request("sdk", 3, "sdk", "shape", vec![], 0, 2),
        request("r2", 4, "repl_main_thread", "shape", vec![], 10, 1),
        linked(call("m2", 5, OPUS, 0, 50_000, true), "b", Some("a"), Some("r2")),
    ]);
    assert_eq!(breaks(&c)[0].1.cause, CacheBreakCause::EarlierMessages);
    assert_eq!(c.skipped_lines, 0);
}

#[test]
fn cache_reader_request_times_and_beta_sets_are_used() {
    for (betas, cause) in [
        (vec!["x", "oauth-login"], CacheBreakCause::RequestSettings { sign_in: true }),
        (vec!["x", "new"], CacheBreakCause::RequestSettings { sign_in: false }),
        (vec!["y", "x", "y"], CacheBreakCause::Idle { gap_ms: 600_000, ttl_ms: 300_000 }),
    ] {
        let c = read(vec![
            request("r1", 0, "main", "shape", vec!["x", "y"], 0, 10),
            linked(call("m1", 599, OPUS, 0, 50_000, false), "a", None, Some("r1")),
            request("r2", 600, "main", "shape", betas, 10, 1),
            linked(call("m2", 601, OPUS, 0, 50_000, false), "b", Some("a"), Some("r2")),
        ]);
        assert_eq!(breaks(&c)[0].1.cause, cause);
    }
}

#[test]
fn cache_reader_request_shapes_unchanged_requests_and_missing_requests() {
    for (shape, reference, cause) in [
        ("changed", Some("r2"), CacheBreakCause::SystemOrTools),
        ("same", Some("r2"), CacheBreakCause::RequestUnchanged),
        ("same", Some("absent"), CacheBreakCause::Unknown),
        ("same", None, CacheBreakCause::Unknown),
    ] {
        let c = read(vec![
            request("r1", 0, "main", "same", vec![], 0, 10),
            linked(call("m1", 1, OPUS, 0, 50_000, true), "a", None, Some("r1")),
            request("r2", 2, "main", shape, vec![], 10, 1),
            linked(call("m2", 3, OPUS, 0, 50_000, true), "b", Some("a"), reference),
        ]);
        assert_eq!(breaks(&c)[0].1.cause, cause);
    }
}

#[test]
fn cache_reader_effort_and_fast_are_response_facts() {
    for (effort, speed, cause) in [
        ("xhigh", "fast", CacheBreakCause::EffortChange { from: "high".into(), to: "xhigh".into() }),
        ("high", "fast", CacheBreakCause::FastMode { on: true }),
    ] {
        let mut first = call("m1", 1, OPUS, 0, 50_000, true);
        first["effort"] = json!("high"); first["message"]["usage"]["speed"] = json!("standard");
        let mut second = call("m2", 2, OPUS, 0, 50_000, true);
        second["effort"] = json!(effort); second["message"]["usage"]["speed"] = json!(speed);
        assert_eq!(breaks(&read(vec![first, second]))[0].1.cause, cause);
    }
}

#[test]
fn cache_reader_compact_waits_for_a_real_rebuild_and_respects_user_turns() {
    for new_turn in [false, true] {
        let mut rows = vec![
            call("m1", 1, OPUS, 0, 50_000, true),
            json!({"type":"system","subtype":"compact_boundary"}),
            json!({"type":"user","isCompactSummary":true,"message":{"content":"summary"}}),
            prompt_at("after manual compact", 2),
            call("m2", 3, OPUS, 50_003, 1_000, true),
            json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"x","content":"ok"}]}}),
        ];
        if new_turn { rows.push(prompt_at("new turn", 4)); }
        rows.push(call("m3", 5, OPUS, 0, 50_000, true));
        let c = read(rows);
        assert_eq!(breaks(&c)[0].1.cause, if new_turn { CacheBreakCause::Unknown } else { CacheBreakCause::Compaction });
    }
}

#[test]
fn cache_reader_uses_final_message_iteration_for_comparison() {
    let mut first = call("m1", 1, OPUS, 0, 0, true);
    first["message"]["usage"]["iterations"] = json!([
        {"type":"compaction","cache_read_input_tokens":200_000},
        {"type":"message","cache_read_input_tokens":50_000}
    ]);
    let c = read(vec![first, call("m2", 2, OPUS, 50_000, 1_000, true)]);
    assert!(breaks(&c).is_empty(), "compaction work is billed but is not the next call's prefix");
}

#[test]
fn cache_reader_bounds_parent_walk_and_falls_back_when_chain_is_broken() {
    for parent in ["missing", "cycle"] {
        let c = read(vec![
            linked(call("m1", 0, OPUS, 0, 50_000, true), "a", None, None),
            json!({"type":"attachment","uuid":"cycle","parentUuid":"cycle"}),
            linked(call("m2", 1, OPUS, 0, 50_000, true), "b", Some(parent), None),
        ]);
        assert_eq!(breaks(&c)[0].1.dropped, 50_003);
    }
}

#[path = "support/cache_audit.rs"]
mod cache_audit;

/// Read only frozen prefixes; requires explicit manifest, facts, output and scratch paths.
#[test]
#[ignore]
fn real_transcripts_cache_breaks() {
    cache_audit::run();
}

#[test]
#[ignore]
fn real_usage_ledger_correction() {
    cache_audit::ledger_correction();
}

#[test]
fn malformed_cache_fields_keep_assistant_text_tools_and_valid_usage() {
    for (field, value) in [
        ("effort", json!({"level":"high"})), ("requestRef", json!(123)),
        ("parentUuid", json!([])), ("id", json!(false)), ("querySource", json!({})),
        ("shapeHash", json!(12)), ("keep", json!(-1)), ("tail", json!({})), ("params", json!([])),
    ] {
        let mut second = call("m2", 2, "claude-opus-4-7", 0, 40_000, true);
        second[field] = value;
        second["message"]["content"] = json!([
            {"type":"text","text":"visible progress"},
            {"type":"tool_use","id":"tool","name":"Read","input":{"file_path":"/example"}}
        ]);
        let c = read(vec![prompt_at("go", 0), call("m1", 1, OPUS, 0, 50_000, true), second, a("visible answer")]);
        assert_eq!(c.skipped_lines, 0, "{field}");
        let t = turn(&c, 0);
        assert!(t.steps.iter().any(|s| matches!(&s.kind, StepKind::Text(m) if m.text == "visible progress")), "{field}");
        assert!(t.steps.iter().any(|s| matches!(&s.kind, StepKind::Tool(t) if t.name == "Read" && t.arg == "/example")), "{field}");
        assert_eq!(t.reply.as_ref().unwrap().text.text, "visible answer");
        assert_eq!(breaks(&c)[0].1.cause, CacheBreakCause::ModelSwitch { from: OPUS.into() }, "{field}");
    }
}

#[test]
fn malformed_request_fields_preserve_independent_time_and_shape_facts() {
    for (field, value) in [
        ("params", json!({"betas":{}})), ("params", json!({"betas":["valid",42]})),
        ("params", json!(12)), ("keep", json!("10")), ("keep", json!(4294967296u64)),
        ("tail", json!({"hash":"x"})),
    ] {
        for idle in [false, true] {
            let mut req = request("r2", if idle { 600 } else { 2 }, "main", "changed", vec![], 10, 1);
            req[field] = value.clone();
            let c = read(vec![
                request("r1", 0, "main", "original", vec![], 0, 10),
                linked(call("m1", if idle { 599 } else { 1 }, OPUS, 0, 50_000, false), "a", None, Some("r1")),
                req,
                linked(call("m2", if idle { 601 } else { 3 }, OPUS, 0, 40_000, false), "b", Some("a"), Some("r2")),
            ]);
            assert_eq!(c.skipped_lines, 0, "{field}: {value}");
            assert_eq!(turn(&c, 0).reply.as_ref().unwrap().text.text, "ok");
            assert_eq!(breaks(&c)[0].1.cause, if idle {
                CacheBreakCause::Idle { gap_ms: 600_000, ttl_ms: 300_000 }
            } else { CacheBreakCause::SystemOrTools }, "{field}: {value}");
        }
    }
}

#[test]
fn cache_store_first_snapshot_survives_changed_later_block_and_backwards_time() {
    let mut first = call("first", 60, OPUS, 0, 50_000, false);
    first["uuid"] = json!("a");
    let mut duplicate = call("first", 1, "unknown-price", 1, 1, false);
    duplicate["uuid"] = json!("b"); duplicate["parentUuid"] = json!("a");
    let mut next = call("next", 2, OPUS, 0, 50_000, false);
    next["parentUuid"] = json!("b");
    let c = read(vec![u("start"), first, duplicate, next]);
    assert_eq!(breaks(&c)[0].1.cause, CacheBreakCause::Unknown);
}

#[test]
fn cache_store_missing_times_unknown_prices_and_auto_turns_remain_nullable() {
    let mut first = call("a", 1, "unknown-price", 0, 50_000, false);
    first.as_object_mut().unwrap().remove("timestamp");
    let mut next = call("b", 2, "unknown-price", 0, 50_000, false);
    next.as_object_mut().unwrap().remove("timestamp");
    let c = read(vec![first, u("start"), json!({"type":"user","origin":{"kind":"task-notification"},"message":{"content":"finished"}}), next]);
    assert_eq!((breaks(&c)[0].1.ts, breaks(&c)[0].1.cost_usd), (None, None));
    assert_eq!(turn(&c, 2).number, None);
}

#[test]
fn cache_store_request_history_keeps_idless_duplicate_and_none_source_events() {
    let request = |id: Value, keep: Value, tail: Value| json!({"type":"api-request","id":id,"keep":keep,"tail":tail,
        "timestamp":at(0),"shapeHash":"s","params":{"betas":[]}});
    let mut first = call("a", 1, OPUS, 0, 50_000, false); first["requestRef"] = json!("r");
    let mut next = call("b", 2, OPUS, 0, 50_000, false); next["requestRef"] = json!("r");
    let c = read(vec![request(json!("r"), json!(0), json!([1])), first,
        request(Value::Null, json!(0), json!([1,2,3])), request(json!("r"), json!(1), json!([])), next]);
    assert_eq!(breaks(&c)[0].1.cause, CacheBreakCause::EarlierMessages);
}

#[test]
fn cache_store_record_groups_sidechains_and_nontext_ancestor_nodes_match_reader() {
    let mut first = call("a", 1, OPUS, 0, 50_000, false); first["uuid"] = json!("shared");
    let mut hidden = call("hidden", 2, OPUS, 0, 90_000, false); hidden["uuid"] = json!("hidden"); hidden["isSidechain"] = json!(true);
    let mut hidden_again = hidden.clone(); hidden_again["isSidechain"] = json!(false);
    let mut next = call("b", 3, OPUS, 50_003, 1, false); next["parentUuid"] = json!("tool");
    let c = read(vec![json!({"type":"user","uuid":"shared","message":{"content":"start"}}), first,
        hidden, hidden_again, json!({"type":"attachment","uuid":"attachment","parentUuid":"shared"}),
        json!({"type":"user","uuid":"tool","parentUuid":"attachment","message":{"content":[{"type":"tool_result","content":"ok"}]}}), next]);
    assert!(breaks(&c).is_empty());
}
