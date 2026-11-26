-- ASM's Antigravity CLI ledger (usage-ledger-agy.sqlite, beside the index): what ASM saw of each
-- agy conversation, kept after it disappears from conversation_summaries.db, so its row keeps its
-- project and title even without follow-up lines in history.jsonl (plan 2026-11-24-agy-integration,
-- S5 / decision 14). Rows are added or replaced, never deleted. Its own version (PRAGMA user_version,
-- agy::ledger::AGY_LEDGER_VERSION); a change needs a migration. Version 1: conversation metadata;
-- version 2 adds the usage (ledger_usage.sql).

CREATE TABLE conversations (
  source_root TEXT NOT NULL,
  id TEXT NOT NULL,
  project_path TEXT,
  cwd TEXT,
  title TEXT,
  first_prompt TEXT NOT NULL DEFAULT '',
  started_at INTEGER,
  updated_at INTEGER NOT NULL DEFAULT 0,
  model TEXT,
  git_branch TEXT,
  user_msg_count INTEGER NOT NULL DEFAULT 0,
  facts TEXT NOT NULL,
  facts_from TEXT NOT NULL,
  seen_at INTEGER NOT NULL,
  PRIMARY KEY (source_root, id)
) WITHOUT ROWID;

-- 'observed': how many scans recorded here; a scan that read it before another one recorded writes nothing.
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
