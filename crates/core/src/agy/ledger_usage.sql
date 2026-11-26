-- Version 2 of ASM's agy ledger (plan 2026-11-24-agy-integration, P3 usage-cache.md): agy usage,
-- one row per model response (a PLANNER_RESPONSE of the conversation's log with usage), kept after
-- agy cleans the conversation up and through rebuilds of the index. Rows are added or replaced,
-- never deleted; a version 1 ledger gets these tables by migration (agy::ledger::migrate), so this
-- text is both the new ledger's second half and the migration.

CREATE TABLE responses (
  conversation_id TEXT NOT NULL,        -- the conversation whose log has it
  step_index INTEGER NOT NULL,
  turn INTEGER,                         -- the USER_INPUTs before it in the log; NULL before the first
  ts INTEGER NOT NULL,                  -- created_at, unix ms; 0 when it had none
  model TEXT,                           -- NULL when not known ("model": null, or no model key)
  input INTEGER NOT NULL,               -- input_tokens: the input not read from the cache
  cache_read INTEGER NOT NULL,          -- cache_read_tokens
  output INTEGER NOT NULL,              -- output_tokens
  seen_at INTEGER NOT NULL,             -- unix ms of the write, for reference
  PRIMARY KEY (conversation_id, step_index)
) WITHOUT ROWID;

-- The conversation each conversation's usage counts under: itself, or the root of the parents
-- agy names (parent_conversation_id, conversation_parents, raw_summary) as far as ASM knows them.
-- Decided by the index that recorded last; usage_hourly follows it in the same transaction.
CREATE TABLE owners (
  conversation_id TEXT PRIMARY KEY,
  owner_id TEXT NOT NULL,
  parent_id TEXT                        -- the parent agy names, known or not
) WITHOUT ROWID;
CREATE INDEX owners_by_owner ON owners (owner_id);

-- responses by owner, UTC hour and model, rewritten for an owner whenever its responses or its
-- conversations change (AgyLedger::record_usage).
CREATE TABLE usage_hourly (
  owner_id TEXT NOT NULL,
  hour INTEGER NOT NULL,                -- ts / 3_600_000, UTC
  model TEXT NOT NULL,                  -- '' when not known
  sub INTEGER NOT NULL,                 -- 1: calls of a subagent counted under it
  responses INTEGER NOT NULL,
  input INTEGER NOT NULL,
  cache_read INTEGER NOT NULL,
  output INTEGER NOT NULL,
  PRIMARY KEY (owner_id, hour, model, sub)
) WITHOUT ROWID;
