-- Agent Session Manager index. Bump SCHEMA_VERSION in db.rs whenever this file changes:
-- the whole index is rebuilt from disk, nothing here is the source of truth.

-- One per real path, whatever provider's sessions it has. A project no session told the path of
-- is keyed by Claude's encoded directory name until one does (Db::upsert_project).
CREATE TABLE projects (
  id INTEGER PRIMARY KEY,
  key TEXT NOT NULL UNIQUE,             -- '/Users/reorx/Code/scripts', else '-Users-reorx-Code-scripts'
  path TEXT                             -- the real path (from cwd / history.project); NULL when key is a name
);

-- Claude's encoded directory names ('-Users-reorx-Code-scripts') and the projects they stand for:
-- how names saved before projects had paths (state.json, the ledger) find them. A name encodes
-- several paths when they differ only in characters the encoding drops ('/a/b_c', '/a/b.c').
CREATE TABLE project_aliases (
  alias TEXT NOT NULL,
  project_id INTEGER NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  PRIMARY KEY (alias, project_id)
) WITHOUT ROWID;

CREATE TABLE sessions (
  id TEXT PRIMARY KEY,                  -- row key: Claude's native id, 'codex:<thread id>', 'agy:<conversation id>'
  provider TEXT NOT NULL DEFAULT 'claude' CHECK (provider IN ('claude', 'codex', 'agy')),
  native_id TEXT NOT NULL,              -- session uuid, or 'history:<project>:<ts>' when id_known = 0
  id_known INTEGER NOT NULL DEFAULT 1,
  project_id INTEGER NOT NULL REFERENCES projects(id),
  encoded_dir TEXT,                     -- Claude's project directory / history group; NULL for others
  file_path TEXT,
  source TEXT NOT NULL DEFAULT 'transcript',   -- origin, not provider: 'transcript' | 'history'
  carrier TEXT NOT NULL DEFAULT 'transcript' CHECK (carrier IN ('transcript', 'favorite', 'history')),
  transcript_missing INTEGER NOT NULL DEFAULT 0,
  title TEXT,
  title_rank INTEGER NOT NULL DEFAULT 0,
  first_prompt TEXT NOT NULL DEFAULT '',
  last_prompt TEXT,
  last_message TEXT,
  started_at INTEGER,                   -- unix ms
  updated_at INTEGER NOT NULL DEFAULT 0,
  git_branch TEXT,
  cwd TEXT,
  cc_version TEXT,
  entrypoint TEXT,
  permission_mode TEXT,
  is_background INTEGER NOT NULL DEFAULT 0,
  user_msg_count INTEGER NOT NULL DEFAULT 0,
  assistant_msg_count INTEGER NOT NULL DEFAULT 0,
  tool_use_count INTEGER NOT NULL DEFAULT 0,
  subagent_count INTEGER NOT NULL DEFAULT 0,
  file_size INTEGER,
  total_cost_usd REAL,
  duration_ms INTEGER,
  lines_added INTEGER,
  lines_removed INTEGER,
  pr_url TEXT,
  models TEXT NOT NULL DEFAULT '[]',    -- JSON array of model ids
  -- usage totals over api_usage (subagents included), written only by refresh_session_usage
  cost_usd REAL,                        -- NULL when no call could be priced
  tokens_in INTEGER NOT NULL DEFAULT 0,
  tokens_out INTEGER NOT NULL DEFAULT 0,
  tokens_cache_read INTEGER NOT NULL DEFAULT 0,
  tokens_cache_write INTEGER NOT NULL DEFAULT 0,
  unpriced_models TEXT NOT NULL DEFAULT '[]',  -- JSON array of models without a price
  -- last / largest prompt of a main-thread call (from the parser, like the fields above)
  context_tokens INTEGER,
  context_peak INTEGER,
  context_model TEXT,
  favorite INTEGER NOT NULL DEFAULT 0,
  -- a Codex subagent's: the row its usage counts under (its token columns then hold only its
  -- own calls, and the owner's hold them too); NULL: counted under itself. index::codex_usage
  usage_owner TEXT,
  codex_usage TEXT,                     -- model/tier totals and pricing coverage, from refresh_codex_usage
  codex_context_window INTEGER,        -- effective Codex window for context_tokens
  UNIQUE (provider, native_id)
);
CREATE INDEX sessions_updated ON sessions(updated_at DESC);
CREATE INDEX sessions_project ON sessions(project_id, updated_at DESC);
-- find_by_prefix: a range on native_id
CREATE INDEX sessions_native ON sessions(native_id);

-- A Codex row's facts the session columns have no place for (model::CodexThread as JSON), with
-- the fingerprint of the row as the scan built it: a scan rewrites only the rows whose
-- fingerprint changed (index::codex). Db::clear_all keeps these rows (a rebuild that cannot read
-- Codex must not empty them); the next scan that reads Codex settles them.
CREATE TABLE codex_threads (
  session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
  fingerprint TEXT NOT NULL,
  data TEXT NOT NULL,
  meta_path TEXT                        -- the rollout whose first line gave the facts; NULL until one was read
) WITHOUT ROWID;

-- An Antigravity CLI row's facts beyond the shared session columns (model::AgySession as JSON),
-- with the fingerprint of the row as the scan built it: a scan rewrites only changed rows
-- (index::agy). Db::clear_all keeps these rows (like codex_threads) until the next scan that reads
-- agy settles them, their fingerprints emptied so that scan writes every row again.
CREATE TABLE agy_sessions (
  session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
  fingerprint TEXT NOT NULL,
  data TEXT NOT NULL
) WITHOUT ROWID;

-- How far the index has read an agy conversation's log (index::agy_transcript::LogMark): the
-- file as it was then (size, mtime_ns, inode), where its unread rest begins (after the last
-- complete line), and what reading on needs (carry: a hash of the bytes before indexed_offset
-- and the facts so far, JSON). Its message rows are the complete lines before indexed_offset.
CREATE TABLE agy_transcripts (
  session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
  path TEXT NOT NULL,
  size INTEGER NOT NULL,
  mtime_ns INTEGER NOT NULL,
  inode INTEGER NOT NULL,
  indexed_offset INTEGER NOT NULL,
  carry TEXT NOT NULL DEFAULT '{}'
) WITHOUT ROWID;

-- The same mark of a favorite's original log (index::agy_usage): the row's own mark
-- (agy_transcripts) is of the package's copy, and the original is read on from here for agy's
-- ledger and the favorite's usage. No message rows come from it.
CREATE TABLE agy_original_marks (
  session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
  path TEXT NOT NULL,
  size INTEGER NOT NULL,
  mtime_ns INTEGER NOT NULL,
  inode INTEGER NOT NULL,
  indexed_offset INTEGER NOT NULL,
  carry TEXT NOT NULL DEFAULT '{}'
) WITHOUT ROWID;

-- An agy conversation's model responses as its logs told them (model::AgyCall), the index's copy
-- of what ASM's agy ledger keeps (responses there): an agy row's token columns are summed from
-- these by Db::refresh_agy_usage alone. Calls are added or replaced, never taken out while the
-- row is there: a log cut short or rewritten, a favorite's copy read instead of its original, a
-- conversation agy cleaned up keep the calls read before, and a row with fewer calls than the
-- ledger gets the ledger's back (index::agy_usage).
CREATE TABLE agy_calls (
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,  -- the conversation that made it
  step_index INTEGER NOT NULL,
  turn INTEGER,                         -- the USER_INPUTs before it in the log; NULL before the first
  ts INTEGER NOT NULL,                  -- unix ms; 0 when it had none
  model TEXT,                           -- NULL when not known
  input INTEGER NOT NULL,               -- not read from the cache
  cache_read INTEGER NOT NULL,
  output INTEGER NOT NULL,
  PRIMARY KEY (session_id, step_index)
) WITHOUT ROWID;

-- A Codex thread's calls as its rollout's token_usage_record lines told them (model::CodexCall),
-- the index's copy of what ASM's Codex ledger keeps (responses there): a Codex row's token
-- columns are summed from these by Db::refresh_codex_usage alone. A full read of the rollout
-- replaces the thread's rows; the ledger keeps every response it was told. NULL parts: the field
-- was not in the record.
CREATE TABLE codex_calls (
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,  -- the thread that made the call
  response_id TEXT NOT NULL,
  record_session TEXT,                  -- the record's session_id (a subagent's names its parent)
  turn_id TEXT,
  root_turn_id TEXT,
  seq INTEGER NOT NULL,                 -- its place among the thread's calls, from 0
  turn_seq INTEGER,                     -- its place among its turn's calls, from 0
  ordinal INTEGER,
  ts INTEGER NOT NULL,                  -- unix ms
  model TEXT,
  model_from TEXT NOT NULL,             -- 'turn' | 'previous' | 'state' | 'unknown'
  input INTEGER,
  cached INTEGER,
  cache_write INTEGER,
  output INTEGER,
  reasoning INTEGER,
  total INTEGER,
  window INTEGER,                       -- the context window then
  matched INTEGER,                      -- the token_count after it told the same usage
  PRIMARY KEY (session_id, response_id)
) WITHOUT ROWID;
CREATE INDEX codex_calls_recent ON codex_calls(session_id, seq DESC);

-- Ledger responses (model::CodexCall as JSON) of a child that no longer has a session row.
-- A scan copies them only while their usage owner has a session row. Comparison and row cost
-- use the same index snapshot, including when opened read-only.
CREATE TABLE codex_retained_children (
  thread_id TEXT PRIMARY KEY,             -- native ID of the child that made the calls
  owner_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  calls TEXT NOT NULL
) WITHOUT ROWID;
CREATE INDEX codex_retained_children_owner ON codex_retained_children(owner_id);

-- How far a Codex thread's rollout was read for its calls (index::codex_usage): the file as it
-- was then, the bytes read (of its text, decompressed) at a line's end, the hashes that tell
-- whether a file still starts with what was read, and what reading on needs (codex::usage::Carry
-- as JSON). path NULL: no rollout was read, the calls came from the Codex ledger. Kept when the
-- rollout goes; Db::clear_all empties it with codex_calls.
CREATE TABLE codex_rollouts (
  session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
  path TEXT,
  form TEXT,                            -- 'plain' | 'compressed'
  size INTEGER NOT NULL DEFAULT 0,
  mtime_ns INTEGER NOT NULL DEFAULT 0,
  inode INTEGER,
  read_to INTEGER NOT NULL DEFAULT 0,
  tail_start INTEGER NOT NULL DEFAULT 0,
  prefix_hash INTEGER NOT NULL DEFAULT 0,
  tail_hash INTEGER NOT NULL DEFAULT 0,
  claimed TEXT,                         -- the session its latest record names other than itself (Carry::claimed)
  carry TEXT NOT NULL DEFAULT '{}'
) WITHOUT ROWID;

CREATE TABLE session_tool_counts (
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  tool_name TEXT NOT NULL,
  count INTEGER NOT NULL,
  PRIMARY KEY (session_id, tool_name)
) WITHOUT ROWID;

CREATE TABLE session_files (
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  path TEXT NOT NULL,
  PRIMARY KEY (session_id, path)
) WITHOUT ROWID;

CREATE TABLE messages (
  id INTEGER PRIMARY KEY,
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  uuid TEXT NOT NULL,
  parent_uuid TEXT,
  role TEXT NOT NULL CHECK (role IN ('user', 'assistant')),
  -- prompt: a user record that opens a numbered turn; other: any other user-side text;
  -- reply / thinking: an assistant record's text / thinking blocks (two rows on one line)
  kind TEXT NOT NULL CHECK (kind IN ('prompt', 'reply', 'thinking', 'other')),
  ts INTEGER NOT NULL,
  text TEXT NOT NULL,
  is_meta INTEGER NOT NULL DEFAULT 0,
  -- offset (Claude): the line at byte_offset, byte_len long, of the record file;
  -- item (Codex): item item_id of turn turn_id in Codex's thread history database, its text
  -- part `part` (model::ItemAddress); byte_offset is then the item's place in the thread's
  -- reading order (codex::items::reading_key) and byte_len 0
  address TEXT NOT NULL DEFAULT 'offset' CHECK (address IN ('offset', 'item')),
  byte_offset INTEGER NOT NULL,
  byte_len INTEGER NOT NULL,
  turn_id TEXT,
  item_id TEXT,
  part INTEGER,
  model TEXT,
  input_tokens INTEGER,
  output_tokens INTEGER
);
CREATE INDEX messages_session_ts ON messages(session_id, byte_offset);
-- whether `Db::stats` counts the row as a message (its COUNT_MESSAGES asks for the same
-- expression = 1), then whose it is: counting reads this index only, not the rows and their text
CREATE INDEX messages_counted ON messages((kind <> 'thinking' AND NOT (role = 'user' AND text = '')), address);

-- How far a Codex thread's conversation was read into `messages` (index::codex_history::HistoryMark
-- as JSON: its view, the projection's next ordinal then, its item count, what its rows add up
-- to). A scan reads on from it, or the whole thread again; Db::clear_all empties it with the
-- messages.
CREATE TABLE codex_history (
  session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
  data TEXT NOT NULL
) WITHOUT ROWID;

CREATE VIRTUAL TABLE messages_fts USING fts5(
  text,
  role UNINDEXED,
  kind UNINDEXED,
  session_id UNINDEXED,
  content='messages',
  content_rowid='id',
  tokenize="trigram case_sensitive 0"
);
CREATE TRIGGER messages_ai AFTER INSERT ON messages WHEN new.is_meta = 0 BEGIN
  INSERT INTO messages_fts(rowid, text, role, kind, session_id) VALUES (new.id, new.text, new.role, new.kind, new.session_id);
END;
CREATE TRIGGER messages_ad AFTER DELETE ON messages WHEN old.is_meta = 0 BEGIN
  INSERT INTO messages_fts(messages_fts, rowid, text, role, kind, session_id) VALUES ('delete', old.id, old.text, old.role, old.kind, old.session_id);
END;

-- One row per API response. agent = '' for the session's own transcript, else the subagent file
-- stem. No foreign key: a subagent file may be indexed before its session row exists. Rows of
-- one response cut between two scans land on the same key, so they count once.
CREATE TABLE api_usage (
  session_id TEXT NOT NULL,
  agent TEXT NOT NULL DEFAULT '',
  msg_id TEXT NOT NULL,
  model TEXT NOT NULL,
  ts INTEGER NOT NULL,
  input INTEGER NOT NULL,
  cache_write_5m INTEGER NOT NULL,
  cache_write_1h INTEGER NOT NULL,
  cache_read INTEGER NOT NULL,
  output INTEGER NOT NULL,
  web_search INTEGER NOT NULL,
  fast INTEGER NOT NULL DEFAULT 0,
  cost_usd REAL,                        -- NULL when the model has no known price
  PRIMARY KEY (session_id, agent, msg_id)
) WITHOUT ROWID;

-- api_usage of a session grouped by what decides the price (model, fast mode, prompt over
-- pricing::LONG_PROMPT), rewritten with the session's totals by refresh_session_usage. Read with
-- every session list, so the start-up does not group api_usage again.
CREATE TABLE session_model_usage (
  session_id TEXT NOT NULL,
  model TEXT NOT NULL,
  fast INTEGER NOT NULL,
  long_prompt INTEGER NOT NULL,
  responses INTEGER NOT NULL,
  input INTEGER NOT NULL,
  cache_write_5m INTEGER NOT NULL,
  cache_write_1h INTEGER NOT NULL,
  cache_read INTEGER NOT NULL,
  output INTEGER NOT NULL,
  web_search INTEGER NOT NULL,
  cost_usd REAL,
  PRIMARY KEY (session_id, model, fast, long_prompt)
) WITHOUT ROWID;

CREATE TABLE index_state (
  path TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,             -- for a subagent file: the session it belongs to
  agent TEXT NOT NULL DEFAULT '',       -- '' for a session transcript, else the subagent file stem
  size INTEGER NOT NULL,
  mtime_ns INTEGER NOT NULL,
  inode INTEGER,
  indexed_offset INTEGER NOT NULL DEFAULT 0,
  indexed_at INTEGER
);

CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);

-- First eligible cache snapshot, separate from api_usage's last-block billing snapshot.
CREATE TABLE cache_calls (
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  msg_id TEXT NOT NULL,
  byte_offset INTEGER NOT NULL,
  ts INTEGER,
  turn INTEGER,
  model TEXT NOT NULL,
  parent_msg_id TEXT,
  prompt_tokens INTEGER NOT NULL,
  prompt_cache_read INTEGER NOT NULL,
  data TEXT NOT NULL,
  PRIMARY KEY (session_id, msg_id)
) WITHOUT ROWID;
CREATE INDEX cache_calls_position ON cache_calls(session_id, byte_offset);

CREATE TABLE cache_breaks (
  session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  msg_id TEXT NOT NULL,
  byte_offset INTEGER NOT NULL,
  ts INTEGER,
  turn INTEGER,
  model TEXT NOT NULL,
  dropped INTEGER NOT NULL,
  written INTEGER NOT NULL,
  cost_usd REAL,
  cause TEXT NOT NULL CHECK (cause IN ('compaction','model_switch','effort','fast_mode','sign_in','request_settings','idle','system_or_tools','earlier_messages','request_unchanged','unknown')),
  data TEXT NOT NULL,
  PRIMARY KEY (session_id, msg_id)
) WITHOUT ROWID;
CREATE INDEX cache_breaks_ts ON cache_breaks(ts);
CREATE INDEX cache_breaks_position ON cache_breaks(session_id, byte_offset);
