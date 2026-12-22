# Agent Session Manager

A macOS desktop app (Rust + [GPUI](https://gpui.rs/) via [gpui-kit](https://gpui-kit.com)) that lists every local Claude Code, Codex and Antigravity CLI session in one fast, filterable, sortable, searchable table with a detail pane, plus token usage and cost.

It reads the data those tools keep on your Mac (`~/.claude`, `~/.codex`, `~/.gemini/antigravity-cli`) and keeps its own index; it never changes that data.

## Install

Requires macOS 14 or later on Apple Silicon.

```sh
brew install --cask reorx/tap/agent-session-manager
```

If Homebrew says it cannot load the cask, run `brew trust --tap reorx/tap` first. Or download `AgentSessionManager-<version>.dmg` from [Releases](https://github.com/reorx/agent-session-manager/releases) and drag the app into Applications.

The app checks for updates once a day and asks before installing; you can also choose **Agent Session Manager → Check for Updates…**. Its index, view state and favorites live in `~/Library/Application Support/dev.reorx.AgentSessionManager/`.

## Model prices

The app automatically downloads public pricing for Anthropic, OpenAI and Google from pi.dev. If a provider request fails, the app checks models.dev for missing prices. It checks after a scan finds a new unpriced model and every 24 hours. Requests identify the app and version. Your model names, usage and sessions stay on your Mac.

The **Cost** tab shows the source and download date when an estimate uses catalog prices. A price change updates past sessions too. Offline, the app keeps using saved prices and falls back to built-in rates.

To turn off automatic downloads, set `"price_updates": false` in `~/Library/Application Support/dev.reorx.AgentSessionManager/config.json` (create it with `{"price_updates": false}` if needed), or launch with `ASM_NO_PRICE_UPDATE=1`. You can still choose **Agent Session Manager → Update Model Prices** or run `asm prices --update`. Other CLI commands use local prices only.

## Cache expiry reminders

Closing the window keeps the app in the menu bar, where it watches the Claude Code sessions running on this Mac. When an idle session with at least 50k tokens of context is 10 minutes away from losing its 1-hour prompt cache, you get a notification and the menu bar shows `⏳N` next to today's cost, so you can get back before the next message has to rebuild the whole cache.

- The menu bar menu lists every warm cache under **Warm Caches**, with its time left and context size.
- Click a notification, its **Go to Session** button or a menu row to return to the session. If it runs in [herdr](https://herdr.dev), the app switches to its pane and brings your terminal forward; otherwise it opens the session table with the session selected.
- macOS asks for notification permission the first time. If you decline, the menu shows **Notifications Off…**, which opens System Settings.
- Reminders only work while the app is running, and only for Claude Code sessions on this Mac (not Codex, agy or remote machines). Sessions on a 5-minute cache are listed but not counted or notified.

## Weekly report

A one-week recap across Claude Code, Codex and agy (cost, projects, models, standout sessions, cache health, working rhythm), made from local data into a single HTML file that opens in your browser without a network.

- In the Usage view, **Weekly Report** makes this week so far, last week or the week before. **Redact Names** replaces project names and session titles for sharing.
- The menu bar menu has **Open Weekly Report** (this week), which leaves the window where it is. While a report is being made, the menu bar item reads `Report…`.
- On Friday from 17:30, if there were any calls this week, a notification offers the week's report once. Turn it off with **Friday Weekly Report Reminder** in the menu bar menu.
- Reports are saved as `reports/weekly-YYYY-Www.html` in the app's data directory, redacted ones as `weekly-YYYY-Www-redacted.html` beside them. To hide amounts, use `asm report --hide-cost` (below).

## `asm` CLI and agent skill

`asm` finds, reads and checks usage for local Claude Code, Codex and Antigravity CLI (`agy`)
sessions. Build the CLI from a checkout of this repository (see Requirements):

```sh
make install-cli    # release build, copied to ~/.local/bin/asm; run it again after pulling updates
```

```sh
asm search '连不上|无法连接|offline' 'healthz|健康检查' -d 30   # sessions that contain every TERM; | separates ways of saying one
asm search 'ECONNRESET' --in tool-output -d 7                  # also search tool calls and their output
asm session 3c7e91a2 --provider claude  # session details and resume command
asm projects -d 30                      # projects active in the last 30 days
asm transcript 3c7e91a2 --outline       # one line per turn
asm transcript 3c7e91a2 --turns 4 --grep healthz   # only the parts of turn 4 around the hits
asm cache                               # last 7 days: Claude rebuilds, Codex and agy read drops
asm cache -d 1 --sort cost              # the most expensive sessions by calls in the last day
asm cache 019a --provider codex --calls # one Codex session's read drops and calls
asm cache 7e6e --provider agy --calls   # one agy conversation's read drops and calls
asm prices                              # rates, sources and missing prices for models in use
asm prices --update                     # refresh the catalogs and recalculate affected sessions
asm cost 019a --provider codex --json   # API estimate and pricing coverage
asm cost --provider agy                 # agy estimates, naming the models without a public price
asm stats --provider agy                # indexed agy sessions and missing records
asm report --open                       # this week's report across all sources, as one HTML file
asm report --week 2026-W49 --redact --hide-cost   # a past week, safe to share
asm git install                         # from now on, commits made by agents name their session
```

- `asm report` writes `reports/weekly-YYYY-Www.html` (with `--redact`, `weekly-YYYY-Www-redacted.html`) beside the index: usage, projects, models,
  standout sessions, cache health and your working rhythm for one ISO week, in a single file that
  opens without a network. `--redact` replaces project names, session titles and IDs, `--hide-cost`
  removes every amount, `--json` prints the data instead.
- `asm git install` (Git 2.54 or later) adds hooks to your global Git configuration. A commit made by Claude Code,
  Codex, agy or pi then gets an `Agent-Session` trailer with the session's ID and the command that
  reads it, and the session's text is saved in `transcripts/` beside the index, so
  `asm transcript ID` still works after the agent deletes its own record (pi sessions get the trailer
  only). Your own commits are left alone. `asm git disable` turns it off in one repository,
  `asm git uninstall` everywhere.
- The first command builds the CLI's own index (`index-cli-multi.sqlite` in the app's data directory,
  under a minute). The app and CLI share favorites.
- `search`, `session`, `projects`, `transcript`, `cache`, `cost`, `stats` and the favorite commands
  query all three sources by default. Use `--provider claude`, `--provider codex` or
  `--provider agy` to filter results or resolve an ambiguous ID. `search`, `session`, `projects`,
  `cache` and `cost` take `--json`.
- The session you run `asm` from (`CLAUDE_CODE_SESSION_ID`, `CODEX_THREAD_ID` or
  `ANTIGRAVITY_CONVERSATION_ID`) is left out of `search`, `projects` and the `cache` overview
  unless you add `--include-self`.
- `list`, `search-old` and `session-old` query Claude Code only. `ASM_CLAUDE_DIR`, `ASM_CODEX_DIR`,
  `ASM_AGY_DIR` (or `--agy-dir`; default `~/.gemini/antigravity-cli`) and `ASM_DB` override the
  sources and index. `asm --help` also lists the index and favorites commands, and
  [`skills/asm/references/cli.md`](skills/asm/references/cli.md) describes every option.

Claude Code, Codex and agy sessions started in this repository can discover the
[`asm` skill](skills/asm/SKILL.md) (`.claude/skills/asm` and `.agents/skills/asm` link to it).
Ask “where did we fix the flaky ECONNRESET?” to find the conversation across all sources, read
the relevant turns and get a resume command when available. Ask “看看最近 7 天缓存命中得好不好”
for each source's hit rate, Claude rebuild costs and Codex and agy cache read drops.

## Transcript Reader

Export a local Claude Code session as compact text (`.txt`) with XML-style delimiters for another agent:

```sh
make asm ARGS="transcript 3c7e91a2 -o session.txt"
# Or use the installed CLI (make install-cli):
asm transcript 3c7e91a2 -o session.txt
asm transcript /path/to/transcript.jsonl > session.txt
```

Accepts full session IDs, unique prefixes, or JSONL paths. `--claude-dir` / `ASM_CLAUDE_DIR`
override the data directory (otherwise `CLAUDE_CONFIG_DIR`, then `~/.claude`). No SQLite
index, network access, or model is needed. `-o` refuses to overwrite existing files.

The export preserves cleaned user prompts and final assistant Markdown inside
`<user>` / `<agent>` delimiters, with plain-text `<turn-summary>` entries immediately
before the corresponding answer. Thinking, tool arguments/results, injected context,
compact summaries and intermediate commentary are omitted. Images/documents become short
placeholders. Missing final answers are marked; malformed records produce a stderr warning.
Explicitly completed answers are kept even when an automatic continuation follows.
For older records without stop reasons, the last text-only API message before the next
human prompt, turn-end marker or EOF is used. Consecutive blocks with the same message ID
are kept together. This is deterministic filtering, not an AI-generated summary or a token cap.

The document has a `<transcript session_id="…">` root. Each opening and closing tag is
on its own line, with the body or summary between them. Summaries contain a sentence
such as `Called Bash 2 times, Read 1 time.`, with tools sorted by name and no nested
elements. No tool calls means no summary element.
An agent turn without a final answer has `status="missing"`. These tags separate content
for agents to read; the export is not a strict XML document. Bodies and summaries are raw
text, with no CDATA wrapper or entity escaping: Markdown, literal tags, `&` and `]]>`
remain as written. The session ID attribute is escaped to preserve its quoted boundary.
Unreadable controls are replaced with U+FFFD. Output is UTF-8; use `.txt` (the CLI does not enforce an extension).
This replaces the previous Markdown export; there is no legacy format switch.

IDs resolve main transcripts; pass a `subagents/*.jsonl` path to export a subagent.
History-only sessions cannot be exported. Records stay in file order (no conversation-tree
branch selection). The reusable `transcript::read_transcript` API lives in the core crate;
a GUI export action can call it on a background thread.

## Requirements

- macOS on Apple Silicon, Xcode 26 with the Metal Toolchain component
- [mise](https://mise.jdx.dev/) for the Rust toolchain (pinned in `mise.toml`)

`make setup` installs both: it runs `mise install`, then downloads the Metal Toolchain if `metal` is missing.

## Development

All common commands are in the `Makefile`. `make` or `make help` lists them.

| Command | What it does |
|---|---|
| `make dev` (or `make dv`) | Build and launch the app: the usual dev loop |
| `make dev-autoplay` | Same, but scroll / select / sort automatically after launch (`ASM_SPIKE_AUTOPLAY=1`) |
| `make run` / `make run-autoplay` | Launch the existing binary without rebuilding |
| `make build` / `make release-bin` | Debug build of the workspace / release build of the app binary |
| `make release VERSION=x.y.z` | Publish a version: tag, CI build, Release, Homebrew, install on this Mac (`NOTES=notes.md`, `DRY_RUN=1` to only check; see `kb/docs/release.md`) |
| `make check` / `make clippy` / `make test` / `make fmt` | The usual cargo tasks across the workspace |
| `make asm ARGS="list -d 7"` | Run the `asm` CLI (release build) |
| `make test-release` / `make test-dev` | Behaviour tests for the release scripts / the dev-data scripts |
| `make install-cli` | Copy a release `asm` to `~/.local/bin/asm` (`PREFIX=…` to change); a copy, so run it again after updating |
| `make parity` | Diff `asm` against `~/Code/scripts/claude_session_search.py` on the real `~/.claude` |
| `make screenshot` | Wake the screen, launch the app and save three window screenshots to `tmp/<date>-screenshots/` (override with `SHOT_DIR=…`) |
| `make screenshot-search` | Run the scripted search session (`ASM_SEARCH_AUTOPLAY=1`) and save seven screenshots; types and clicks nothing |
| `make screenshot-detail` | Tour the Conversation tab (`ASM_DETAIL_AUTOPLAY=1`: turn cards, steps, a search hit in a tool output, special cards, the biggest session, a history-only session, a code block, `]` twice, Metadata) and save up to twelve screenshots; types and clicks nothing |
| `make dev-bundle` | Wrap the debug binary in `tmp/dev-bundle/Agent Session Manager Dev.app` (own bundle id, ad-hoc signed, dev data directory); notifications only work from a bundle, so launch it with `open` |
| `make bin` | Print the debug binary path |
| `make clean` | Remove only this project's artifacts |

Notes:

- Development builds (`make dev`, `make asm`, the screenshot commands) use their own data directory, `~/Library/Application Support/dev.reorx.AgentSessionManager.dev/`, so the installed app's index, usage ledgers and state are left alone. The first use copies the usage ledgers from the installed app's directory as a starting point. Set `ASM_DB` to use another index.
- Build output does not go to `./target`. The global `~/.cargo/config.toml` points every project at `~/Library/Caches/cargo-target`; `make bin` shows the exact path.
- First build takes about 1.5 minutes (GPUI + Metal shaders); incremental builds take a couple of seconds.
- `make screenshot` needs `wake-screen` on `PATH` (the display must be awake, otherwise captures are black).
- `run` kills any running instance first, so `make dev` always shows the build you just made.

## Layout

```text
crates/core   agent-session-core    parsing, SQLite index, FTS5 / regex search, `asm` CLI; no GPUI dependency
crates/app    agent-session-manager gpui-kit UI
scripts/      screenshot.sh, screenshot-clicks.sh, screenshot-search.sh, screenshot-detail.sh, winid.swift (window id lookup), compare-with-python.sh (parity check)
skills/asm    the asm skill for Claude Code (linked from .claude/skills/asm)
kb/           docs, plans, notes
```
