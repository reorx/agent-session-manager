-- ASM's Codex ledger (usage-ledger-codex.sqlite, beside the index): what ASM saw of each Codex
-- thread, kept after Codex deletes it, so its row keeps its project and title (plan
-- 2026-11-23-codex-integration, S5). Rows are added or replaced, never deleted. Its own version
-- (PRAGMA user_version, codex::ledger::CODEX_LEDGER_VERSION); a change needs a migration, the
-- index's "rebuild when the version differs" does not apply. This is version 1; version 2 adds
-- Codex usage (ledger_usage.sql).

CREATE TABLE threads (
  id TEXT PRIMARY KEY,                  -- Codex thread id
  project_path TEXT,                    -- the project ASM put it in; NULL when not known
  cwd TEXT,
  title TEXT,                           -- the name or title it had, NULL when it had none
  first_prompt TEXT NOT NULL DEFAULT '',
  started_at INTEGER,                   -- unix ms
  updated_at INTEGER NOT NULL DEFAULT 0,  -- unix ms of the client's last activity ASM saw
  model TEXT,
  cli_version TEXT,
  git_branch TEXT,
  facts TEXT NOT NULL,                  -- JSON: model::CodexThread as last seen
  facts_from TEXT NOT NULL,             -- 'state' | 'rollout': a rollout's facts never replace the state database's
  seen_at INTEGER NOT NULL              -- unix ms of the write, for reference: never compared (meta 'observed' orders scans)
) WITHOUT ROWID;

-- 'observed': how many scans recorded here; a scan that read it before another one recorded writes nothing
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
