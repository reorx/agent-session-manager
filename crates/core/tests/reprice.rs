//! A separate process: this test installs a process-wide price book.
mod common;
use agent_session_core::{index::{Db,Indexer}, model::Provider, pricing, prices::*};
use common::*;
use std::{collections::BTreeMap, fs, path::Path};

fn snapshot(db: &Db) -> Vec<Vec<Vec<rusqlite::types::Value>>> {
    ["sessions ORDER BY id","api_usage ORDER BY session_id,agent,msg_id",
     "session_model_usage ORDER BY session_id,model,fast,long_prompt",
     "cache_breaks ORDER BY session_id,byte_offset"].iter().map(|table| {
        let fields = match table.split_whitespace().next().unwrap() {
            "sessions" => "id,cost_usd,unpriced_models,codex_usage,codex_context_window",
            _ => "*",
        };
        let mut stmt = db.conn().prepare(&format!("SELECT {fields} FROM {table}")).unwrap();
        let cols = stmt.column_count();
        stmt.query_map([], |r| (0..cols).map(|i|r.get(i)).collect()).unwrap().collect::<Result<_,_>>().unwrap()
    }).collect()
}

fn ledgers(dir: &Path) -> BTreeMap<String,Vec<u8>> {
    fs::read_dir(dir).unwrap().flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().unwrap();
        (name.starts_with("usage-ledger") && !name.ends_with("-shm")).then(||(name,fs::read(entry.path()).unwrap()))
    }).collect()
}

#[test]
fn change_add_remove_and_identical_prices_match_cold_build() {
    let sb = sandbox();
    let root = sb.tmp.path();
    let mut fixture = include_str!("fixtures/cache_store.jsonl").to_owned();
    fixture = fixture.replace("claude-sonnet-5","claude-new").replacen("\"output_tokens\":10","\"speed\":\"fast\",\"output_tokens\":10",1);
    fs::write(sb.transcript(ALPHA,S1),fixture).unwrap();
    let indexer = Indexer::new(sb.claude.clone(),None)
        .with_codex(codex_copy("codex_usage",&root.join("codex")))
        .with_agy(agy_copy("agy_pricing",&root.join("agy")));
    let cold = |path: &Path| {
        let mut db = Db::open(path).unwrap();
        db.reprice().unwrap();
        indexer.scan(&mut db,&mut |_|{}).unwrap();
        db
    };
    let mut db = cold(&sb.db_path());
    let old = snapshot(&db);
    let before = ledgers(root);
    assert!(before.len()>=3);
    let mut f = PriceFile::default();
    for (provider, model) in [("openai","gpt-6.2-sol"),("google","gemini-4-neon"),("anthropic","claude-new")] {
        let mut c = Catalog::default();
        c.models.insert(model.into(),CatalogPrice {input:4.,output:20.,cache_read:0.2,cache_write:5.,..Default::default()});
        f.providers.entry(provider.into()).or_default().pi = Some(c);
    }
    pricing::install(f.overlay());
    assert_eq!(pricing::builtin_window("claude-new"),None);
    // Failure on a later source must roll back the earlier updates and meta together.
    db.conn().execute_batch(
        "CREATE TEMP TRIGGER block_reprice BEFORE UPDATE OF cost_usd ON sessions
         WHEN OLD.provider='agy' BEGIN SELECT RAISE(ABORT, 'price test'); END;"
    ).unwrap();
    assert!(db.reprice().is_err());
    assert_eq!(snapshot(&db), old);
    assert_eq!(db.meta("price_overlay").unwrap(), None);
    assert_eq!(before, ledgers(root));
    db.conn().execute_batch("DROP TRIGGER block_reprice").unwrap();

    let ids = db.reprice().unwrap();
    for p in [Provider::Claude,Provider::Codex,Provider::Agy] {
        assert!(ids.iter().any(|id|id.provider()==p),"{p:?}");
    }
    assert!(ids.iter().all(|id| id.provider() != Provider::Claude || id.native() == S1));
    assert!(db.unpriced_models().unwrap().contains("claude-new"));
    let new = snapshot(&db);
    assert_ne!(old[3],new[3]);
    assert_eq!(new,snapshot(&cold(&root.join("cold/index.sqlite"))));
    assert_eq!(before,ledgers(root));
    let writes = db.conn().total_changes();
    for source in f.providers.values_mut() {
        source.pi.as_mut().unwrap().fetched_at_ms = 99;
    }
    pricing::install(f.overlay());
    assert!(db.reprice().unwrap().is_empty());
    assert_eq!(writes, db.conn().total_changes(), "fetch date alone never rewrites the index");
    pricing::install(Default::default());
    db.reprice().unwrap();
    assert_eq!(old,snapshot(&db));
    let changes = db.conn().total_changes();
    assert!(db.reprice().unwrap().is_empty());
    assert_eq!(db.conn().total_changes(),changes);
    assert_eq!(before,ledgers(root));
}
