-- Version 2 of ASM's Codex ledger (plan 2026-11-23-codex-integration, P3 usage-cache.md): Codex
-- usage, one row per response as its rollout's token_usage_record told it, kept after Codex
-- deletes the rollout and through rebuilds of the index. Rows are added or replaced, never
-- deleted; a version 1 ledger gets these tables by migration (codex::ledger::migrate), so this
-- text is both the new ledger's second half and the migration.

CREATE TABLE responses (
  thread_id TEXT NOT NULL,              -- the thread that made the call (its rollout's)
  response_id TEXT NOT NULL,
  session_id TEXT,                      -- the record's session_id: a subagent's names its parent
  turn_id TEXT,
  root_turn_id TEXT,
  seq INTEGER NOT NULL,                 -- its place among the thread's calls, from 0
  turn_seq INTEGER,                     -- its place among its turn's calls, from 0
  ordinal INTEGER,                      -- the record's ordinal in the rollout
  ts INTEGER NOT NULL,                  -- unix ms
  model TEXT,                           -- NULL when not known
  model_from TEXT NOT NULL,             -- 'turn' | 'previous' | 'state' | 'unknown' (model::ModelSource)
  input INTEGER,                        -- the usage as written; NULL: the field was not in the record
  cached INTEGER,
  cache_write INTEGER,
  output INTEGER,                       -- includes reasoning
  reasoning INTEGER,
  total INTEGER,
  window INTEGER,                       -- the context window of the token_count after it, else its turn's task_started
  matched INTEGER,                      -- 1: that token_count told the same usage; NULL: none came
  seen_at INTEGER NOT NULL,             -- unix ms of the write, for reference
  PRIMARY KEY (thread_id, response_id)
) WITHOUT ROWID;

-- The session each thread's usage counts under: itself, or the parent a subagent's records (or
-- the thread's spawn edge) name once ASM knows that parent. Decided by the index that recorded
-- last; usage_hourly follows it in the same transaction.
CREATE TABLE owners (
  thread_id TEXT PRIMARY KEY,
  owner_id TEXT NOT NULL,
  parent_id TEXT,                       -- the parent it names, known or not
  relation_from TEXT                    -- 'record' | 'thread' | NULL
) WITHOUT ROWID;
CREATE INDEX owners_by_owner ON owners (owner_id);

-- responses by owner, UTC hour and model, rewritten for an owner whenever its responses or its
-- threads change (CodexLedger::record_usage). input is the input neither read from nor written
-- to the cache, with the whole input of the calls whose parts do not split (unsplit counts
-- those); cache_read and cache_write are summed over the calls whose input splits.
CREATE TABLE usage_hourly (
  owner_id TEXT NOT NULL,
  hour INTEGER NOT NULL,                -- ts / 3_600_000, UTC
  model TEXT NOT NULL,                  -- '' when not known
  sub INTEGER NOT NULL,                 -- 1: calls of a subagent counted under it
  responses INTEGER NOT NULL,
  input INTEGER NOT NULL,
  cache_read INTEGER NOT NULL,
  cache_write INTEGER NOT NULL,
  output INTEGER NOT NULL,
  reasoning INTEGER NOT NULL,
  unsplit INTEGER NOT NULL,
  PRIMARY KEY (owner_id, hour, model, sub)
) WITHOUT ROWID;
