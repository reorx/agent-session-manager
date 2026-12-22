//! Cache results computed during parsing are replaced on the single database writer.
use anyhow::Result;
use rusqlite::params;
use serde::de::DeserializeOwned;
use crate::model::*;
use super::Db;

impl Db {
    /// The first snapshot in cache_calls, not the final billing snapshot, priced the break.
    pub(super) fn reprice_cache(&self, session: &SessionId) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT c.data, b.data FROM cache_breaks b JOIN cache_calls c USING (session_id,msg_id)
             WHERE b.session_id = ?1")?;
        let mut update = self.conn.prepare_cached(
            "UPDATE cache_breaks SET cost_usd=?3, data=?4 WHERE session_id=?1 AND msg_id=?2")?;
        let mut rows = stmt.query([session.row_key()])?;
        while let Some(row) = rows.next()? {
            let call: IndexedCacheCall = serde_json::from_str(&row.get::<_,String>(0)?)?;
            let mut entry: IndexedCacheBreak = serde_json::from_str(&row.get::<_,String>(1)?)?;
            let c = call.facts;
            let usd = crate::claude::cache::rebuild_cost(&c.model, &c.tokens, c.speed.as_deref(), c.prompt);
            entry.rebuilt.cost_usd = usd;
            update.execute(params![session.row_key(), c.msg_id, usd, serde_json::to_string(&entry)?])?;
        }
        Ok(())
    }

    pub fn delete_cache_facts(&self, session: &SessionId) -> Result<()> {
        for table in ["cache_calls", "cache_breaks"] {
            self.conn.execute(&format!("DELETE FROM {table} WHERE session_id = ?1"), [session.row_key()])?;
        }
        Ok(())
    }

    pub fn cache_calls(&self, session: &SessionId) -> Result<Vec<IndexedCacheCall>> {
        self.cache_rows("cache_calls", session)
    }

    pub fn cache_breaks(&self, session: &SessionId) -> Result<Vec<IndexedCacheBreak>> {
        self.cache_rows("cache_breaks", session)
    }

    fn cache_rows<T: DeserializeOwned>(&self, table: &str, session: &SessionId) -> Result<Vec<T>> {
        let mut stmt = self.conn.prepare_cached(&format!("SELECT data FROM {table} WHERE session_id = ?1 ORDER BY byte_offset"))?;
        let rows = stmt.query_map([session.row_key()], |row| row.get::<_, String>(0))?;
        rows.map(|row| Ok(serde_json::from_str(&row?)?)).collect()
    }

    /// Atomically replace both result tables. Scanner calls share its index/ledger transaction;
    /// standalone callers get that same transaction boundary. No transcript I/O or replay here.
    pub fn replace_cache_results(&self, id: &SessionId, calls: &[IndexedCacheCall], breaks: &[IndexedCacheBreak]) -> Result<()> {
        if self.conn.is_autocommit() {
            return self.transaction(|db| db.replace_cache_results(id, calls, breaks));
        }
        let session = id.row_key();
        self.conn.execute("DELETE FROM cache_calls WHERE session_id = ?1", [session])?;
        self.conn.execute("DELETE FROM cache_breaks WHERE session_id = ?1", [session])?;
        let mut call_stmt = self.conn.prepare_cached("INSERT INTO cache_calls
            (session_id, msg_id, byte_offset, ts, turn, model, parent_msg_id, prompt_tokens, prompt_cache_read, data)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)")?;
        for call in calls {
            let c = &call.facts;
            call_stmt.execute(params![session, c.msg_id, i64::try_from(call.byte_offset)?, c.ts, call.turn, c.model,
                call.parent_msg_id, i64::try_from(c.prompt)?, i64::try_from(c.read)?, serde_json::to_string(&call)?])?;
        }
        let mut break_stmt = self.conn.prepare_cached("INSERT INTO cache_breaks
            (session_id, msg_id, byte_offset, ts, turn, model, dropped, written, cost_usd, cause, data)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)")?;
        for row in breaks {
            let b = &row.rebuilt;
            break_stmt.execute(params![session, row.msg_id, i64::try_from(row.byte_offset)?, b.ts, row.turn, row.model,
                i64::try_from(b.dropped)?, i64::try_from(b.written)?, b.cost_usd, cause_code(&b.cause), serde_json::to_string(&row)?])?;
        }
        Ok(())
    }
}

fn cause_code(cause: &CacheBreakCause) -> &'static str {
    match cause {
        CacheBreakCause::Compaction => "compaction",
        CacheBreakCause::ModelSwitch { .. } => "model_switch",
        CacheBreakCause::EffortChange { .. } => "effort",
        CacheBreakCause::FastMode { .. } => "fast_mode",
        CacheBreakCause::RequestSettings { sign_in: true } => "sign_in",
        CacheBreakCause::RequestSettings { sign_in: false } => "request_settings",
        CacheBreakCause::Idle { .. } => "idle",
        CacheBreakCause::SystemOrTools => "system_or_tools",
        CacheBreakCause::EarlierMessages => "earlier_messages",
        CacheBreakCause::RequestUnchanged => "request_unchanged",
        CacheBreakCause::Unknown => "unknown",
    }
}
