//! What the first start of the multi-source version does to a data directory the installed 1.0
//! left behind: the usage only 1.0's index holds goes into the ledger, the old index is deleted,
//! and the Codex and agy databases appear beside the new index. `make test-release` runs it.
mod common;
use common::*;
use agent_session_core::index::{Db, Indexer};
use rusqlite::Connection;

const OLD_RESPONSES: [&str; 2] = ["m1", "m2"];

/// The data directory 1.0 left: its schema-9 index (rollback journal, S1 of alpha with two
/// responses whose transcript no longer exists), no ledger, no Codex or agy database.
fn data_dir_of_1_0(sb: &Sandbox) -> std::path::PathBuf {
    let dir = sb.tmp.path().join("data");
    std::fs::create_dir_all(&dir).unwrap();
    let old = Connection::open(dir.join("index.sqlite")).unwrap();
    old.execute_batch(SCHEMA_9_SUBSET).unwrap();
    old.execute("INSERT INTO projects (id, encoded_dir, path) VALUES (1, ?1, '/Users/me/Code/alpha')", [ALPHA]).unwrap();
    old.execute("INSERT INTO sessions (id, project_id, title, updated_at) VALUES (?1, 1, 'Parser refactor', 5)", [S1]).unwrap();
    for id in OLD_RESPONSES {
        old.execute("INSERT INTO api_usage VALUES (?1, '', ?2, 'claude-sonnet-5', 3600000, 100, 20, 30, 40, 50, 1, 0, NULL)", [S1, id]).unwrap();
    }
    dir
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn upgrading_from_1_0_keeps_its_usage_deletes_its_index_and_creates_the_other_sources_databases() {
    let sb = sandbox();
    std::fs::remove_file(sb.transcript(ALPHA, S1)).unwrap();
    std::fs::remove_dir_all(sb.root().join("projects").join(ALPHA).join(S1)).unwrap();
    let data = data_dir_of_1_0(&sb);
    let codex = codex_copy("codex", &sb.tmp.path().join("codex"));
    let agy = agy_copy("agy", &sb.tmp.path().join("agy"));
    let index = data.join("index-multi.sqlite");

    let mut db = Db::open(&index).unwrap();
    Indexer::new(sb.claude.clone(), None).with_codex(codex).with_agy(agy).scan(&mut db, &mut |_| {}).unwrap();

    let ledger = Connection::open(data.join("usage-ledger.sqlite")).unwrap();
    let kept = count(&ledger, &format!("SELECT count(*) FROM responses WHERE session_id = '{S1}'"));
    assert_eq!(kept as usize, OLD_RESPONSES.len(), "the usage only 1.0's index held is in the ledger");
    assert!(count(&ledger, "SELECT count(*) FROM responses") > kept, "and the scan added the transcripts' own");

    for old in ["index.sqlite", "index.sqlite-wal", "index.sqlite-shm", "index.sqlite-journal"] {
        assert!(!data.join(old).exists(), "{old} should be deleted");
    }
    assert_eq!(db.meta("legacy_salvage").unwrap(), None, "nothing is owed any more");

    for (file, what) in [("usage-ledger-codex.sqlite", "Codex"), ("usage-ledger-agy.sqlite", "agy")] {
        assert!(data.join(file).is_file(), "the {what} database is created");
    }
    for provider in ["claude", "codex", "agy"] {
        let rows = count(db.conn(), &format!("SELECT count(*) FROM sessions WHERE provider = '{provider}'"));
        assert!(rows > 0, "the new index has {provider} rows");
    }
}

#[test]
fn a_second_start_after_the_upgrade_changes_nothing_about_the_usage() {
    let sb = sandbox();
    let data = data_dir_of_1_0(&sb);
    let index = data.join("index-multi.sqlite");
    drop(Db::open(&index).unwrap());
    let ledger = Connection::open(data.join("usage-ledger.sqlite")).unwrap();
    let after_first = count(&ledger, "SELECT count(*) FROM responses");
    drop(Db::open(&index).unwrap());
    assert_eq!(count(&ledger, "SELECT count(*) FROM responses"), after_first);
    assert_eq!(after_first as usize, OLD_RESPONSES.len());
}
