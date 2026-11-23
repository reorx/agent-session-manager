//! Compare the independent Reader with persisted, replayed facts at every record boundary.
use agent_session_core::{claude::parse::TranscriptParser, index::Db, model::*};

pub fn check(bytes: &[u8], conversation: &Conversation) {
    let expected: Vec<_> = conversation.items.iter().flat_map(|item| match item {
        ConvItem::Turn(t) => t.cache_breaks.iter().map(|b| (t.number, b.clone())).collect(),
        _ => vec![],
    }).collect();
    let db = Db::open_in_memory().unwrap();
    let project = db.upsert_project(Some("sample"), None).unwrap();
    db.upsert_session(&SessionSummary::transcript("sample", "sample", std::path::Path::new("sample.jsonl")), project).unwrap();
    let full = TranscriptParser::new("sample").feed(bytes, 0);
    let (calls, breaks) = full.cache_results();
    db.replace_cache_results(&SessionId::claude("sample"), &calls, &breaks).unwrap();
    let breaks = db.cache_breaks(&SessionId::claude("sample")).unwrap();
    let calls = db.cache_calls(&SessionId::claude("sample")).unwrap();
    assert_eq!(breaks.iter().map(|b| (b.turn, b.rebuilt.clone())).collect::<Vec<_>>(), expected);
    let mut splits: Vec<_> = bytes.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| i + 1).collect();
    // A tail ending in a partial record must be replayed from consumed, not from EOF.
    splits.push(bytes.len() / 2);
    for split in splits {
        db.delete_cache_facts(&SessionId::claude("sample")).unwrap();
        let prefix = TranscriptParser::new("sample").feed(&bytes[..split], 0);
        let (prefix_calls, prefix_breaks) = prefix.cache_results();
        db.replace_cache_results(&SessionId::claude("sample"), &prefix_calls, &prefix_breaks).unwrap();
        // A changed main file is reread from zero, including the previously incomplete line.
        let offset = prefix.consumed as usize;
        let mut tail = TranscriptParser::new("sample").feed(&bytes[offset..], offset as u64);
        tail.prepend_cache_prefix(&bytes[..offset]);
        let (full_calls, full_breaks) = tail.cache_results();
        db.replace_cache_results(&SessionId::claude("sample"), &full_calls, &full_breaks).unwrap();
        assert_eq!(db.cache_calls(&SessionId::claude("sample")).unwrap(), calls, "calls split {split}");
        assert_eq!(db.cache_breaks(&SessionId::claude("sample")).unwrap(), breaks, "breaks split {split}");
    }
}
