//! Persistence lifecycle through the real scanner, separate from replay's record-boundary tests.
mod common;
use agent_session_core::{claude::{conversation::read_conversation, parse::TranscriptParser}, index::{Db, Indexer}, model::*};
use common::*;
use std::{fs, path::Path};

const FIXTURE: &[u8] = include_bytes!("fixtures/cache_store.jsonl");

fn scan(sb: &Sandbox, db: &mut Db) { Indexer::new(sb.claude.clone(), None).scan(db, &mut |_| {}).unwrap(); }

#[test]
fn cache_store_scanner_incremental_every_byte_including_partial_lines_matches_full() {
    let sb = sandbox();
    let path = sb.transcript(ALPHA, S1);
    let mut db = Db::open(&sb.db_path()).unwrap();
    fs::write(&path, FIXTURE).unwrap(); scan(&sb, &mut db);
    let calls = db.cache_calls(&SessionId::claude(S1)).unwrap();
    let breaks = db.cache_breaks(&SessionId::claude(S1)).unwrap();
    assert_eq!(calls.len(), 3); assert_eq!(breaks.len(), 2);
    fs::write(&path, []).unwrap(); scan(&sb, &mut db);
    for (i, byte) in FIXTURE.iter().enumerate() {
        append(&path, &(*byte as char).to_string());
        // Every half-line end and full record boundary; the parser is recreated each scan.
        if *byte == b'\n' || i % 79 == 0 { scan(&sb, &mut db); }
    }
    scan(&sb, &mut db);
    assert_eq!(db.cache_calls(&SessionId::claude(S1)).unwrap(), calls);
    assert_eq!(db.cache_breaks(&SessionId::claude(S1)).unwrap(), breaks);
}

#[test]
fn cache_store_replacement_truncation_missing_reappearance_and_true_delete() {
    let sb = sandbox(); let path = sb.transcript(ALPHA, S1);
    let mut db = Db::open(&sb.db_path()).unwrap();
    fs::write(&path, FIXTURE).unwrap(); scan(&sb, &mut db);
    let original = db.cache_breaks(&SessionId::claude(S1)).unwrap(); assert_eq!(original.len(), 2);
    drop(db);
    let mut db = Db::open(&sb.db_path()).unwrap();
    fs::remove_file(&path).unwrap(); scan(&sb, &mut db);
    assert!(db.messages(&SessionId::claude(S1)).unwrap().is_empty());
    assert_eq!(db.cache_breaks(&SessionId::claude(S1)).unwrap(), original);
    assert_eq!(db.cache_breaks(&SessionId::claude(S1)).unwrap(), original);
    fs::write(&path, FIXTURE).unwrap(); scan(&sb, &mut db);
    assert_eq!(db.cache_breaks(&SessionId::claude(S1)).unwrap(), original);
    let replacement = path.with_extension("replacement");
    fs::write(&replacement, b"{\"type\":\"user\",\"message\":{\"content\":\"replacement\"}}\n").unwrap();
    fs::rename(&replacement, &path).unwrap(); scan(&sb, &mut db);
    assert!(db.cache_calls(&SessionId::claude(S1)).unwrap().is_empty()); assert!(db.cache_breaks(&SessionId::claude(S1)).unwrap().is_empty());
    fs::write(&path, FIXTURE).unwrap(); scan(&sb, &mut db);
    fs::write(&path, &FIXTURE[..FIXTURE.iter().position(|b| *b == b'\n').unwrap()+1]).unwrap(); scan(&sb, &mut db);
    assert!(db.cache_breaks(&SessionId::claude(S1)).unwrap().is_empty());
    fs::write(&path, FIXTURE).unwrap(); scan(&sb, &mut db);
    db.delete_session(&SessionId::claude(S1)).unwrap();
    assert!(db.cache_calls(&SessionId::claude(S1)).unwrap().is_empty()); assert!(db.cache_breaks(&SessionId::claude(S1)).unwrap().is_empty());
}

#[test]
fn cache_store_subagent_deletion_and_schema_reset_do_not_mix_with_main_facts() {
    let sb = sandbox(); let path = sb.transcript(ALPHA, S1);
    fs::write(&path, FIXTURE).unwrap();
    let sub = path.parent().unwrap().join(S1).join("subagents/agent-cache.jsonl");
    fs::create_dir_all(sub.parent().unwrap()).unwrap(); fs::write(&sub, FIXTURE).unwrap();
    let mut db = Db::open(&sb.db_path()).unwrap(); scan(&sb, &mut db);
    let original = db.cache_breaks(&SessionId::claude(S1)).unwrap();
    let before = db.session(&SessionId::claude(S1)).unwrap().unwrap().tokens_cache_write;
    fs::remove_file(sub).unwrap(); scan(&sb, &mut db);
    assert!(db.session(&SessionId::claude(S1)).unwrap().unwrap().tokens_cache_write < before);
    assert_eq!(db.cache_breaks(&SessionId::claude(S1)).unwrap(), original);
    db.clear_all().unwrap(); assert!(db.cache_calls(&SessionId::claude(S1)).unwrap().is_empty());
    scan(&sb, &mut db); db.set_user_version_for_test(7); drop(db);
    let db = Db::open(&sb.db_path()).unwrap(); assert!(db.cache_breaks(&SessionId::claude(S1)).unwrap().is_empty());
}

#[test]
fn cache_store_generated_fixtures_agree_with_reader_and_never_store_text() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cache_store.jsonl");
    let conv = read_conversation(&fixture, None).unwrap();
    let feed = TranscriptParser::new("sample").feed(FIXTURE, 0);
    let data = serde_json::to_string(&feed.cache_events).unwrap();
    assert!(!data.contains("Check cache facts"));
    let expected: Vec<_> = conv.items.into_iter().flat_map(|i| match i { ConvItem::Turn(t) => t.cache_breaks, _ => vec![] }).collect();
    let sb = sandbox(); fs::write(sb.transcript(ALPHA, S1), FIXTURE).unwrap();
    let mut db = Db::open(&sb.db_path()).unwrap(); scan(&sb, &mut db);
    assert_eq!(db.cache_breaks(&SessionId::claude(S1)).unwrap().into_iter().map(|b| b.rebuilt).collect::<Vec<_>>(), expected);
}

#[path = "support/cache_audit.rs"]
mod cache_audit;
#[test]
#[ignore = "requires SHA256-verified frozen manifest and scratch paths"]
fn real_indexed_cache_breaks() { cache_audit::run_index(); }


#[test]
fn cache_results_need_no_persisted_event_table() {
    let db = Db::open_in_memory().unwrap();
    let count: i64 = db.conn().query_row("SELECT count(*) FROM sqlite_master WHERE name='cache_events'", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 0);
}

#[test]
fn cache_results_from_a_stale_scan_never_replace_the_newer_writer() {
    use agent_session_core::index::ScanEvent;
    let sb = sandbox();
    let path = sb.transcript(ALPHA, S1);
    fs::write(&path, FIXTURE).unwrap();
    let mut a = Db::open(&sb.db_path()).unwrap();
    scan(&sb, &mut a);
    append(&path, "{\"type\":\"system\",\"uuid\":\"planned-node\"}\n");
    let mut b = Db::open(&sb.db_path()).unwrap();
    let mut expected = None;
    let report = Indexer::new(sb.claude.clone(), None).scan_streaming(&mut a, &mut |event| {
        if matches!(event, ScanEvent::Progress(ref p) if p.phase == "scanning") && expected.is_none() {
            append(&path, "{\"type\":\"assistant\",\"uuid\":\"later\",\"message\":{\"id\":\"later\",\"model\":\"claude-sonnet-4-5\",\"content\":[{\"type\":\"text\",\"text\":\"later\"}],\"usage\":{\"input_tokens\":1,\"cache_creation_input_tokens\":40000}}}\n");
            scan(&sb, &mut b);
            expected = Some((b.cache_calls(&SessionId::claude(S1)).unwrap(), b.cache_breaks(&SessionId::claude(S1)).unwrap()));
        }
    }).unwrap();
    assert_eq!(report.files_stale, 1);
    let expected = expected.unwrap();
    assert_eq!(expected.0.len(), 4);
    assert_eq!((a.cache_calls(&SessionId::claude(S1)).unwrap(), a.cache_breaks(&SessionId::claude(S1)).unwrap()), expected);
}

#[test]
fn invalid_replacement_rolls_back_both_cache_result_tables() {
    let sb = sandbox(); fs::write(sb.transcript(ALPHA, S1), FIXTURE).unwrap();
    let mut db = Db::open(&sb.db_path()).unwrap(); scan(&sb, &mut db);
    let calls = db.cache_calls(&SessionId::claude(S1)).unwrap(); let breaks = db.cache_breaks(&SessionId::claude(S1)).unwrap();
    let duplicate = vec![calls[0].clone(), calls[0].clone()];
    let err = db.replace_cache_results(&SessionId::claude(S1), &duplicate, &[]).unwrap_err();
    assert!(err.to_string().contains("UNIQUE constraint failed"));
    assert_eq!(db.cache_calls(&SessionId::claude(S1)).unwrap(), calls);
    assert_eq!(db.cache_breaks(&SessionId::claude(S1)).unwrap(), breaks);
}
