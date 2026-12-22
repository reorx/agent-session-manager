# asm command-line reference

This is the specification of the `asm` command line: every command, option, default, output
format, JSON field and exit code. The CLI is built to match this file. A test
(`crates/core/src/bin/asm/spec.rs`) walks the command tree and fails when a command has no
`### asm <name>` section here, or one of its options or arguments has no row of its own in the
section's options table (named in the first cell; global options in the Global options table).
So this file may describe options before they exist, but never lag behind them.

Commands come in two groups:

- **For agents**: `search`, `session`, `projects`, `cache`, `cost`, and `transcript` with its reading options.
  They print compact plain text meant to be read as is, and `--json` where noted.
- **For people and parity checks**: `search-old`, `session-old`, `list`, `report`, `stats`,
  `index`, `favorite`, `unfavorite`, `favorites-dir`, `git`. `list`, `search-old` and `session-old`
  print exactly what the reference script `claude_session_search.py` prints (compared byte for
  byte by `scripts/compare-with-python.sh`), so their output never changes.

## Conventions

### Global options

These go before or after the command name and apply to every command.

| Option | Values | Default | Meaning |
|---|---|---|---|
| `--claude-dir DIR` | directory | `$ASM_CLAUDE_DIR`, else `$CLAUDE_CONFIG_DIR`, else `~/.claude` | Claude Code data directory to read |
| `--codex-dir DIR` | directory | `$ASM_CODEX_DIR`, else `$CODEX_HOME`, else `~/.codex` | Codex home to read. An explicit directory overrides the environment's choice of home. The rules for `sqlite_home` and `CODEX_SQLITE_HOME` within that home still apply |
| `--agy-dir DIR` | directory | `$ASM_AGY_DIR`, else `$ANTIGRAVITY_APP_DATA_DIR`, else `~/.gemini/antigravity-cli` | Antigravity CLI (`agy`) data directory to read. An explicit directory overrides the environment's choice of root. Note that `agy --resume` only works on the default root (`~/.gemini/antigravity-cli`) |
| `--db FILE` | file | `$ASM_DB`, else `~/Library/Application Support/dev.reorx.AgentSessionManager/index-cli-multi.sqlite` | The SQLite index, see Where the index is |
| `--color WHEN` | `auto`, `always`, `never` | `auto` | ANSI colors. `auto`: only when stdout is a terminal and `NO_COLOR` is unset or empty. `always` wins over `NO_COLOR` |
| `--no-color` | — | — | Same as `--color never`, and wins over `--color` when both are given |
| `--version`, `--help` | — | — | Print the version (`asm 0.1.0`) or the help, then exit 0. The version is the crate's and never changes, so it cannot tell what the CLI can do; see Checking the CLI below |

Output piped to another program or captured by an agent is never colored unless
`--color always` is given.

### Checking the CLI

Check that `asm search --help` and `asm cache --help` list `--provider`. This flag is a
capability check for both clients' sessions; `agy` among its possible values in both helps
means the build also answers Antigravity CLI (`agy`) sessions in every command for agents,
`cost`, `stats` and the favorites commands. In a checkout of the repository,
`make install-cli` builds `asm` and copies it to `~/.local/bin/asm`; the copy stays as it is
until `make install-cli` runs again.

### Where the index is

While these commands are developed, `asm` keeps an index of its own, `index-cli-multi.sqlite`,
next to the app's `index-multi.sqlite` in `~/Library/Application Support/dev.reorx.AgentSessionManager/`:
the CLI's index has a newer layout than the released app's, and one file shared by both would be
rebuilt from scratch whenever the other opened it. The two are merged again when the app ships
with these commands (plan P4). The released app keeps `index.sqlite` in the same directory (and
older `asm` builds `index-cli.sqlite`); a new index copies the usage only the old one of its kind
still holds into the shared ledger (adding what the ledger lacks, never overwriting it), trying
again on each run until the copy succeeds, and leaves the old file as it was. `--db` / `ASM_DB` still pick any file, the app's included.
Favorites and their settings live in the same directory. A session favorited in the app is a
favorite here too.

The CLI and app share three usage ledgers in the same directory as the indexes.
`usage-ledger.sqlite` retains Claude usage, `usage-ledger-codex.sqlite` retains Codex
metadata and usage, and `usage-ledger-agy.sqlite` retains Antigravity CLI (`agy`) metadata
and usage across record deletion and index rebuilds. A refresh adds observations to the ledgers
and restores retained Codex and agy usage to the index. Commands report usage from the index.

The first command on a new index builds it from every transcript: about half a minute, up to a minute
for 3,400 sessions and 8 GB of records (depending on file-cache warmth). Later refreshes take well under a second.

### The index and the write lock

A command that reads the index first brings it up to date with the files on disk (an incremental
scan, usually under 0.2 s); `--no-scan` skips that step where the command offers it, except on an
index no scan has gone through yet (see below). `stats` never refreshes. `transcript`,
`search-old` without `--index` and `session-old --conversation` read the record files and do not
touch the index at all.

Another `asm` process, or the app when `--db` points at its index, may be writing the same index;
the app also writes the shared usage ledger whenever it scans. When the scan cannot get the write
lock within 2 seconds (the ledger's within 5 seconds), the command drops the scan, prints one
line on stderr and answers from the index as it is:

```
index busy, results may miss the last few minutes
```

This is not an error: the exit code stays 0. `asm index` is the exception: it exists to write the
index, so it fails (exit 1) when the lock is taken.

Answering from the index as it is needs an index that a scan has gone through. A new index, or
one being rebuilt (`asm index --rebuild`, the app's rebuild, a version change), holds nothing
until its first scan is written, and the process holding the lock on it is writing that scan. So
on such an index the command waits for the lock up to 60 seconds instead, then answers from the
finished index, without the stderr line. A first scan of a large `~/.claude` writes for several
seconds. If the lock is still held after 60 seconds, the command fails (exit 1) and says the
index is being built by another process; run it again later, or point `--db` / `ASM_DB` at
another file. On such an index `--no-scan` is ignored (there is nothing to answer from without
the scan), and `asm index` waits the same way, then counts the files the other process wrote as
`indexed meanwhile by another process`. `asm index --rebuild` does not wait: it fails after 2
seconds, as on any index whose lock is taken.

An index holds the sessions of one Claude directory, one Codex home, and one Antigravity CLI (`agy`) root. A command run with a
different data root fails with `RootsChanged` (exit 1) and suggests `--db` or
`asm index --rebuild`, including when the index's roots change while it waits for the lock.
If only the favorites root changed, the next refresh rebuilds the index automatically and
keeps the usage ledgers. `--no-scan` and `stats` still skip refreshing an existing index.

The same holds for Codex and agy: each refresh also reads the configured Codex home and agy data directory (read only),
and an index built from one Codex home or agy root refuses
another the same way. A Codex home or agy root that cannot be read (missing, locked by the client, a directory
above it nobody may enter) fails no command: the refresh leaves that source's rows as they were.
`list`, `search-old` and `session-old` use Claude data for Python parity.

### Sources and session IDs

`search`, `projects`, `session`, `transcript`, `cost`, `cache`, `favorite`, `unfavorite`
and `stats` accept `--provider claude|codex|agy` after the command name (omit to query all
three sources). `--provider` applies before matching IDs and
computing results, totals or limits. The index is still refreshed from all configured homes.
An invalid provider or a provider that conflicts with an explicit transcript path exits 2.

IDs are the original Claude session ID, Codex thread ID, or Antigravity conversation ID. Supply the full ID or a unique
prefix. Exact matches take priority over prefix matches in source-aware lookups and
`transcript`. The same exact ID in multiple sources
is ambiguous. An ambiguous ID exits 1 and lists candidates with their source, ID and
project. When agy data is present and the candidates span different sources, a last text line
`use --provider claude|agy to select a source` names their sources (without agy data the text
keeps its earlier form). Use a longer prefix, or add `--provider` when the matches come from different sources.
For example, `asm session --provider codex 019a --json` only resolves IDs in Codex, and `asm session --provider agy a100 --json` only resolves IDs in Antigravity.

In source-aware JSON, a session is identified by `provider` (`claude`, `codex` or `agy`) and
`session_id` (the original ID). The same fields appear on ambiguity candidates, together
with `project` and `project_path`. `meta.provider` is the explicit filter or `null`.
These additions apply when the index contains Codex or agy sessions or `--provider` is given;
agy-specific breakdown fields (`agy` in `sessions_by_provider`, `agy_files` / `skipped_agy_files`
in `meta.scan`) appear when the index contains agy sessions or `--provider agy` is given.
Text output labels sources under the same conditions. Default Claude-only output keeps its
existing fields, project keys and error wording. Updated CLI help and its argument diagnostics
reflect the new options.

Several `asm` commands may run at once (an agent often starts them in parallel) next to the app:
each refresh writes a file only if no other one indexed it since it looked, so nothing is indexed
twice.

A new index (a new `--db` / `ASM_DB` path) is built by the first command that opens it, and an
index built by another version of `asm` or the app is rebuilt from scratch on first use. Commands
started at the same moment build it once: the others wait for that build and use it. When the
index needs building or rebuilding as the command opens it, and another process keeps it locked
for more than about 2 seconds (an older app writing an index of its own version, say), the command
fails (exit 1), says why the index needs building, and leaves the file alone; wait for that
process, quit the app, or point `--db` / `ASM_DB` at another file. Only a file that is not an
index at all (not an SQLite database, or a damaged one) is deleted and built again. Any other
failure to open the index (a read-only file, a full disk) fails the command with its cause.

### Time range

`search` and `projects` take the same three options:

| Option | Values | Meaning |
|---|---|---|
| `-d, --days N` | number ≥ 0, decimals allowed | Activity within the last N days (N × 24 hours before now). `--days 0` removes the limit |
| `--since DATE` | `YYYY-MM-DD` | Activity on or after local midnight of DATE |
| `--until DATE` | `YYYY-MM-DD` | Activity on or before the end of local day DATE; can be used without `--since` |

`--days` cannot be combined with `--since` or `--until`, and `--since` cannot be later than
`--until` (exit 2 for both). A session is in range when its activity span (first prompt to last
update) overlaps the range: last update at or after the start, first prompt before the end. When
the first prompt time is unknown, the span is the last update alone. A hit can be anywhere in a
session in range, even outside the range. Without any of the three, each command has its own
default, listed with the command.

The first line of the output names the range actually used:

| Range | Label |
|---|---|
| `--days 7` | `last 7 days` (`last 1 day`, `last 0.5 days`) |
| a default of 30 days | `last 30 days (default)` |
| `--since 2026-11-01` | `since 2026-11-01` |
| `--since 2026-11-01 --until 2026-11-14` | `2026-11-01 to 2026-11-14` |
| `--until 2026-11-14` | `until 2026-11-14` |
| none, or `--days 0` | `all time` |

### The current session

`search`, `projects` and the `cache` overview leave out the Claude ID in `CLAUDE_CODE_SESSION_ID`, the Codex
ID in `CODEX_THREAD_ID`, and the Antigravity CLI conversation ID in `ANTIGRAVITY_CONVERSATION_ID`.
Inside an agy subagent the variable names the subagent's own conversation, so that one is left
out, not its parent.
If multiple variables are set, each excludes only its own source, even
when the native IDs coincide. Empty or unset variables supply no ID. `--include-self`
restores all of them. Explicit `session ID` and `transcript ID` lookups ignore these variables.
The existing `meta.excluded_session` stays the excluded Claude ID or `null`. Source-aware output
adds `meta.excluded_sessions`, an array of `{ "provider": "...", "session_id": "..." }`
entries for the current IDs in the query's source scope, whether or not they would match.

### Text kinds

A session's searchable text falls into these kinds; `search --in`, the hit counts and the
snippet labels use these names.

| Kind | What it is |
|---|---|
| `prompt` | A user-side record that opens a numbered turn (see Turns): a message the user typed, a local command (`<command-name>`, `<bash-input>`), or the plan Claude Code hands over after a plan is accepted and the context cleared (`Implement the following plan:…`). Not a local command's output, not an interruption marker, not a repeat (same uuid) of an earlier user-side record with text or media of its own, not a subagent's (sidechain) record. A pasted image without text is a prompt with empty text |
| `reply` | Text the agent wrote to the user, including commentary between tool calls, not only the final answer |
| `thinking` | The agent's thinking. Only about one block in ten still has its text; the rest kept only a signature |
| `tool-input` | The input of a tool call, as text: a `description` field comes first as `# description` and a `command` field next as `$ command`, whatever the tool (Bash, Agent, Monitor, Write, …); then `key: value` per other field, nested values as JSON with `: ` and `, ` (`file_path: /x/a.rs`, `edits: [{"old_string": "a"}]`). So search an Agent call's description as `# fix the login` or `fix the login`, not `description: …` |
| `tool-output` | The output of a tool call |
| `other` | Text that showed up on the user side without being typed: the output of a local command (`<local-command-stdout>`, `<bash-stdout>`), compact summaries, background task notifications, interruption markers (`[Request interrupted by user]`), and the like |

`tool` stands for `tool-input,tool-output`, and `all` for every kind. Text Claude Code injects
on the user side for the model (skill bodies, command caveats, image size notes; `isMeta` records)
is never searched.

### Items

Hits are counted per item, and `--same-message` means one item:

- `prompt`, `reply`, `thinking`, `other`: all the text of that kind in one JSONL record. A record
  with both thinking and reply text is two items. Claude Code usually writes each block of a
  response as its own record, so a reply item is usually one block.
- `tool-input`: one tool call (a `tool_use` block); `tool-output`: one tool result (a
  `tool_result` block).

Codex uses one history item per prompt, agent message or reasoning summary. A tool call
contributes one input item and one output item when it has those texts. The tool name is
the item type (for example `commandExecution`) or the MCP tool's own name. Codex does
not contribute `other` items. Search includes fork ancestor text that belongs to the
thread's history view.

Antigravity CLI (`agy`) reads `transcript_full.jsonl` (or `transcript.jsonl`, or a saved
favorite snapshot's copy): each `USER_INPUT` is one `prompt` item (with agy's
`<USER_REQUEST>`, `<ADDITIONAL_METADATA>` and `<USER_SETTINGS_CHANGE>` wrappers stripped);
each `PLANNER_RESPONSE` contributes a `thinking` item and a `reply` item when present, plus
one `tool-input` item (`toolSummary`, `CommandLine`, then other args in agy's order) and (when
answered by `GENERIC`) one `tool-output` item (including `[<mime>: <filename>]` media lines)
per tool call; each `SYSTEM_MESSAGE` with text is one `other` item (with agy's preface and
tags stripped); retried `ERROR_MESSAGE` steps, orphan `GENERIC` results, and unknown record
types contribute `tool-output` items (an `ERROR_MESSAGE` that terminates a card as an API
error box is not searched, matching the app's detail panel).

Both ways of searching (index and scan, see `asm search`) count the same items, so `hits`,
`term_hits` and `--same-message` do not depend on which one answers.

### TERMs

`search` and `transcript --grep` take TERMs. Each TERM is one concept; inside it, `|` separates
ways of saying it, and any one of them counts. Quote a TERM so the shell passes it as one word:

```
asm search '连不上|无法连接|offline' 'healthz|健康检查'
```

- Literal text, case-insensitive (Unicode case folding, also for words shorter than 3
  characters, which the full-text index cannot look up by itself).
- Spaces around `|` do not count: `'连不上 | 无法连接'` is `'连不上|无法连接'`, and
  `' foo bar | baz'` is `'foo bar|baz'`. Spaces inside an alternative do.
- Empty alternatives are dropped: `'foo|'` is `foo`. A TERM with nothing left (`''`, `'|'`,
  `' | '`) would match everything and is an error (exit 2).
- At most 64 TERMs (exit 2).
- Literal TERMs cannot contain `|` itself; to search for a vertical bar, use `--regex` and write
  it as `\|`, e.g. `--regex 'a \| b'`.
- A TERM that starts with `-` would be read as an option. In `search`, put `--` before the TERMs
  and every option before it: `asm search --in tool -- '--force' 'push'`. In `transcript --grep`,
  attach it with `=`: `--grep=-rf`. An attached TERM is the only one of its `--grep`; give the
  others to another `--grep`, before or after it: `--grep foo --grep=-rf` (`--grep=-rf foo` is
  an error, exit 2).
- With `--regex`, each TERM is one regular expression (Rust `regex` syntax, case-insensitive
  unless it starts with `(?-i)`), and `|` is the regular expression's own alternation; spaces
  are part of the expression. A TERM that can match the empty string, an empty match at a
  position included, is an error (exit 2): `'a|'`, `'x*'`, `'\b'`, `'^'`, `'foo|\b'`. A TERM that is not
  a valid regular expression is matched as one literal text, not split at `|`, and stderr says
  `term 2 is not a valid regular expression, matched as literal text` (TERMs count from 1).
- TERMs too large for the regular expression engine are an error (exit 2), not literal text:
  one valid expression too large alone (`--regex '\w{400}'`), or several that are each fine but
  too large together (they are matched as one expression to mark them in snippets), e.g.
  `--regex '\w{200}' 'x\w{200}'`.

### Turns

Turn N is the Nth prompt and everything after it up to the next prompt, automatic exchanges
included. Turn numbers are the same in `asm search` snippets, `asm session`, `asm transcript`
and the Turn numbers of the app's detail panel. Text that comes before the first prompt belongs to
no turn.

A local command is one turn. Claude Code writes a slash command that runs without the model
(`/model`, `/clear`) as a `<command-name>` record followed by a `<local-command-stdout>` record,
and a `!` shell command as `<bash-input>` followed by `<bash-stdout>` / `<bash-stderr>`. The
command opens a turn; its output is `other` text in that turn. The app's detail panel shows the
output on an unnumbered card of its own.

A session that starts from an accepted plan begins with the plan Claude Code wrote after clearing
the context (`Implement the following plan:…`); that record is turn 1. Other text Claude Code
writes on its own, such as the note that a usage limit has reset, opens no turn.

In Codex, each `userMessage` opens a turn, including a message with only an attachment.
An automatic continuation after a prompt belongs to that numbered turn in CLI search
and selective export. Text preceding the first prompt has a `null` snippet turn.

In Antigravity CLI (`agy`), each `USER_INPUT` opens a numbered turn (even when empty).
Automatic cards (such as a `SYSTEM_MESSAGE` after a reply) belong to the preceding
numbered turn in CLI search and selective export; content preceding the first `USER_INPUT`
has a `null` snippet turn and can be read in `<automatic>` via `asm transcript --grep`.

### Hit marks and snippets

In text output, matched text is wrapped in `«` and `»`, with or without color (color makes it
bold red as well). A snippet is one line: up to 60 characters before the first hit in the item
and 140 from its start, `…` where text was cut, `⏎` for a line break.

### Times

Text output uses local time: `2026-11-14 17:09` for dates, `11-14 17:09` inside snippets. JSON
uses RFC 3339 with the local offset, to the second (`2026-11-14T17:09:55+08:00`), or `null`
when unknown.

### JSON output

With `--json` a command prints one pretty-printed JSON object on stdout and nothing else there.
Keys are `snake_case` (`tool_output` in `hits`) and always present (`null` when there is no value).
String values that name a text kind keep the command-line spelling (`"kind": "tool-output"`). The
same thing has the same key in every command (`main_model`, `project`, `project_path`,
`updated_at`, `turns`). `meta`
repeats the options under the option's own name: `meta.model` is the `--model` value, while a
session's model is its `main_model`. Lists of results look like:

```json
{ "meta": { "command": "search", "elapsed_ms": 31, "...": "..." }, "results": [ ] }
```

`meta.index_refresh` is `"done"` (the index was brought up to date), `"busy"` (the write lock
was taken and the command answered from the index as it was, see above) or `"skipped"`
(`--no-scan` on an index scanned before; on one never scanned it is `"done"`).

When a command fails (exit 1) with `--json`, stdout carries
`{ "error": { "code": "...", "message": "..." } }` and stderr the same message. `code` is
`not_found`, `ambiguous` (with a `candidates` array, see `asm session`) or `failed`.

### Exit codes

| Code | Meaning |
|---|---|
| 0 | Success, including zero results, and output its reader stopped reading (`asm … \| head`): nothing is printed about the closed pipe |
| 1 | Error: no session matches an ID, an ambiguous ID prefix, an unreadable file, an index error |
| 2 | Invalid arguments (unknown option, bad value, options that cannot go together); the message is on stderr |

## Commands for agents

### asm search

For example, `asm search --provider codex 'offline|连不上'` or `asm search --provider agy 'parser'`.
A Codex snippet's `offset` is a logical reading position; an agy snippet's `offset` is the
JSONL line's byte offset in `transcript_full.jsonl` (or `transcript.jsonl`). Codex and agy
tool inputs match per call, with fields in reading order. Codex text comes from the thread
history database or a favorite snapshot; agy text comes from `transcript_full.jsonl` (or
`transcript.jsonl`) or a favorite snapshot.

Find sessions by their content. Each TERM is one concept that the session must contain; a TERM
can list several ways of saying it (see TERMs).

```
asm search TERM... [--provider claude|codex|agy] [--in KINDS] [--tool NAME]... [--regex] [--same-message]
           [-d N | --since DATE [--until DATE]] [-p P]... [--model M] [--favorites]
           [--include-self] [--sort recent|hits] [-n N] [--snippets N] [--json] [--no-scan]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `TERM...` | one or more | required | A concept, written as in TERMs. A session is a result only when every TERM occurs somewhere in it (in different items is fine) |
| `--provider` | `claude`, `codex`, `agy` | all three | Only this source's sessions |
| `--in KINDS` | comma-separated: `prompt`, `reply`, `thinking`, `tool`, `tool-input`, `tool-output`, `other`, `all` | `prompt,reply,thinking`; `tool` with `--tool` | Which text kinds to search |
| `--tool NAME` | tool name, repeatable | all tools | Only calls of these tools (exact name, case-insensitive, e.g. `Bash`, `mcp__context7__query-docs`, `run_command`). Without `--in`, search only these tools' inputs and outputs (as `--in tool`). With `--in`, narrow the tool kinds it names to these tools and leave its other kinds alone; an `--in` without a tool kind is an error (exit 2) |
| `--regex` | — | off | Each TERM is a regular expression, see TERMs |
| `--same-message` | — | off | All TERMs must occur in one item (see Items) |
| `-d, --days N`, `--since DATE`, `--until DATE` | see Time range | all time when every kind searched is `prompt`, `reply`, `thinking` or `other` and `--regex` is off; else the last 30 days | Sessions active in this range |
| `-p, --project P` | directory or text, repeatable | all projects | Only these projects, see Projects below. Several: any of them. The next word is always P, also one starting with `-` (an encoded directory name) |
| `--model M` | model, e.g. `opus-5-5`, `claude-opus-5-5`, `gpt-5.6-sol` or `gemini-4-neon` | all | Only sessions whose displayed main model is M (agy strips effort suffixes such as `-high`). Claude uses the model that cost the most, as in `asm cost --model` |
| `--favorites` | — | off | Only favorite sessions |
| `--include-self` | — | off | Include the current session (see The current session) |
| `--sort` | `recent`, `hits` | `recent` | `recent`: last activity, newest first. `hits`: most hits first, then newest |
| `-n, --limit N` | number | `20` | At most N sessions; `0` for no limit |
| `--snippets N` | number | `3` | At most N snippets per session; `0` for none |
| `--json` | — | off | JSON output, see below |
| `--no-scan` | — | off | Do not refresh the index first |

When every kind searched is in the index (`prompt`, `reply`, `thinking`, `other`) and
`--regex` is off, the full-text index answers (tens of milliseconds). For tool kinds and
`--regex`, the scan reads Claude transcript files, Codex history, and agy conversation logs. Claude scans each file in range. A file that
cannot contain every TERM is not parsed at all; in the others, the lines parsed are those that
can contain a TERM and the user-side lines with text or media (they number the turns). Reading
dominates, at about half a second per GB of transcripts in range (more when the files are not in
the OS file cache), so give tool searches a time range. Claude subagent transcript files
are outside this search. Codex threads and agy conversations discovered as sessions can match independently.
For Codex, scans with tool kinds read the history in pages. Other scans reuse current
index rows and read newer history items, falling back to a paged read when needed.
For agy, scans read each available log (or favorite snapshot copy) into memory with a byte
prefilter and walk the same card assembly as the detail panel, so hit counts match the hits the
detail panel steps through. agy conversations without a log are not scanned.
Scans use the saved history or log for favorite snapshots.

Projects (`--project P`):

- A directory: P is `.` or `..`, or contains `/`, or starts with `~`. A relative path is taken
  from the current directory, `~` is the home directory, `.` and `..` parts are resolved
  without looking at the disk, and a trailing `/` does not matter. The directory need not exist.
  It selects the project at that directory and the projects inside it. Paths are compared both
  as written and with symlinks resolved, on either side, so `/tmp/x` and `/private/tmp/x` are
  the same project. For a directory that no longer exists, the symlinks in the part of its path
  that still exists are resolved (a deleted `/tmp/x` is still `/private/tmp/x`). Only a
  relative path reads the current directory: when it cannot be read (it was deleted since the
  shell went there), the command fails (exit 1) and says so; other values of P, and no P, work
  from such a directory.
- Anything else is text: projects whose path, or encoded directory name under `projects/`,
  contains it (case-insensitive).
- Every value `asm projects` prints works as P as printed, with `-p` too: a path, or the encoded
  directory name (`-Users-me-Code-x`) of a project whose path is unknown.
- When no project matches (no session in the index is in a project P selects, at any time), the
  result is 0 sessions, not an error (unlike `asm list`), and `try:` is only `without --project`:
  widening anything else would find nothing either.

Counting: a hit is one item (see Items) that contains at least one TERM. `hits` counts them per
kind; their sum is what `--sort hits` sorts by.

Snippets: the best items first. An item with more of the TERMs comes first, then by kind
(`prompt`, `reply`, `thinking`, `tool-input`, `tool-output`, `other`), then by position in the
session; the first picks make sure every TERM is shown at least once when the snippet limit
allows.

Text output:

```
2 sessions · terms [连不上|无法连接|offline] [健康检查|healthz] · in prompt,reply,thinking · all time · 0.03s

3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875
  updated 2026-11-14 17:09 · started 2026-11-13 07:40 · fieldcam (master) · 21 turns · $4.10
  title: 录制任务停止排查
  hits: prompt 1 · reply 4 · thinking 0
  [reply · turn 6 · 11-13 08:06] …第 12 轮开始前健康检查«连不上»摄像头网关（`«healthz»_error:URLError`）…
  [prompt · turn 5 · 11-13 08:01] …为什么录制停了，«healthz» 报错…
  resume: cd '/Users/me/Code/fieldcam' && claude --resume 3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875

9a0c33e1-7f52-4f0e-9d0b-2a1e5c6f8b10
  updated 2026-11-02 21:40 · started 2026-11-02 20:55 · homehub · 7 turns · $1.32
  title: Kestrel can't reach the relay
  prompt: kestrel 一直连不上，帮我看看是不是 healthz 的问题
  hits: prompt 2 · reply 3 · thinking 1
  [prompt · turn 1 · 11-02 20:55] kestrel 一直«连不上»，帮我看看是不是 «healthz» 的问题
  [thinking · turn 2 · 11-02 21:03] …the «healthz» endpoint returns 503 while the app is «offline»…
  resume: cd '/Users/me/Code/homehub' && claude --resume 9a0c33e1-7f52-4f0e-9d0b-2a1e5c6f8b10
```

- First line: `N sessions`, then `(showing M)` when the limit cut the list, the terms (one `[...]`
  each), ` · regex` and ` · same message` when given, `in` with the kinds (and ` · tools Bash,Read`
  with `--tool`), the filters given (` · project fieldcam`, several joined with `,`;
  ` · model opus-5-5`; ` · favorites`), the range label, and the elapsed time.
- Per session, separated by a blank line: the full session ID; a line with last update, start
  (left out when unknown), project name (last path component) with the git branch in
  parentheses when known, the number of turns, and the cost (left out when unknown); `title:`,
  the session's title or else the first line of its first prompt (one line, at most 120
  characters; `(no prompt)` when there is neither); `prompt:`, the first prompt as one line of at most 160 characters, only when the
  session has a title of its own; `hits:`, every kind searched with its count (zeros included);
  the snippets, each as `[KIND · turn N · MM-DD HH:MM] text`, where a tool kind is followed by
  the tool name (`[tool-output Bash · turn 6 · 11-13 08:06]`), `turn N` is left out for text
  before the first prompt and the time when the item has none; `resume:`, the command that resumes the session, or `resume: none (…)`
  with the reason when it cannot be resumed (see `asm session`).
- When the limit cut the list, the last line is `showing 20 of 57 sessions, use -n for more`.
- With no result the output is the first line (`0 sessions · …`) and a line starting with
  `try: ` that lists, separated by ` · `, what can be widened, in this order and only those that
  apply: `--days 0 for all time` (a time limit was in effect), `--in all for every kind` (not every
  kind was searched), `fewer terms` (more than one TERM), `without --same-message`,
  `without --project` / `--tool` / `--model` / `--favorites` (each one given). When none of
  these applies (all time, every kind, one TERM, no filter), it is `other ways of saying each TERM`.
  When no project matches `--project`, it is only `without --project` (see Projects).

JSON output (`--json`):

```json
{
  "meta": {
    "command": "search",
    "terms": [["连不上", "无法连接", "offline"], ["健康检查", "healthz"]],
    "regex": false,
    "regex_fallback": [],
    "same_message": false,
    "kinds": ["prompt", "reply", "thinking"],
    "tools": [],
    "range": { "label": "all time", "since": null, "until": null, "default": true },
    "projects": [],
    "model": null,
    "favorites": false,
    "excluded_session": "5d0c2a4e-1111-4c4c-9a9a-0123456789ab",
    "sort": "recent",
    "engine": "index",
    "scan": null,
    "index_refresh": "done",
    "elapsed_ms": 31,
    "total": 2,
    "shown": 2,
    "truncated": false,
    "hints": []
  },
  "results": [
    {
      "session_id": "3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875",
      "title": "录制任务停止排查",
      "first_prompt": "为什么录制停了，healthz 报错",
      "project": "fieldcam",
      "project_path": "/Users/me/Code/fieldcam",
      "cwd": "/Users/me/Code/fieldcam",
      "branch": "master",
      "started_at": "2026-11-13T07:40:12+08:00",
      "updated_at": "2026-11-14T17:09:55+08:00",
      "turns": 21,
      "cost_usd": 4.1,
      "main_model": "claude-opus-5-5",
      "kind": "cli",
      "favorite": false,
      "transcript": "/Users/me/.claude/projects/-Users-me-Code-fieldcam/3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875.jsonl",
      "resume": "cd '/Users/me/Code/fieldcam' && claude --resume 3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875",
      "hits": { "total": 5, "prompt": 1, "reply": 4, "thinking": 0, "tool_input": null, "tool_output": null, "other": null },
      "term_hits": [4, 2],
      "snippets": [
        {
          "kind": "reply",
          "tool": null,
          "turn": 6,
          "time": "2026-11-13T08:06:31+08:00",
          "offset": 183402,
          "terms": [0, 1],
          "text": "…第 12 轮开始前健康检查«连不上»摄像头网关（`«healthz»_error:URLError`）…"
        }
      ]
    }
  ]
}
```

| Field | Meaning |
|---|---|
| `meta.terms` | One array per TERM, its alternatives as given, empty ones dropped (the whole TERM is one entry with `--regex`) |
| `meta.regex_fallback` | With `--regex`, the indexes (from 0, into `meta.terms`) of the TERMs that did not compile and were matched as literal text |
| `meta.kinds` | Kinds searched, `tool` and `all` expanded, in the order of the Text kinds table, spelled as on the command line (`tool-input`) |
| `meta.tools` | `--tool` values |
| `meta.range` | `label` as in the first line; `since` and `until` the instants it covers (`until` exclusive), `null` when open; `default` is true when no range option was given |
| `meta.projects`, `meta.model`, `meta.favorites` | The filters as given |
| `meta.excluded_session` | The excluded Claude session ID when Claude is in scope and `--include-self` is absent, whether or not it would have matched; else `null` |
| `meta.engine` | `index` or `scan` (see How it searches) |
| `meta.scan` | With the `scan` engine, what it read: `files` (Claude transcripts in range), `skipped_files` (Claude byte prefilter), `bytes`, `skipped_bytes`; `null` with the index. Source-aware scan output adds `codex_threads` read and `skipped_codex_threads` with unavailable history or a failed read; when agy is present or `--provider agy` is given, it also adds `agy_files` (agy logs opened) and `skipped_agy_files` (skipped by byte prefilter) |
| `meta.total`, `meta.shown`, `meta.truncated` | Sessions found, sessions in `results`, whether the limit cut the list |
| `meta.hints` | The `try:` suggestions of an empty result, each as a string; empty otherwise |
| `title` | The session's title, else the first line of its first prompt, cut as in the text output (one line, at most 120 characters); `null` when there is neither |
| `first_prompt` | The first prompt as `asm session` defines it (the first user line with text, cleaned of injected tags), at most 2,000 characters (`…` when cut); `null` when there is none |
| `project` | Last component of `project_path` (else of `cwd`, else the encoded directory name under `projects/`) |
| `project_path`, `cwd` | The project directory and the working directory the session started in |
| `turns` | Number of turns, counted where the snippets' turn numbers come from (the index, or the transcript as the scan read it), so no snippet's turn is above it |
| `cost_usd` | Cost priced from token usage, subagents included; `null` when no call could be priced |
| `main_model` | Main model (the one that cost the most; agy strips effort suffixes), `null` without API calls or recorded models |
| `kind` | `cli`, `sdk`, `background`, `subagent`, `exec`, `app-server`, `other` or `history` (the app's Kind column) |
| `transcript` | Claude record path, Codex rollout or snapshot path, or agy log (`transcript_full.jsonl` / `transcript.jsonl`) or snapshot directory, when available. Codex searches use history items |
| `resume` | The resume command, `null` when the session cannot be resumed (see `asm session`) |
| `hits` | `total`, then every kind with its count: `prompt`, `reply`, `thinking`, `tool_input`, `tool_output`, `other`; `null` for a kind not searched |
| `term_hits` | Per TERM, how many items contain it |
| `snippets[].kind`, `.tool` | Text kind; the tool name for tool kinds, else `null` |
| `snippets[].turn`, `.time` | Turn number (`null` before the first prompt) and the item's time |
| `snippets[].offset` | Claude and agy: byte offset of the JSONL line. Codex: integer key in logical reading order. Use `turn` to read the hit |
| `snippets[].terms` | Indexes (into `meta.terms`) of the TERMs the item contains |
| `snippets[].text` | The snippet, with `«»` marks |

Exit codes: 0, also for zero results; 1 on an index error; 2 for invalid arguments: an unknown
kind in `--in`, a TERM with nothing to match (see TERMs), `--tool` with an `--in` that names no
tool kind, `--days` with `--since`, `--since` later than `--until`.

### asm session

For example, `asm session --provider codex 019a --json` or `asm session --provider agy a100 --json`.
A Codex card uses the Codex resume rules; an agy card uses the agy resume rules (`cd '<cwd>' && agy --resume <id>`
for a single existing workspace on the default root, `agy --resume <id>` without `cd` for a
missing workspace or multi-workspace conversation, or `none (<reason>)` when deleted, missing
`conversations/<id>.db`, not a UUID, or outside `~/.gemini/antigravity-cli`).
Codex's `transcript` path, when present, points to the rollout or snapshot and can be passed to `asm transcript`;
a thread may have readable history without a rollout. agy's `transcript` path points to
`transcript_full.jsonl` (or `transcript.jsonl`) or its favorite snapshot directory; when no log
is available, text explains why (deleted or no transcript log, noting when only follow-up prompts
in `history.jsonl` exist). Codex token totals are `null` when there are no
counted responses or any counted response lacks the field. An explicit zero counts as a value.
With an unknown input cache split, `tokens.input` is total input (when known),
and the cache fields and hit rate are `null`. For agy, `tokens` fields are `null` when no API
calls have been recorded (agy reports no cache writes, so text omits `cache write`). Text uses `—` for unknown token
values and dates. Tool counts come from the thread's own history or snapshot for Codex, and
from the indexed log for agy; an unreadable history or agy conversation without a log gives
`tools: null` (`—` in text), while readable content without tools gives `{}` (`0 calls`). The
model list includes models from the counted responses (excluding unknown empty names). `client_total_tokens` is the optional Codex state-database
counter. `cost_coverage` gives the estimate and counts of complete, partial
and unknown response costs for Codex and agy. Text adds `*` to a positive partial estimate (and uses `<$0.01*` under one cent).

Show one session's metadata: what it was about, where it ran, how big it got, and how to resume
it.

```
asm session ID [--provider claude|codex|agy] [--json] [--no-scan]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `ID` | full session ID or a unique prefix | required | The session. An empty or blank ID is an invalid argument (exit 2, `error: ID is empty`), not a prefix of every session |
| `--provider` | `claude`, `codex`, `agy` | all three | Resolve the ID within this source |
| `--json` | — | off | JSON output |
| `--no-scan` | — | off | Do not refresh the index first |

Text output:

```
3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875
  title:        录制任务停止排查
  first prompt: 为什么录制停了，healthz 报错
  last prompt:  好的，提交吧
  project:      /Users/me/Code/fieldcam
  cwd:          /Users/me/Code/fieldcam
  branch:       master
  kind:         cli
  favorite:     no
  started:      2026-11-13 07:40
  updated:      2026-11-14 17:09
  turns:        21 (23 prompts)
  tools:        Bash 120 · Read 45 · Edit 30 · Grep 12 · Write 3 · Glob 2 · Task 1 · TodoWrite 1 (+2 more)
  files:        5 changed: src/fieldcam/health.py, src/fieldcam/recorder.py, tests/test_health.py, README.md, Makefile
  cost:         $4.10 (Claude Code recorded $4.02)
  tokens:       in 1.2M · out 50k · cache read 10M · cache write 500k · hit 87.3%
  context:      412k / 1M (41%) at the end · peak 655k
  models:       claude-opus-5-5 (main), claude-haiku-4-5
  subagents:    3
  transcript:   /Users/me/.claude/projects/-Users-me-Code-fieldcam/3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875.jsonl (2.1 MB)
  resume:       cd '/Users/me/Code/fieldcam' && claude --resume 3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875
```

- Prompts are one line of at most 300 characters. A missing value is `—`.
- `first prompt`: the first user line with text, cleaned of injected tags, as the app's table
  and `asm list` show it. `last prompt`: the last prompt (see Text kinds) with text, cleaned of
  injected tags, so never a task notification, a compact summary or an interruption marker; for a
  history-only session, the last prompt in `history.jsonl`. The app's Last prompt can differ:
  it takes the last user line with text, the reference script's way.
- `turns`: turns as defined above, then in parentheses the Prompts count of the app's table and
  of `asm list`, which counts user-side lines the reference script's way (task notifications and
  compact summaries included, images pasted without text not), so the two differ either way.
- `tools`: calls per tool, most used first, at most 8 named. `files`: files the session wrote or
  edited, relative to the project when inside it, at most 10 named, then `(+N more)`.
- `cost`: priced from token usage, subagents included; the cost Claude Code recorded itself in
  parentheses when it recorded one.
- `tokens`: `in` is uncached input; `hit` is cache reads over all input (uncached, cache writes and
  cache reads), to one decimal, rounded down, as in the app; left out without input.
- `context`: the last main-thread prompt against the model's context window, then the peak.
- `transcript`: the record file and its size; `(favorite copy)` after it when only the copy kept
  by favoriting is left; `none (history only)` when Claude Code kept only the prompts in
  `history.jsonl`, so there is nothing to read or resume.
- `resume`: the command to continue the session in Claude Code: `cd 'PROJECT' && claude --resume ID`
  when the project directory exists, else `claude --resume ID`. `none (history only)` or
  `none (only a favorite copy is left)` when Claude Code no longer has the transcript, and
  `none (no plain session id)` for an ID that is not letters, digits and `-` (never put on a
  command line).

When the prefix matches several sessions, nothing goes to stdout; stderr lists them (ID, last
update, title as in `asm search`), most recently updated first, at most 20 and then a line
`  … N more`, and the exit code is 1:

```
prefix '3c7e' matches 3 sessions:
  3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875  2026-11-14 17:09  录制任务停止排查
  3c7e0f17-2a9e-4c1d-8f3e-7d6b5a4c3b2a  2026-10-30 11:02  Fix the release script
  3c7e9c44-0d1e-4f2a-b3c4-d5e6f7a8b9c0  2026-09-12 08:45  (no prompt)
```

With no match: `no session matches '3c7e'` on stderr, exit 1.

JSON output:

```json
{
  "meta": { "command": "session", "query": "3c7e", "index_refresh": "done", "elapsed_ms": 4 },
  "session": {
    "session_id": "3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875",
    "title": "录制任务停止排查",
    "first_prompt": "为什么录制停了，healthz 报错",
    "last_prompt": "好的，提交吧",
    "project": "fieldcam",
    "project_path": "/Users/me/Code/fieldcam",
    "cwd": "/Users/me/Code/fieldcam",
    "branch": "master",
    "kind": "cli",
    "favorite": false,
    "started_at": "2026-11-13T07:40:12+08:00",
    "updated_at": "2026-11-14T17:09:55+08:00",
    "turns": 21,
    "prompts": 23,
    "tools": { "Bash": 120, "Read": 45 },
    "files": ["src/fieldcam/health.py", "src/fieldcam/recorder.py"],
    "cost_usd": 4.1,
    "recorded_cost_usd": 4.02,
    "tokens": { "input": 1200000, "output": 50000, "cache_read": 10000000, "cache_write": 500000, "hit_rate": 0.873 },
    "context": { "last": 412000, "peak": 655000, "window": 1000000 },
    "main_model": "claude-opus-5-5",
    "models": ["claude-haiku-4-5", "claude-opus-5-5"],
    "subagents": 3,
    "transcript": "/Users/me/.claude/projects/-Users-me-Code-fieldcam/3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875.jsonl",
    "transcript_bytes": 2202009,
    "favorite_copy": false,
    "resume": "cd '/Users/me/Code/fieldcam' && claude --resume 3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875"
  }
}
```

| Field | Meaning |
|---|---|
| `first_prompt`, `last_prompt` | As in the text lines, at most 2,000 characters (`…` when cut); `null` when there is none |
| `turns`, `prompts` | As in the `turns` line |
| `tools` | Every tool with its call count |
| `files` | Every file written or edited, as in the `files` line but not cut |
| `recorded_cost_usd` | What Claude Code recorded itself, `null` when nothing |
| `tokens` | Token sums over every API response, subagents included; `input` is uncached input; `hit_rate` is cache reads over all input as an exact ratio (0–1, `null` without input) |
| `context` | `last` and `peak` main-thread prompt tokens, `window` of the model; `null` each when unknown |
| `transcript`, `transcript_bytes` | An available Claude file, Codex rollout, agy log, or snapshot directory. A snapshot directory has no file size. Either field can be `null` |
| `favorite_copy` | True when `transcript` is the copy kept by favoriting because the original is gone |
| `resume` | `null` when the session cannot be resumed |

The other fields are as in `asm search`. With an ambiguous prefix, default Claude-only
stderr has the first line (`prefix '3c7e' matches 3 sessions:`). Source-aware stderr also
lists candidates. In JSON mode stdout carries
`{ "error": { "code": "ambiguous", "message": "...", "candidates": [{ "session_id": "...", "updated_at": "...", "title": "..." }] } }`
(all candidates, not only 20); with no match, `code` is `not_found`.

Exit codes: 0; 1 when no session or several sessions match; 2 for invalid arguments, an empty ID
included.

### asm projects

For example, `asm projects --provider codex --json` or `asm projects --provider agy --json`.
Source-aware output groups known projects by real path (`project_key`) and falls back to the
encoded directory or unknown-project key. Each result adds `sessions_by_provider`:
`{ "claude": N, "codex": M }` when only Claude and Codex are present, or
`{ "claude": N, "codex": M, "agy": K }` when the index contains agy sessions or `--provider agy`
is given. Text shows the same counts.

List the projects that have sessions, most recently active first. Use it to find the `--project`
value when the user names an app or a repository loosely.

```
asm projects [--provider claude|codex|agy] [-d N | --since DATE [--until DATE]] [-n N] [--include-self] [--json] [--no-scan]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `-d, --days N`, `--since DATE`, `--until DATE` | see Time range | all time | Only projects with a session active in the range |
| `-n, --limit N` | number | `50` | At most N projects; `0` for no limit |
| `--include-self` | — | off | Count the current session too |
| `--provider` | `claude`, `codex`, `agy` | all three | Count only this source's sessions |
| `--json` | — | off | JSON output |
| `--no-scan` | — | off | Do not refresh the index first |

Text output:

```
3 projects · last 30 days · 0.01s
2026-11-14 17:09   21 sessions  /Users/me/Code/fieldcam
2026-11-13 10:02    3 sessions  /Users/me/Code/homehub
2026-11-02 09:15    1 session   /Users/me/Code/scripts
```

- First line: `N projects`, `(showing M)` when cut, the range label, the elapsed time.
- One line per project: last activity, the number of sessions active in the range (all of the
  project's sessions without a range, history-only ones included), and the project path (the
  encoded directory name, starting with `-`, when the path is unknown). Either works as a
  `--project` value as printed, `-p -Users-me-Code-x` included.
- Ties in last activity go by path. When the limit cut the list, the last line is
  `showing 50 of 216 projects, use -n for more`.
- The current session is left out of the counts and of the last activity unless
  `--include-self`; a project whose only session in range is the current one is not listed.

JSON output:

```json
{
  "meta": { "command": "projects", "range": { "label": "last 30 days", "since": "2026-10-16T17:10:00+08:00", "until": null, "default": false },
            "excluded_session": null, "index_refresh": "done", "elapsed_ms": 9, "total": 3, "shown": 3, "truncated": false },
  "results": [
    { "project_path": "/Users/me/Code/fieldcam", "project": "fieldcam", "project_key": "-Users-me-Code-fieldcam", "sessions": 21, "updated_at": "2026-11-14T17:09:55+08:00" }
  ]
}
```

| Field | Meaning |
|---|---|
| `project_path` | Project directory, `null` when unknown |
| `project` | Last component of `project_path`, else `project_key` |
| `project_key` | Source-aware: real project path when known, otherwise its fallback key. Default Claude-only: encoded directory name under `projects/` |
| `sessions_by_provider` | Source-aware: sessions counted per provider (`claude` and `codex`, plus `agy` when agy is present or `--provider agy` is given) after applying filters |
| `sessions` | As in the text line |
| `updated_at` | Last activity: the latest last update of the sessions counted |

Exit codes: 0; 1 on an index error; 2 for invalid arguments.

### asm cache

Inspect cached input, Claude cache rebuilds and Codex and agy cache read drops from the index. Examples:

```sh
asm cache --project fieldcam --by day --json
asm cache 3c7e91a2 --calls
asm cache --provider codex --by day
asm cache --provider agy a100 --calls
asm cache -d 1 --sort cost
```

| Option | Meaning |
|---|---|
| `ID` | Optional session ID or unique prefix; inspect its entire lifetime. |
| `--provider` | `claude`, `codex` or `agy`: only this source's calls, or resolve ID in this source. |
| `-d, --days N` | Rolling N × 24 hours; decimals allowed, 0 means all time. Default 7. |
| `--since DATE` | Include calls from local midnight on DATE. |
| `--until DATE` | Include DATE in full; exclusive upper bound is the following local midnight. |
| `-p, --project P` | Repeatable project directory or substring, same matching as search. |
| `--model M` | Normalized model of each call, including subagents; not the session's main model. |
| `--include-self` | Include the current Claude, Codex and agy sessions, otherwise excluded in overview. |
| `--by GROUP` | Add groups: day, project, model. |
| `--sort ORDER` | Session ranking: rebuild-cost (default, descending), hit (ascending), tokens (descending), cost (what the calls in range cost, descending). |
| `-n, --limit N` | Show at most N sessions; default 10, 0 means unlimited. |
| `--calls` | ID only: include the session's indexed calls, in source order. |
| `--json` | One pretty JSON object. |
| `--no-scan` | Skip refresh on an index scanned before; cold indexes still build. |

Overview filters **calls**, including calls in sessions that began before the range.
Date ranges are `[since, next midnight after until)`, as in search; `--days`
conflicts with dates. `--by day` uses local calendar days, not Usage's 04:00 day.
Unknown timestamps are excluded from bounded ranges; all-time queries retain them
in the null day group. api_usage timestamp 0 denotes unknown.

Tokens come from billing responses, including subagents. Main-thread call counts
and rebuilds come from the independent cache snapshots. Subagents never add
main-thread calls or rebuilds. Hit rate is cache_read / (input + cache_write_5m +
cache_write_1h + cache_read). Rebuild cost is the stored cost of that call's cache
writes, identical to the conversation card. Rebuilds group by their current model. Model values retain the `claude-` prefix,
strip catalog suffixes/date versions; filters accept names with or without `claude-`.
The separate facts are aggregated independently, never multiplied by a join.

The overview prints range, session and main-thread call counts, input token
composition, rebuild count/written tokens/cost, all observed causes (idle includes
median gap), optional groups, then ranked sessions with ID, time, project, hit,
rebuilds, cost and title. Unknown ratios/times/turns render `—`, unknown costs
`unpriced`. If there are no billing or main-thread calls, print `0 calls in range`.
Zero denominators are JSON null. Zero rebuilds cost 0; any unpriced rebuild makes
its aggregate cost null (the count remains available). Unknown prices do not
remove tokens. Ranking puts unknown costs/hits last, then breaks ties by session
updated time descending and ID ascending. Groups sort by key ascending, unknown
last; causes by code ascending. Limit truncates only the session ranking, never
totals, causes or groups. Sessions are counted if any matching fact exists.

`--sort cost` ranks by what a session's calls **in the range** cost at API prices:
the question "which session was the most expensive in the last day". `asm cost
--since` filters sessions by their last update and gives each session's whole-life
total; this does not. The amount is the sum, over the calls whose time is in the
range (and, with `--model`, whose model matches), of the same per-call estimate
`asm cost` and the app use (`api_usage.cost_usd` for Claude; OpenAI prices for
Codex; Gemini prices for agy). Claude subagent calls count toward the parent
session, as in `asm cost`. A Codex or agy row counts only its own calls (a child
thread or subagent is its own row here, as in every cache count); a Codex child
whose own row is gone stays with its parent. Every session with a priced or
unpriced call in the range is ranked, including one whose only calls in range
are a subagent's. A session with no estimate at all (`—`, JSON null) ranks after
the priced ones; a partial estimate (some calls unpriced) is a lower bound
marked `*`. Ties keep the usual order (updated time descending, then ID). Sorts
other than cost print and return exactly what they did before.

With `--sort cost` the heading is `top sessions by cost:` and every session line
(Claude, Codex, agy) ends with `· cost in range $1.23` (`—` without an estimate,
`$1.23*` partial). In JSON each result gains `estimated_usd` (number or null) and
`partial` (boolean), the fields `asm cost --json` uses; `meta.sort` is `"cost"`.
Totals and groups do not change.

All text percentages are truncated to one decimal place, as in `asm session`; JSON ratios are unchanged.

Cache text uses local `YYYY-MM-DD HH:MM` timestamps, comma-separated integer
counts (`1,420,518,337` tokens), and singular `1 session` / `1 main-thread call`.
Durations use the largest two units, truncated: `2h 0m`, `10m 25s`, `5m 0s`,
`12s`; negative intervals retain their sign, unknown intervals print `—`.
Every rebuild line shows its interval to the call it continues, not necessarily
the immediately preceding row after a rewind. For idle, `gap … / TTL …` retains
the detector's interval (request starts when both exist, otherwise replies).
For other causes, `reply gap …` uses persisted reply times, since request-start
times are not stored in the result tables. If the ancestor is missing, use the
preceding indexed call, as the detector does; if either reply time is missing,
show `reply gap —`. This is text-only: JSON keys and values remain unchanged,
including numeric tokens, RFC3339 times and idle cause `gap_ms` / `ttl_ms`.

ID mode ignores the current-session exclusion and rejects explicit time, project,
model, include-self, by, sort and limit options (exit 2), even when their values
would equal defaults. It prints metadata, lifetime statistics, then rebuilds in
transcript byte order; `--calls` adds calls in that same order. Calls before the
first prompt and in AUTO have null turns, never turn 0. History-only sessions have
empty details; missing transcripts still show persisted facts. Calls use the first
cache snapshot, while total Hit uses the billing snapshot (last response block).

JSON overview has `meta`, `totals`, `groups`, `results`. ID mode additionally has
`session`, `rebuilds`, `calls`; these are null / empty arrays in overview. `calls`
is an empty array unless requested. `meta` contains command (`cache`), query
(ID or null), range, projects, model (normalized or null), excluded_session, by,
sort, limit, index_refresh, elapsed_ms, total, shown, truncated. ID has all-time
range, null sort/limit/by and total=shown=1. `results` is empty in ID mode.

A statistics object has `calls` (billing responses, including subagents),
`main_thread_calls`, `tokens` (input, cache_write_5m, cache_write_1h, cache_read,
output, web_search), `input_tokens`, `hit_rate`, `write_rate`, `uncached_rate`,
`write_1h_share`, `rebuilds`, `written`, `cost_usd`, `unpriced_rebuilds`, `causes`.
Each cause is `{cause, rebuilds, written, cost_usd, unpriced_rebuilds,
median_gap_ms}`; non-idle median is null. Codes: compaction, model_switch, effort,
fast_mode, sign_in, request_settings, idle, system_or_tools, earlier_messages,
request_unchanged, unknown.

Groups are `{key, stats}`, where key is a date, project path (encoded name if
unknown), normalized model, or null for unknown day. Results are `{session_id,
title, project, project_path, started_at, updated_at, stats}`. `session` has the
same metadata without stats. Rebuilds are `{msg_id, offset, turn, time, model,
dropped, written, cost_usd, cause}`. Cause has `kind` (the code above), plus
`from` for model_switch, `from/to` for effort, `on` for fast_mode, `gap_ms/ttl_ms`
for idle; other causes have only kind. Calls are `{msg_id, offset, turn, time,
model, prompt_tokens, prompt_cache_read, tokens, rebuild}`; rebuild is boolean.
Times use the common RFC3339 convention; all named fields are present.

The legacy `totals`, `groups`, `rebuilds` and `calls` describe Claude. Source-aware results
label each session and put Codex metrics in its `stats`. When Codex is in scope (the index
contains Codex sessions or `--provider codex` is given, and no other provider is chosen),
`codex` contains `totals`, `groups`, `read_drops` and `calls`. In a Codex-only query the
top-level Claude totals are null and its arrays are empty. The two sources share the ranking
and its limit. Codex has no rebuild cost, so it sorts after known amounts under the default
ranking. Use `--sort hit` or `--sort tokens` to compare either source with the same metric.

Codex statistics have `calls`, `complete_inputs`, `input_tokens` (whole reported input),
`cached_tokens` (known reads), `hit_rate`, `comparable_pairs` and `read_drops`.
Hit rate requires complete input splits for every call and a positive total input. Missing buckets
stay unknown and a known subtotal can be a lower bound. A drop of at least 10,000 read tokens is
reported when consecutive calls on the same main thread and model are comparable. `read_drops` in
statistics is null without a comparable pair, and 0 when pairs were compared with no drop.
Compaction, model changes and rollbacks break continuity. Their observations are separate from
drop counts. Codex supplies no rebuild cause, cost or TTL.

Overview statistics include live subagent calls once, under their executing thread, and retained
calls of deleted children under their owner. ID mode uses the chosen thread's own calls. Each
Codex detail entry carries `thread_id`, `response_id`, zero-based `seq`, `turn_id`, `time`, `model`,
`tokens`, `comparable`, `dropped`, one-based `thread_call` and the observations `context`
(compacted, model_changed, rolled_back). An observation belongs to the boundary **before** its
numbered call. A read drop uses P3's continuous pair ending at `thread_call`. Its nearby
observations are boundaries immediately before the preceding or following call, one call away.
Text gives both call numbers. Each entry in `read_drops` has `nearby_observations`, an array of
`{thread_call, context}` at those boundaries. With `--calls`, text and JSON also show each own
call and its context, including distant boundaries. Group membership and bounded ranges use the
time of the later call in a compared pair, including when its predecessor is outside the range.

Antigravity CLI (`agy`) is in scope when the index contains agy sessions or `--provider agy` is
given, and no other provider is chosen; in ID mode, when the session is agy's. Then the JSON has
`agy` with `totals`, `groups`, `main`, `read_drops` and `calls`, and text gives an `agy · …` line
for the totals and each group; without agy in scope there is no `agy` key and no such line. agy
logs only cache reads (no cache writes, TTL or request settings), so there are no agy rebuilds,
rebuild costs or causes beyond a model change: agy sorts after known amounts under the default
ranking, as Codex does. A call is a `PLANNER_RESPONSE` with usage. In step order, each call of a
main conversation is compared with the one before it; reading 10,000 or more fewer tokens from the
cache is a read drop, never called a rebuild. Its `cause` is `model_switch` when both calls name a
model and their base names differ (an effort level such as `-high` is the same model), else
`unknown`; nothing is guessed from the time between calls. A subagent's conversation (it names a
parent, an orphan's too, or is nested, or its usage counts under another conversation) is never
compared: its calls are listed and counted, and its `read_drops` is null. The overview counts each
agy conversation's own calls once, under its own row (a subagent's calls are not added to its
parent's statistics, unlike `cost`), and ID mode the chosen conversation's own calls; `main` is
null in the overview, and in ID mode true when the conversation was compared.

agy statistics have `calls`, `input_tokens` (the whole input: uncached plus read from the cache),
`cache_read_tokens`, `hit_rate` (cache read / input, null without input), `comparable_pairs`,
`read_drops` (null without a comparable pair, 0 when pairs were compared with no drop) and
`model_switch_drops`. The time range, `--by day` (local calendar day) and unknown times (0) follow
the rules above, by each call's own time (a pair by its later call); `--model` matches a call's base
model, every effort level of it, with or without `claude-` for Claude models; `--by model` groups by
base model, null for a call without a model. In ID mode, each agy entry of `calls` (with
`--calls`) and `read_drops` has `conversation_id`, `step_index`, one-based `conversation_call` (its
place among the conversation's calls in step order), `turn` (the numbered turn it follows, null
before the first prompt), `time`, `model` (as agy named it; null when not known), `tokens`
(`input` uncached, `cache_read`, `output`), `comparable`, `dropped`, `cause` (null unless a drop)
and `model_changed_from` (the model of the call before, when this call's base model differs). Each
read drop also has `nearby_observations`, the model changes before the preceding or following call
(one call away): `[{conversation_call, model_changed_from, model}]`.

agy text: totals and groups print `agy · hit … · R read / I input · N calls · read drops D (P
comparable pairs)`, adding `· K after a model change` when some drops followed one; without a call
(say, a `--model` agy never ran) R and I are `—`, as Codex writes them, while the JSON keeps 0 for
the token counts and null for `hit_rate`. ID mode prints
`agy · main conversation · …` or `agy · subagent conversation, not compared · …`, then each drop as
`conversation call N · turn T · step S · TIME · MODEL · cache read drop · X fewer tokens · cause
unknown` (or `· after a model change from M`), its nearby observations as `  before conversation
call M · model changed from A to B`, and with `--calls` one line per call (`conversation call N ·
TIME · turn T · step S · MODEL · uncached U · read R · output O`, then `· model changed from M
before this call` and `· cache read drop` where they apply). A ranked agy session's line carries
the same statistics as the totals line.

Exit/error behavior matches session: 0 success (including empty), 1 runtime or
lookup error, 2 invalid arguments; JSON runtime errors carry `error.code` of
not_found, ambiguous (with candidates), or failed. Lock fallback warns on stderr
and returns indexed data with meta.index_refresh=busy; no-scan reports skipped.

### asm transcript

For example, `asm transcript --provider codex 019a --turns 2 --thinking --tools` or
`asm transcript --provider agy a100 --outline`.
All reading options work on Claude, Codex and agy sessions. Explicit paths can point to a Claude
record file, a plain or zstd-compressed Codex rollout, a Codex favorite package
(its directory, manifest, conversation or packaged rollout), an agy conversation log
(`transcript_full.jsonl` or `transcript.jsonl`, recognized by record content or agy's
`.system_generated/logs/` path), or an agy favorite package (`favorites/agy/<id>/` directory,
manifest, or packaged log). A Codex rollout supplies its thread ID from its first record; an agy
log under `brain/<id>/.system_generated/logs/` takes its conversation ID from the path, else the
file stem. Codex text comes from the configured history database or a saved snapshot; agy text
comes from the log or a saved snapshot. A saved favorite takes precedence over its live copy,
whether the ID is exact or a prefix. If a session's history or log cannot be read (or an agy
conversation has no log, only follow-up prompts in `history.jsonl`, or was deleted by agy), the
command exits 1 and reports why. The command needs no ASM index, including for prefix resolution;
it reads the agy ledger beside the index when one exists, never creates the file and never
changes what it holds (closing the read-only connection may still fold a leftover `-wal` into the
main file, as any SQLite reader does).
The default treats an existing file without a Codex header, agy log content/path, or package manifest
as a Claude transcript. Source-aware ID lookup includes identities that only
have input history (Claude, Codex and agy), and agy conversations that agy deleted but the agy
ledger still keeps, also when agy's data directory is gone (the same identities `session` sees). If the selected session has no exportable record, export
exits 1 with that reason. Default Claude-only ID lookup keeps its legacy diagnostics.

A session that made a commit has its full export saved by `asm git`. The full export of a full ID
reads that saved text first, after bringing it up to date when the agent's record has changed, and
looks for the agent's record only when nothing is saved. A prefix looks in the agents' records
first. Once the agent has deleted its record, only the saved text is left: the reading options
(`--outline`, `--turns`, `--grep`, `--thinking`, `--tools`) exit 1 and name the saved file.

For a Codex or agy search hit with `turn: null`, use `--grep` without `--turns`
(add `--tools` for a tool hit). Automatic content before the first numbered
turn appears in an `<automatic>` section with no user prompt. That section
can count toward `matched` or `context`, while `turns` counts only numbered
turns. A plain `--outline` lists numbered turns, and `--outline --grep` can
also show an `auto` line for the section.

Export a session's transcript as compact text with XML-style tags, whole or in part. Without
reading options the output is the full export, unchanged: each turn's prompt, a one-line summary
of the tools called, and the agent's final reply. The reading options let an agent look at the
outline first and then read only the turns it needs.

```
asm transcript INPUT [--provider claude|codex|agy] [-o FILE]
asm transcript INPUT [--provider claude|codex|agy] [--outline] [--turns RANGE] [--grep TERM... [--regex] [--context N]] [--thinking] [--tools] [-o FILE]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `INPUT` | transcript path, favorite snapshot directory/file, full session ID or unique prefix | required | The session. Put it before `--grep`, which takes every following word up to the next option |
| `--provider` | `claude`, `codex`, `agy` | all three | Resolve the ID within this source. An explicit path must belong to this source |
| `-o, --output FILE` | file | stdout | Write to FILE instead; FILE must not exist yet |
| `--outline` | — | off | One line per turn instead of the text |
| `--turns RANGE` | `N`, `N-M`, `N-` (turns start at 1) | all | Only these turns (`N-`: from N to the end) |
| `--grep TERM...` | one or more TERMs (see TERMs) | — | Only turns where any TERM occurs, and in them only the items around the hits (see below). Judged on the full text before any cutting, in the prompt, replies and thinking (`asm search`'s default kinds; thinking also without `--thinking`) and `other` text; in tool input and output only with `--tools`, as `asm search` searches them only when `--in` names them. `--grep` can be repeated; a TERM that starts with `-` is attached: `--grep=-rf` |
| `--regex` | — | off | The `--grep` TERMs are regular expressions, see TERMs (needs `--grep`, else exit 2) |
| `--context N` | number | `0` | Also N turns before and after each turn with a hit (needs `--grep`, else exit 2) |
| `--thinking` | — | off | Include the agent's thinking. With `--grep`, a thought with a hit is shown without it |
| `--tools` | — | off | Include each tool call with its input and output instead of the one-line summary |

`--turns` and `--grep` together keep the turns that satisfy both: a turn in the range that has a
hit or is within `--context` of a turn with a hit (that turn may be outside the range).
`--outline` with either lists only the turns they keep. A `--turns` number beyond the last turn
is an error (exit 1, `turn 30 is beyond the last turn (21)`); `0`, `3-2` or anything but `N`,
`N-M`, `N-` is an invalid argument (exit 2). A regular expression TERM that is not valid is
matched as literal text and stderr says so, as in `search`. With `--grep` but not `--tools`, turns
in range left out because their only hits are in tool calls are noted on stderr:
`note: 2 turns have hits only in tool calls; add --tools to read them` (exit 0).

Full export (no reading option):

```
<transcript session_id="3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875">

<user>
为什么录制停了，healthz 报错
</user>

<turn-summary>
Called Bash 3 times, Read 2 times.
</turn-summary>
<agent>
健康检查超时是因为……
</agent>

</transcript>
```

Reading options (`--turns`, `--grep`, `--thinking`, `--tools`) change the export so that every
hit `asm search` reports can be found in its turn (a `tool-input` or `tool-output` hit with
`--tools`): each turn shows the items `asm search` searches (see Items) with the text it
searches. So, unlike the full export:

- The opening tag carries the session's number of turns. With `--grep` it adds `matched="N"`,
  the turns kept for a hit of their own, and with `--context` also `context="N"`, the turns kept
  only for being near one: `<transcript session_id="…" turns="21" matched="1" context="2">`.
- Each `<user>` carries its turn number and local time (`ts` is left out when the record has
  none): `<user turn="5" ts="2026-11-13 08:01">`. Its text is the prompt as recorded, with the
  tags Claude Code wraps around it (`<command-name>`, `<system-reminder>`, …), which the full
  export and `--outline` clean away; an image is an `[Image omitted]` line, a document a
  `[Document omitted]` line.
- Every reply the agent wrote is an `<agent>` element in file order, one per JSONL record,
  commentary between tool calls included. When the agent answered but its last words were not a
  final reply (a tool call came after them, or there were none), the turn ends with
  `<agent status="missing">` as in the full export; a turn the agent never answered (a local
  command) has nothing after `<user>`.
- `other` text (compact summaries, task notifications, interruption markers) is an `<other>`
  element where it comes.
- `--thinking` adds a `<thinking>` element per record that has thinking text; blocks with no text
  left are skipped.
- `--tools` adds a `<tool name="Bash">` element per call, holding `<input>` (as in the
  `tool-input` kind) and, once the result came, `<output>` (`<output status="error">` when the
  tool failed); it drops the `<turn-summary>`. A result whose call is not in the same turn is a
  `<tool>` of its own with only `<output>` (`name="?"` when the call is not found at all).
  Without `--tools`, the `<turn-summary>` comes right after `<user>`.
- A record Claude Code wrote twice (same uuid) or a subagent's record inside the main transcript
  is shown like any other, because `asm search` counts it; the full export and the app leave it
  out. None were found in real transcripts (2026-11-16), but where they occur, a turn's tool
  counts can be higher than in the full export.
- An `<input>`, `<output>` or `<other>` body longer than 2,000 characters is cut. Without a
  `--grep` hit inside it, it keeps the first 2,000 characters and ends with a line
  `…[cut N chars]`. With hits inside, it keeps the first 500 characters and, around each hit,
  300 characters before it and 700 from its start; windows that touch or overlap merge (also
  with the first 500), at most 4,000 characters are kept in all, and each gap is a line
  `…[cut N chars]`. A hit whose window would go past 4,000 gets none, nor do the hits after it;
  the last gap counts them: `…[cut 13288 chars, 3 more hits]`, so read them with a narrower
  TERM. Characters are counted as Unicode characters, not bytes. `<user>`, `<agent>` and
  `<thinking>` are never cut. So a hit `asm search` found deep in a long tool output is read
  with `asm transcript ID --turns N --tools --grep` and the same TERMs.
- With `--grep`, a turn kept shows its prompt, each item with a hit, and the one item before and
  after each of those; the prompt counts as the item before the first. Each run of other items
  is one line `…[skipped 14 items, 9120 chars; --turns 6 without --grep shows them]`: the items
  left out and the characters their text shows without `--grep` (bodies cut to 2,000). An item is
  one `<agent>`, `<thinking>`, `<other>` or `<tool>` element; tool calls are items only with
  `--tools`, and thinking without a hit only with `--thinking`. The `<turn-summary>` and
  `<agent status="missing">` are always shown. A turn kept as context has no hit, so it shows its
  prompt and one skipped line. `--turns` without `--grep` shows whole turns.
- A blank line follows `</user>` and the last element of each turn; the elements inside a turn
  follow each other without one.
- Sections outside the selection are omitted. Claude text before the first prompt is omitted.

```
<transcript session_id="3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875" turns="21">

<user turn="6" ts="2026-11-13 08:06">
那网关为什么连不上？
</user>

<thinking>
The health check runs before round 12…
</thinking>
<agent>
先看一下健康检查的日志。
</agent>
<tool name="Bash">
<input>
# Show the last health checks
$ tail -n 50 logs/health.log
</input>
<output>
2026-11-13 08:05:58 healthz_error: URLError(timed out)
…[cut 5210 chars]
</output>
</tool>
<agent>
第 12 轮开始前健康检查连不上摄像头网关……
</agent>

</transcript>
```

The same turn with `--turns 6 --tools --grep healthz`, which hits the tool output only:

```
<transcript session_id="3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875" turns="21" matched="1">

<user turn="6" ts="2026-11-13 08:06">
那网关为什么连不上？
</user>

<agent>
先看一下健康检查的日志。
</agent>
<tool name="Bash">
<input>
# Show the last health checks
$ tail -n 50 logs/health.log
</input>
<output>
2026-11-13 08:05:58 healthz_error: URLError(timed out)
…[cut 5210 chars]
</output>
</tool>
<agent>
第 12 轮开始前健康检查连不上摄像头网关……
</agent>

</transcript>
```

Its thinking (no hit, no `--thinking`) is no item. In a turn with 40 tool calls and a hit in the
20th, the output is that call, the item before and after it, and a skipped line on each side.

`--outline`:

```
3c7e91a2-58d4-4b6f-a0e3-9f12c4d6b875 · 21 turns · 2026-11-13 07:40 to 2026-11-14 17:09
   1  2026-11-13 07:40  帮我看看录制服务的日志
   2  2026-11-13 07:52  继续
   5  2026-11-13 08:01  为什么录制停了，healthz 报错
```

The first line names the session, its number of turns (`, 2 matched` added with `--grep`: the
turns with a hit; `, 3 as context` too with `--context`), and its first prompt's and last
record's local times. Then one line per turn kept:
the turn number (right-aligned in 4 columns), the local time (`?` when unknown), and the first
non-empty line of the prompt cleaned of injected tags (`/model default` rather than the
`<command-name>` tags; `[Image omitted]` or `[Document omitted]` for an image or document alone), at most 120 characters, `…` when
cut.

`transcript` reads the record file directly and never touches the index. A transcript with
malformed lines prints `warning: skipped N malformed/incomplete JSONL records in PATH` on stderr
and exports the rest.

Exit codes: 0; 1 when nothing or several sessions match INPUT, the file cannot be read, FILE
exists, or a turn is out of range; 2 for invalid arguments.

## Commands for people and parity checks

These keep the output of `claude_session_search.py` (`list`, `search-old`, `session-old`) or
their own historical format. They print colors in a terminal; their output is not meant to be
parsed and has no `--json`.

### asm git

Link commits to the agent session that made them, through hooks in Git's configuration
(Git 2.54 or later). When Claude Code, Codex, agy or pi runs `git commit`, the hooks

1. add two trailers to the commit message:

   ```
   Agent-Session: claude 8c90a9b8-75b5-4f1c-9110-dd11a2347dd1
   Agent-Session-Via: asm (https://github.com/reorx/agent-session-manager), read with `asm transcript --provider claude 8c90a9b8-75b5-4f1c-9110-dd11a2347dd1`
   ```

2. save the session's text, as `asm transcript ID` prints it, under `transcripts/<provider>/`
   beside the index, so it can still be read after the agent deletes its own record.

To list a repository's commits with their sessions:
`git log --format='%h %(trailers:key=Agent-Session,valueonly,separator=%x2C) %s'`.

- The session comes from `CLAUDE_CODE_SESSION_ID`, `CODEX_THREAD_ID`, `ANTIGRAVITY_CONVERSATION_ID`
  or `PI_SESSION_ID`. With several set (an agent started by another one inherits its variables),
  the agent nearest among the parent processes is the one. With none set, a commit made by a
  person, the hooks do nothing.
- Amending from another session adds that session's trailers after the first ones. Commits
  replayed by a rebase or cherry-pick keep the trailers they have and get no new ones.
- A commit with no message yet (one written in an editor) gets no trailers.
- The hooks never stop a commit: a failure is at most a line on stderr, and a missing `asm` is ignored.
- A commit usually comes before the session's last reply. The saved text is brought up to date
  when `asm transcript ID` reads it and by later commits, from any session, while the agent's
  record exists.
- pi sessions get trailers (`pi --session ID` opens one), but asm cannot read them, so no text
  is saved.

The subcommands below manage the hooks. `asm git` alone is an invalid argument (exit 2).

### asm git install

Turn the hooks on for every repository of this user: writes `hook.asm-trailer` and
`hook.asm-archive` to the global Git configuration, running the `asm` this command was run with.
Run it again after moving `asm`. Repository hooks, including `core.hooksPath` ones, still run.
Exits 1 when Git is older than 2.54. No options.

### asm git uninstall

Remove both hooks from the global Git configuration. Repository settings, commits and saved texts
stay. No options.

### asm git disable

Turn the hooks off in one repository and its linked worktrees (its local Git configuration).

| Option | Values | Default | Meaning |
|---|---|---|---|
| `REPO` | directory | current directory | A directory in the repository |

### asm git enable

Undo `asm git disable`: the repository follows the global configuration again.

| Option | Values | Default | Meaning |
|---|---|---|---|
| `REPO` | directory | current directory | A directory in the repository |

### asm git status

Print whether the hooks are installed, whether they are on in the repository, and where the texts
are saved:

```
installed:  yes
repository: on (/Users/me/Code/alpha)
saved:      42 transcripts in /Users/me/Library/Application Support/dev.reorx.AgentSessionManager/transcripts
```

`repository` is `on`, `off`, or `none` outside a repository.

| Option | Values | Default | Meaning |
|---|---|---|---|
| `REPO` | directory | current directory | A directory in the repository |

### asm git hook

What the installed hooks run; not meant to be run by hand.

| Option | Values | Default | Meaning |
|---|---|---|---|
| `EVENT` | `prepare-commit-msg`, `post-commit` | required | The Git hook event |
| `ARGS` | — | — | The arguments Git passes to that hook |

### asm search-old

Search message text, one match per line, grouped by transcript; the reference script's search.

```
asm search-old QUERY [-d DAYS] [-p PROJECT] [-r ROLE]... [-l LABEL]... [--case-sensitive] [-C N] [-n N] [--index] [--no-scan]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `QUERY` | regular expression | required | Literal text when it does not compile |
| `-d, --days DAYS` | number | `7` | Only transcripts modified in the last DAYS days; `0` for all |
| `-p, --project PROJECT` | text | all | Only projects whose directory name contains it (case-insensitive) |
| `-r, --role ROLE` | `user`, `assistant`, `tool`; repeatable | all | Message roles to search |
| `-l, --label LABEL` | `thinking`, `tool_use:NAME`, `tool_result`; repeatable | all | Only pieces whose label contains it |
| `--case-sensitive` | — | off | Match case |
| `-C, --context N` | number | `80` | Characters of context on each side of a match |
| `-n, --limit N` | number | `200` | Stop after N matches (N sessions with `--index`) |
| `--index` | — | off | Full-text search over the index (user and assistant text only) instead of scanning |
| `--no-scan` | — | off | With `--index`, do not refresh the index first |

Output: per transcript, `PROJECT FILE  (updated …, N matches)`, then each match as
`MM-DD HH:MM [role/label] text`, tool calls on several lines; last line
`N matches in M sessions scanned`. Exit codes: 0; 1 on an error; 2 for invalid arguments.

### asm session-old

Show the sessions whose ID starts with ID, as the reference script's `-s` does; or, with
`--conversation`, a debugging summary of the turn cards the app would build.

```
asm session-old ID [-n N] [--no-scan]
asm session-old ID --conversation [--match PATTERN]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `ID` | session ID prefix | required | — |
| `-n, --limit N` | number | `200` | At most N sessions |
| `--no-scan` | — | off | Do not refresh the index first |
| `--conversation` | — | off | Read turn cards straight from the transcript: one `TURN N` / `AUTO …` / `COMPACT` line each, then a `total turns=…` line |
| `--match PATTERN` | regular expression | — | With `--conversation`, count hits per card |

Exit codes: 0; 1 when no session matches; 2 for invalid arguments.

### asm list

List the sessions of a project, newest first; the reference script's `-L`.

```
asm list [PATH] [--favorites] [-d DAYS] [-n N] [--full] [--no-scan]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `PATH` | project directory, or text in project directory names | current directory | Several projects can match text |
| `--favorites` | — | off | Only favorites |
| `-d, --days DAYS` | number | all | Only sessions active in the last DAYS days |
| `-n, --limit N` | number | `200` | At most N sessions in all |
| `--full` | — | off | Print first prompts in full instead of one line |
| `--no-scan` | — | off | Do not refresh the index first |

Output: per project, `KEY (N sessions, M with transcript)`, then per session
`STARTED  ID  N prompts, SIZE, updated …` and its first prompt. Exit codes: 0; 1 when no project
matches; 2 for invalid arguments.

### asm prices

```
asm prices [--update] [--json]
```

| Option | Meaning |
|---|---|
| `--update` | Download the three public pi.dev catalogs. Only failed providers use models.dev to fill gaps. Save prices next to the index and recalculate affected sessions. If both sources fail, keep existing prices and report the error (exit 1). |
| `--json` | Print a JSON array with provider, recorded model name, source, fetched date, rates in USD per million tokens and rejection reason. Unknown prices are null. |

Lists the models used locally. Only `prices --update` contacts the catalogs.
Stored pi.dev prices take precedence over models.dev. Unsupported tiers, invalid
rates and extreme deviations fall back to built-in prices when available.
A Claude model known only to the catalog has a standard price. Fast calls stay
unpriced. In `asm cost`, a `*` marks the priced subtotal for a mix of the two.
`--as` accepts targets with catalog prices under the same provider rules as built-in targets.

### asm cost

What sessions cost (priced from token usage, subagents included) and how full their context got,
most expensive first.

```
asm cost [ID] [--provider claude|codex|agy] [-p PROJECT] [--since DATE] [--until DATE]
         [--sort cost|context] [-n N] [--model M] [--as MODEL | --compare | --windows]
         [--json] [--no-scan]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `ID` | original ID or unique prefix | all | Report one session |
| `--provider` | `claude`, `codex`, `agy` | all three | Filter sessions before ID resolution, filtering and totals |
| `-p, --project PROJECT` | directory or text | all | Claude uses `asm list`'s PATH matching, Codex and agy use `asm search`'s |
| `--since DATE`, `--until DATE` | `YYYY-MM-DD` | open | Sessions last updated on or after / on or before these local dates |
| `--sort` | `cost`, `context` | `cost` | Order |
| `-n, --limit N` | number | `30` | Rows shown (totals cover every session) |
| `--model M` | e.g. `opus-5-5`, `gemini-4-neon` | all | Only sessions whose main model (the one that cost the most) is M; for agy an effort suffix such as `-high` is ignored on both sides |
| `--as MODEL` | e.g. `fable-5-2`, `gemini-3.8-flash` | — | Also price each session with MODEL as its main model; other models keep their price |
| `--compare` | — | off | Compare with the cost Claude Code recorded itself (`cost-state`) |
| `--windows` | — | off | Compare catalog and built-in context windows and list sessions whose context share changes |
| `--json` | — | off | Structured estimates or recorded-cost comparison |
| `--no-scan` | — | off | Do not refresh the index first |

For example, `asm cost --provider codex`, `asm cost 019a --provider codex --as gpt-6.2-astra --json`
and `asm cost --compare`. Amounts are API-equivalent estimates in USD. Claude's CC amount
comes from `cost-state`. Codex coverage counts complete, partial and unknown responses.
A Codex client token total without per-response usage makes actual and hypothetical estimates
partial even when all counted responses can be fully priced. The client total contributes
neither dollars nor a response to coverage counts. An unavailable amount is `—` (JSON null).
Text marks positive partial estimates with `*` and displays amounts under one cent as
`<$0.01*`. The footnote appears when a displayed amount carries this marker. A Codex row
with an unavailable estimate says `no priceable calls`. A complete zero estimate displays
`$0.00`. JSON amounts keep their precision.
A selected Codex child can be inspected by ID. Overview totals count attributed
calls on their owner only, even if a filter excludes the owner.

Each agy call (a `PLANNER_RESPONSE` with usage, including subagent calls attributed
to the owner) uses its base model's Google or Anthropic price. The same price applies
to all dates. An unknown price never counts as $0. A call is priced whole or not at all, so
agy coverage counts `complete` (priced) and `unknown` (unpriced) calls, and `partial` is always 0.
The amount is the priced calls' subtotal, marked `*` when some calls are unpriced and `—` when
none is priced (`no priceable calls`). Each agy row names its unpriced models with their call
counts (`unknown model` for a call that names none). The main model of an agy session is the base
model with the largest known cost, more calls breaking a tie; without any usage, its first
recorded model's base name.

Repricing switches only the main model and applies the target's pricing rules. Codex calls
can use either catalog; Claude calls support Claude targets. A recognized OpenAI target
leaves hypothetical Claude amounts unavailable. agy calls can be repriced as a Claude model or a
Gemini model with a price (an effort suffix comes off),
each switched call at the target's own long-prompt tier; a Gemini target is accepted when agy is
in scope (the index contains agy sessions or `--provider agy`) and leaves hypothetical Claude and
Codex amounts unavailable, as an OpenAI target leaves agy's. An agy session without a priced call
has no main model to switch: its calls stay unknown on both sides. `--windows` compares Claude catalogs only
and reports how many Codex rows were skipped (and agy rows, when agy is in scope). Codex context use in the regular report is based
on its recorded/effective window, agy's on its model's window. `--compare` in source-aware mode compares only rows with an
estimate and a positive client-recorded amount, with missing estimates and records counted
separately. agy records no cost of its own, so its sessions count as missing records. An explicit client-recorded zero has its own count and is excluded from the
comparison pairs. Default Claude-only text preserves the legacy comparison and formatting.

JSON estimate output has `meta` (command, query, provider, total, shown, target_model),
`totals` (estimated_usd, as_estimated_usd, codex_coverage, as_codex_coverage,
partial, as_partial, sessions_without_estimate, as_sessions_without_estimate) and `results`. Each result has
`session_id`, `provider`, `title`, `project`, `project_path`, `model`, `context_ratio`,
`updated_at`, `estimated_usd`, `client_recorded_usd`, `codex_coverage`,
`as_estimated_usd`, `as_codex_coverage`, `partial`, `as_partial` and
`included_in_totals`. The partial flags mark incomplete pricing coverage in a row or in any
included row for totals. A coverage object is
`{estimated_usd, complete, partial, unknown}`. Fields for unavailable amounts or inapplicable
coverage are null. When agy is in scope, agy rows also have `agy_coverage`, `as_agy_coverage`
(null without `--as`) and `unpriced_models`, an array of `{model, calls}` (`model` null for calls
without one), and `totals` also has `agy_coverage`, `as_agy_coverage` and `agy_unpriced_models`
over the included agy rows; an agy row without calls has null coverage. Text adds `· calls N
priced / M unpriced` to an agy row (`· no calls` without any), `· unpriced: MODEL (N calls), …`
when some are, `· no priceable calls` when none is priced, an `agy calls: N priced / M unpriced`
part to the totals line (and to the `as MODEL:` line) and a last `agy not priced: MODEL (N calls),
…` line, before the `* Partial estimate` footnote. With agy in scope, `--windows` starts with `M
agy sessions skipped (window comparison is available for Claude)`, written `N Codex sessions and M
agy sessions skipped (…)` when Codex is in scope too (the index has Codex sessions and no
`--provider` other than codex was given).
An agy row's own calls and those of the subagent conversations whose usage it owns count once: on
that row. A subagent's row (one whose usage counts under another) lists its own calls but has
`included_in_totals` false, outside `asm cost ID`.
Comparison JSON has `meta`, `comparison` (matched, missing_recorded, zero_recorded,
missing_estimate, estimated_usd, recorded_usd over the matched rows), and `results` for
the largest differences. Lookup errors use the same JSON contract as `session`.

`--as`, `--compare` and `--windows` exclude each other. `--windows` and `--json` also exclude
each other. Exit codes are 0 on success, 1 on lookup/price/runtime errors, and 2 on invalid options.

### asm report

Build one ISO week's report across Claude Code, Codex and Antigravity CLI as a single HTML file
(opening it needs no network) or as JSON.

```
asm report [--week YYYY-Www | --date YYYY-MM-DD] [--json] [--out PATH] [--open]
           [--redact] [--hide-cost] [--template PATH] [--no-scan]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `--week YYYY-Www` | ISO week | the week of the current usage day | The week to report, e.g. `2026-W49` |
| `--date YYYY-MM-DD` | date | — | Report the ISO week that holds this calendar date. Excludes `--week` |
| `--json` | — | off | Print the report's data as one JSON object instead of writing HTML; with `--out` write it to that file. Excludes `--open` and `--template` |
| `--out PATH` | file | `reports/weekly-YYYY-Www.html` beside the index; `weekly-YYYY-Www-redacted.html` with `--redact` | Where to write the HTML (or JSON); parent directories are created, an existing file is replaced. A redacted report's default name keeps it from replacing the one with names; `--hide-cost` alone does not change the name |
| `--open` | — | off | Open the written HTML in the default browser |
| `--redact` | — | off | Replace project names with `Project A`, `Project B`, … in order of weekly cost, session titles with `会话 N` and session IDs with `session-N` (short IDs are empty), so no name, path, prompt text or session ID is in the output |
| `--hide-cost` | — | off | Remove every dollar amount (JSON money fields are `null`); tokens, shares and the leverage stay |
| `--template PATH` | file | built-in | Render with this HTML template instead of the built-in one. It needs the data marker `<!--__ASM_REPORT_DATA__-->` once; the font marker `/*__ASM_FONT_FACES__*/` is optional |
| `--no-scan` | — | off | Do not refresh the index first and write no database: report what the index and ledgers hold now. One that does not exist is not created; it is listed in `meta.missing` |

The week runs from Monday 04:00 to the next Monday 04:00, local time (the Usage view's day).
A week that has not started (its Monday 04:00 is still ahead) is refused. A week in progress covers what happened until now; it is compared with the previous week over
the same elapsed time. Usage comes from the three usage ledgers next to the index, session
titles, projects, tool and line counts and Claude's cache rebuilds from the index; both are
opened read-only. The refresh before it (skipped by `--no-scan`) is the same scan every
command runs, so cache rebuilds and titles are current. Unlike the commands for agents, the
report counts the current session too. A missing ledger or a missing column counts as nothing;
a week without any call is a valid, empty report.

Without `--json`, prints the path of the written file and one summary line:

```
/Users/me/Library/Application Support/dev.reorx.AgentSessionManager/reports/weekly-2026-W49.html
2026-W49 · $4,508.12 · 11.68B tokens · 71,648 calls · 602 sessions
```

Amounts follow the Usage view. In the JSON a money field that is `null` while `hide_cost` is
`false` is unknown: no call it covers could be priced. A field named in its object's
`partial_amounts` array leaves some calls out (unpriced, or priced in part), so it is a lower
bound (the net `keep_warm.saved_usd` is only incomplete), written with `*` (`<$0.01*` when it rounds to `0.0`). A share of an unknown cost is `null`,
and `overview.wow_cost_pct` is `null` when either side is partial or unknown. A week without calls
costs a known `0.0`.

With `--hide-cost` the summary line has no amount. The JSON is `schema_version: 1`; its types
are `crates/core/src/report/types.rs`.

Exit codes: 0; 1 when the report cannot be built or written, or the template has no data
marker; 2 on invalid options, an invalid week or date, or a week that has not started.

### asm stats

Print index statistics (path, sessions, history-only sessions, messages, projects, files, size)
without refreshing it. `messages` counts the records with prompt, reply or other text, injected
text included; thinking and images pasted without text are not counted.

```
asm stats [--provider claude|codex|agy]
```

| Option | Meaning |
|---|---|
| `--provider` | Report only this source; the index's file size still covers every source |

Source-aware output gives session, history-only, missing-record, message, project and file
counts by source. The missing-record count covers indexed rows without a Claude transcript,
without Codex history or without an agy conversation log, and without an applicable favorite
copy (for agy this includes the history-only rows and the conversations agy deleted). The Codex
file count is indexed rollout files, agy's indexed conversation logs. A `codex:` line appears when
the index contains Codex sessions or `--provider codex` is given, an `agy:` line when it contains
agy sessions or `--provider agy` is given; without `--provider`, the totals above them cover the
sources that have a line. Stats describe the index as of the last refresh. No JSON option.

Exit codes: 0; 1 when the index cannot be opened.

### asm index

Bring the index up to date, or rebuild it from scratch, and report what was scanned.

```
asm index [--rebuild]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `--rebuild` | — | off | Drop everything and index all files again (Codex threads it cannot read this time stay as they were, unless the Codex home changed) |

Output: one line of Claude scan counts and timings, one line of combined index totals and,
when Codex or agy rows are present, a line of counts per source (as `asm stats` gives them: the
`codex:` line when Codex rows are present, the `agy:` line when agy rows are). The command
refreshes every configured root. When this refresh could not read agy's records in full, the
`agy:` line ends with what happened, and the line appears even before any agy row: `· not fully
read (its database or the agy ledger is locked); agy rows kept as they were`, `· not fully read
(read from transcript logs only: WHY); rows kept, new conversations added from brain/`
(`conversation_summaries.db` missing or unreadable while agy's folder still has some of its
records: a conversation folder under `brain/`, `history.jsonl`, a file under `conversations/` or
`annotations/`), or `· not fully read (its folder cannot be read: WHY); agy rows kept as they
were`. The reason in parentheses is the one the app's status bar gives after `Antigravity records
not fully read`. A folder that holds none of those records (an empty one, or one with only an
empty `brain/`, `presence/` or `cache/`) counts as no folder: without agy rows the output is the
same as without an agy root; with agy rows, the line ends with `· its folder is missing; agy rows
kept as they were`, or `· its folder holds no agy records; agy rows kept as they were` when the
folder is there. No provider filter
or JSON option. Fails (exit 1) when the
app or another `asm` holds the write lock (on an index no scan has gone through yet, it first waits up to 60
seconds for the process building it, unless `--rebuild` is given; see "The index and the write
lock"), or when the Claude directory, Codex home or agy data directory differs from the one the index was built from
(run `asm index --rebuild`). A change confined to the favorites root triggers an automatic rebuild.

### asm favorite

Keep a Claude transcript copy, a self-contained Codex history snapshot or an agy conversation
package (its log and the media the log names) in the favorites directory.

```
asm favorite ID [--provider claude|codex|agy]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `ID` | session ID prefix matching one session | required | — |
| `--provider` | `claude`, `codex`, `agy` | all three | Resolve the ID in one source |

Prints `Favorited ID` with a source label in source-aware mode. For example,
`asm favorite 019a --provider codex` or `asm favorite a100 --provider agy`. IDs resolve as in
`session` (an exact or prefix match in several sources is ambiguous and lists the candidates).
An agy conversation without a log (history only, deleted by agy, or never logged) cannot be
favorited. Exit codes are 0 on success, 1 for missing or ambiguous
IDs and unavailable conversation content, and 2 for invalid arguments. No JSON option.

### asm unfavorite

Move a session's favorite copy to the trash and unmark it.

```
asm unfavorite ID [--provider claude|codex|agy] [--yes]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `ID` | session ID prefix matching one session | required | — |
| `--provider` | `claude`, `codex`, `agy` | all three | Resolve the ID in one source |
| `--yes` | — | off | Go ahead even when the copy is the last one left (the original is gone) |

Prints `Unfavorited ID` with a source label in source-aware mode. An agy package is the last
copy when agy no longer has the log it was saved from (`transcript_full.jsonl`; a
`transcript.jsonl` alone is no copy of it) or the package cannot be read. Exit codes are 0 on success,
1 if lookup or removal fails or the last copy needs `--yes`, and 2 for invalid arguments.
No JSON option.

### asm favorites-dir

Print the favorites directory, or move it.

```
asm favorites-dir [PATH | --reset]
```

| Option | Values | Default | Meaning |
|---|---|---|---|
| `PATH` | directory | — | Move the favorites there |
| `--reset` | — | off | Move them back to the default, next to the index |

Prints the directory, and after a move `(moved N, skipped M)`. Exit codes: 0; 1 when
`ASM_FAVORITES_DIR` controls the directory or the move fails; 2 when PATH and `--reset` are both
given. The `claude/`, `codex/` and `agy/` namespaces move together. Duplicate Claude IDs are
skipped within Claude. An existing Codex snapshot or agy package is skipped when it validates as
a duplicate for that thread or conversation. A conflicting Codex or agy destination or a failed
move or configuration update fails the migration and rolls back completed moves. Counts cover
all three sources. No provider filter or JSON option.
