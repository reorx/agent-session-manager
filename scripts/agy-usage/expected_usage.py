# /// script
# requires-python = ">=3.14"
# ///
"""Independent reference for agy usage ingestion (plan 2026-11-24-agy-integration, P3 usage-cache.md).

Lists every model call of every Antigravity CLI (agy) conversation ASM gives a row, the owner each
call counts to, what each row, model group and hourly bucket should hold, the 4:00 usage days and
the cache read drops. Written from the plan and agy's raw files only; shares no code with
crates/core/src/agy/ or index/agy_*.rs, so a difference between the two means one of them is
wrong. Reads an agy root without writing it (the state database through a read-only connection:
immutable when it has no write-ahead log, else mode=ro), and, to compare, ASM's agy ledger or
index the same way (r4: SQLite 3.51 will not open a WAL database without its -shm with mode=ro).
Writes only under --out, which is required: point it at the git-ignored tmp/.
Run from the repo root.

Tests (behavior contracts; -B keeps __pycache__ out of scripts/):
  uv run --no-project --python 3.14 python -B scripts/agy-usage/test_expected_usage.py

List an agy root (a frozen copy, never ~/.gemini/antigravity-cli while agy runs):
  uv run --no-project --python 3.14 python -B scripts/agy-usage/expected_usage.py \
    --agy-dir <root> --out tmp/<date>-<task>/agy-usage-ref [--tz Asia/Shanghai]

Compare with what ASM recorded. Build the index first with ASM_AGY_DIR=<root>, ASM_DB=<scratch
index> (the agy ledger is usage-ledger-agy.sqlite beside it) and ASM_FAVORITES_DIR=<an empty
scratch dir> (this script reads no favorite snapshots; ASM_CLAUDE_DIR / ASM_CODEX_DIR may be empty
dirs too), then give either or both:
  ... expected_usage.py --agy-dir <root> --out <dir> --tz <zone> \
    --ledger <dir of ASM_DB>/usage-ledger-agy.sqlite --index <ASM_DB> [--prices model-prices.json]
  Exit 0: every check compared and found no difference; 1: a difference, or a check that could
  not run (its note says why). --agy-dir must be the path ASM_AGY_DIR named (symlinks resolved),
  since the ledger keeps conversations by that root. Checks:
    ledger.responses           a call: ts, model, input, cache_read, output, turn (if it keeps one)
    ledger.owners              a conversation's owner (one not listed owns itself)
    ledger.usage_hourly        (owner, UTC hour, model, sub): responses, input, cache_read, output
    ledger.days                usage_hourly summed by the 4:00 day (--tz) of each hour's start,
                               against the calls' own days: calls, input, cache_read, output
    index.agy_calls            a call: ts, model, input, cache_read, output, turn
    index.rows                 which agy rows (sessions with an agy: id) there are
    index.sessions             a row's tokens_in, tokens_cache_read, tokens_out, tokens_cache_write
                               (0: agy logs no cache writes), calls (its session_model_usage
                               responses), context_tokens, context_peak, context_model, usage_owner
    index.session_model_usage  a row's (model) group summed over fast and long_prompt: responses,
                               input, cache_read, output
    index.sessions.cost_usd    (r2, for agy-p3-price) a row's estimate, equal when less than
                               $1e-9 apart; NULL only when none of its calls has an amount
    index.sessions.unpriced_models  the raw names of a row's calls whose model has no price ('' for
                               a call without one), as a set (the JSON array's order is not compared)
    index.session_model_usage.cost_usd  a row's (model) group estimate summed over fast and
                               long_prompt, within $1e-9 (groups both sides have)
  -> comparison.tsv (check, conversation, key, field, expected, actual): key is the step_index of
     a call, the model of a group, `hour model sub` of a bucket, the day of a day; field is a
     column, or missing (here, not there) / extra (there, not here). comparison.md: compared and
     differences per check, and the notes. Not compared: long_prompt (its threshold is pricing's),
     the Ctx ratio (output only, rows.tsv, for checking the UI), and the calls of a conversation
     whose log agy has deleted (this script reads logs only: after a deletion only its owner and
     row can be compared, the calls ASM kept show as extra). Expected differences: calls
     the ledger kept after agy cleaned their log are extra; with a zone whose offset is not whole
     hours the day of the hour across 04:00 can differ in ledger.days; an index that prices no agy
     call (35b9fa3 and before) differs in the three estimate checks on every row with a priced call.

Outputs (tab separated, a header line, blank = unknown; sorted by the first columns):
  calls.tsv          conversation step_index turn created_at ts_ms day model model_base input
                     cache_read output total_input owner sub cost_usd price
  conversations.tsv  conversation listed row parent parent_from nesting_depth subagent owner
                     relation log calls input cache_read output total_input unknown_tokens models
                     model_bases last_step last_model last_total_input peak_total_input
                     comparable drops repeated changed unkeyed bad_lines without_usage
  models.tsv         conversation model model_base calls input cache_read output total_input
  owners.tsv         owner conversations calls input cache_read output total_input
                     unknown_tokens models model_bases
  rows.tsv           conversation owner usage_owner calls input cache_read output total_input
                     context_tokens context_peak context_model models cost_usd cost_status
                     priced_calls partial_calls unpriced_calls unpriced_models context_window
                     ctx_ratio
  row_models.tsv     conversation model model_base calls input cache_read output total_input
                     cost_usd unpriced_calls
  hourly.tsv         owner hour start model sub calls input cache_read output total_input
  days.tsv           day calls input cache_read output total_input conversations owners models
                     cost_usd unpriced_calls
  day_models.tsv     day model model_base calls input cache_read output total_input cost_usd
                     unpriced_calls
  drops.tsv          conversation turn prev_step step prev_model model prev_cache_read
                     cache_read dropped reason
  summary.json       the counts of all the above (and of the comparison when there is one);
                     cost: the estimate of all row calls, calls priced / partial / unpriced, the
                     unpriced models, rows by cost_status, and per raw model its base, calls,
                     cost_usd, partial and unpriced calls and window
  cost_usd is exact USD (blank: no amount, never $0 for what could not be priced); price is
  priced / partial / unpriced; cost_status all / partial / none ('' for a row without calls);
  unpriced_models is `name=calls` as models are; ctx_ratio has six decimals.
  conversations.tsv lists every conversation found, with its own calls; row = 0 marks one ASM
  gives no row, whose calls are in no other table. models.tsv and conversations.tsv hold a
  conversation's own calls, owners.tsv each owner's (once per call), rows.tsv / row_models.tsv
  what the ASM row shows (its own calls and those of the conversations it owns; context from its
  own calls). model in rows, groups and buckets is the raw name, `` when unknown; models /
  model_bases are `name=calls` joined by `,` (most calls first), with `(unknown)` for calls
  without a model. hourly.tsv's hour is ts_ms // 3,600,000 (UTC) as in Codex's usage_hourly.

Rules (usage-cache.md and sessions.md, independently restated):
- A conversation is found when agy's state database (conversation_summaries) lists it, its
  brain/<id>/.system_generated/logs/ has a log, history.jsonl names it (conversationId, not a
  slash_command), or (with --ledger) ASM's agy ledger has seen it under this root. Its log is
  transcript_full.jsonl, else transcript.jsonl. Only lines ending in a newline are read; a line
  that is not a JSON object is a bad line.
- It has an ASM row (sessions.md) when the state database lists it, history.jsonl names it, or the
  ledger has seen it under this root; a log alone makes a row only when the state database is
  missing or unreadable (summary.json's state says degraded). Only rows' calls count, and only
  rows are known to the owner walk below (Codex: "once ASM knows that parent").
- A call is a PLANNER_RESPONSE record. Its key is (conversation, step_index); a record without a
  whole-number step_index is unkeyed and left out. A step_index seen again is the same call and
  its last record counts (an upsert); `changed` counts repeats that differ in time, model or tokens.
  A keyed record with none of the three token counts (each missing or not a count, past 2**40
  included) is no call and changes none (decision 30, as Codex enters usage records only):
  without_usage counts it, and a step seen again that way keeps the call it had.
- input_tokens is the uncached input, cache_read_tokens the cache read, output_tokens the output;
  total input = input + cache_read. A field that is missing or not a whole number from 0 to 2**40
  is unknown (past 2**40 it is not clamped: Codex's codex/usage.rs::count): blank in calls.tsv,
  adds 0 to sums, and the call counts in unknown_tokens. ASM's columns are NOT NULL, so a
  comparison expects 0 there; a call without a time is not compared on ts.
- model is the record's non-empty string `model`, else unknown (a null model keeps its tokens);
  model_base strips one effort suffix (-low -medium -high -xhigh -max) with something before it.
- created_at is RFC 3339 (offset required) in unix ms; the usage day is the local date when the
  local time is 04:00 or later, else the day before (--tz, default this Mac's zone; blank day when
  the time is unknown). A call without a time is in no hourly bucket.
- turn is the number of USER_INPUT records before the call in the log, blank before the first.
- A conversation's parent is, in order: its parent_conversation_id column, conversation_parents,
  raw_summary field 17.5; for one the state database does not list, the parent the ledger's
  owners table recorded. Its owner: walk up the parents while the next parent has a row and is not
  yet passed; where the walk stops is the owner (Codex's rule, decision 25). relation: root (no
  parent), child, orphan (parent has no row: owns itself), on_loop (the parents lead back to it),
  into_loop (they run into a loop it is not on), no_row. Every call counts to exactly one owner;
  sub = 1 when that owner is another conversation.
- A row holds its own calls and those of every conversation it owns (a subagent's row: its own;
  usage_owner its owner, blank when it is its own). context_tokens / context_peak are the last /
  largest input + cache_read of its own calls in step_index order (an unknown part adds 0),
  context_model the last one's model.
- Cache read drops: in step_index order, adjacent calls of a row that is not a subagent (no parent
  and nesting_depth 0) with both cache reads known are compared; a drop is prev cache_read >=
  cache_read + 10,000. reason is model_switch when both models are known and their base names
  differ, else unknown (agy logs no cache writes, TTL or server reason).
- Estimates (r2: pricing.md of agy-p3-research, kb/refs/claude-api-pricing.md, decisions 24 and
  26; written out in PRICES with their sources): a call is priced by its base model's Standard
  rates, input x uncached + cache read x read + output x output per million, exact (Decimal). No
  date picks a price: Carbon / Argon and 3.8 Flash cost their raised prices. Gemini has no
  long-prompt tier; Claude Haiku 5.5 over 100,000 tokens of input + cache read takes its long
  rates for the whole call. A model not in PRICES (GPT-OSS 120B, orchestrator, hydrogen-sonar /
  tiered, no model) is unpriced: no amount. A priced call with an unknown count is partial, priced
  on what is known (Codex's rule), and no amount when that adds up to 0 or its tier is unknown.
  A row's estimate is of the calls it holds; a group's or day's of its calls; an amount is blank
  when none of the calls has one.
- Ctx (usage-cache.md §2): context_tokens over the window of context_model's base (WINDOWS: Neon
  512,000 and 3.8 Flash 256,000 as agy records them in conversations/*.db gen_metadata field
  1.9.10.4, decisions 24 and 29; the public windows of the others; a model with a window may have no
  price and the other way round); blank when the window is unknown.
"""

import argparse
import csv
import json
import operator
import os
import re
import sqlite3
import sys
from collections import Counter, defaultdict
from dataclasses import dataclass, field
from datetime import date, datetime, time, timedelta, timezone
from decimal import Decimal
from pathlib import Path
from zoneinfo import ZoneInfo

# USD per million tokens, Standard (Global) tier: uncached input, cache read, output. agy logs no
# cache writes, so there are no write rates. Sources are pricing.md §2's (agy-p3-research, checked
# 2026-11-26; G1 the Gemini API price page, C1 Claude's, also kb/refs/claude-api-pricing.md).
# Decision 26: Carbon / Argon at their price from 2026-12-01 and 3.8 Flash at its price from
# 2027-01-01, for every call whatever its date. Keyed by base model (base_model below).
PRICES = {
    'gemini-4-neon': ('3.00', '0.15', '15.00'),  # G1
    'gemini-4-hydrogen': ('1.50', '0.075', '7.50'),  # G1
    'gemini-4-carbon': ('4.00', '0.20', '20.00'),  # G1, from 2026-12-01
    'gemini-4-argon': ('4.00', '0.20', '20.00'),  # G1, from 2026-12-01
    'gemini-3.8-flash': ('1.50', '0.15', '7.50'),  # G1, from 2027-01-01
    'gemini-3.5-flash-lite': ('0.30', '0.03', '2.50'),  # G1
    **dict.fromkeys(('claude-fable-5-2', 'claude-mythos-5-2'), ('8', '0.2', '40')),
    **dict.fromkeys(('claude-fable-5-1', 'claude-mythos-5-1'), ('10', '0.25', '50')),
    **dict.fromkeys(('claude-fable-5', 'claude-mythos-5'), ('10', '1', '50')),
    **dict.fromkeys(
        ('claude-opus-5', 'claude-opus-4-8', 'claude-opus-4-7', 'claude-opus-4-6', 'claude-opus-4-5'),
        ('5', '0.5', '25'),
    ),
    **dict.fromkeys(('claude-opus-4-1', 'claude-opus-4'), ('15', '1.5', '75')),
    **dict.fromkeys(('claude-sonnet-4-6', 'claude-sonnet-4-5', 'claude-sonnet-4'), ('3', '0.3', '15')),
    'claude-sonnet-5': ('2', '0.2', '10'),
    'claude-haiku-4-5': ('1', '0.1', '5'),
    'claude-3-5-haiku': ('0.8', '0.08', '4'),
    'claude-opus-5-5': ('4', '0.20', '20'),  # C1
    'claude-sonnet-5-5': ('2', '0.10', '10'),  # C1
    'claude-haiku-5-5': ('0.10', '0.01', '0.50'),  # C1, a prompt of up to 100,000 tokens
}
# C1 "Long context pricing": a Haiku 5.5 call whose prompt (input + cache read) is over 100,000
# tokens pays these for all of it. Gemini has no long-prompt tier (G1); Opus / Sonnet 5.5 keep their
# price over the whole 1M window (C1).
LONG_PROMPT = {'claude-haiku-5-5': (100_000, ('0.50', '0.05', '2.50'))}
# Not priced (pricing.md §1, decision 24): GPT-OSS 120B, gemini-pro-orchestrator*,
# gemini-4-hydrogen-sonar, gemini-4-hydrogen-tiered-*, a call without a model, any other name.
# Context windows in tokens, apart from the prices: a model can have one and not the other.
WINDOWS = {
    'gemini-4-neon': 512_000,  # decision 24: A1's "Up to 512K", the number agy itself records
    'gemini-4-hydrogen': 1_048_576,  # G2
    'gemini-4-carbon': 1_048_576,  # G2
    'gemini-4-argon': 1_048_576,  # G2
    'gemini-3.8-flash': 256_000,  # decision 29: agy's gen_metadata field 1.9.10.4 (all 29 records), not G2's 1,048,576
    'claude-opus-5-5': 1_000_000,  # C1 / C2: 1M
    'claude-sonnet-5-5': 1_000_000,  # C1 / C2: 1M
    'gpt-oss-120b': 131_072,  # O1, V3
}
MILLION = Decimal(1_000_000)
TOLERANCE = 1e-9  # USD: an index amount (REAL) this close to the exact sum is the same amount

EFFORTS = ('-low', '-medium', '-high', '-xhigh', '-max')
DROP_AT = 10_000
MAX_COUNT = 1 << 40  # codex/usage.rs::count: a token count past it is not one
MAX_STEP = 2**63 - 1
HOUR_MS = 3_600_000
EPOCH = datetime(1970, 1, 1, tzinfo=timezone.utc)
DAY_STARTS = time(4)
LOG_NAMES = ('transcript_full.jsonl', 'transcript.jsonl')
RFC3339 = re.compile(r'(\d{4}-\d{2}-\d{2}[Tt]\d{2}:\d{2}:\d{2})(?:\.(\d+))?([Zz]|[+-]\d{2}:\d{2})')
UNKNOWN = '(unknown)'


class Missing(Exception):
    """A database lacks a table or a key column, or is not there."""


def count(value, limit=MAX_COUNT):
    """A whole number from 0 up to limit, else unknown (bools are not numbers here)."""
    if isinstance(value, bool) or not isinstance(value, int):
        return None
    return value if 0 <= value <= limit else None


def name(value):
    return value if isinstance(value, str) and value else None


def base_model(model, source='agy'):
    """The model without its effort suffix (claude-opus-5-5-high -> claude-opus-5-5). Only agy's
    names end in one (decision 24); another source's name is its own base (Codex has …-max models).
    This script reads agy alone."""
    if model is None or source != 'agy':
        return model
    for suffix in EFFORTS:
        if model.endswith(suffix) and len(model) > len(suffix):
            return model[: -len(suffix)]
    return model


def ts_ms(value):
    """An RFC 3339 time in unix milliseconds, else None."""
    m = RFC3339.fullmatch(value) if isinstance(value, str) else None
    if m is None:
        return None
    clock, fraction, offset = m.groups()
    text = clock.upper() + ('.' + fraction[:6] if fraction else '') + offset.upper()
    try:
        moment = datetime.fromisoformat(text)
    except ValueError:
        return None
    return (moment - EPOCH) // timedelta(milliseconds=1)


def usage_day(ms, tz):
    """The usage day of an instant: it starts at 04:00 local time."""
    if ms is None:
        return None
    local = (EPOCH + timedelta(milliseconds=ms)).astimezone(tz)
    return local.date() if local.time() >= DAY_STARTS else local.date() - timedelta(days=1)


def day_start_ms(day: date, tz):
    return (datetime.combine(day, DAY_STARTS, tzinfo=tz) - EPOCH) // timedelta(milliseconds=1)


def hour_start(hour):
    return (EPOCH + timedelta(milliseconds=hour * HOUR_MS)).strftime('%Y-%m-%dT%H:%M:%SZ')


def reject_constant(token):
    raise ValueError(f'{token} is not JSON')


def complete_lines(data: bytes):
    """The lines that end in a newline; a last line still being written is left out."""
    end = data.rfind(b'\n')
    return [] if end < 0 else data[: end + 1].split(b'\n')[:-1]


@dataclass
class Call:
    conversation: str
    step: int
    turn: int | None
    created_at: str | None
    ms: int | None
    model: str | None
    input: int | None
    cache_read: int | None
    output: int | None

    @property
    def total_input(self):
        return None if self.input is None or self.cache_read is None else self.input + self.cache_read

    @property
    def unknown(self):
        return None in (self.input, self.cache_read, self.output)

    def facts(self):
        return (self.ms, self.model, self.input, self.cache_read, self.output)

    def stored(self):
        """What ASM's NOT NULL columns should hold for it: an unknown count is 0."""
        return {
            'ts': self.ms,
            'model': self.model,
            'input': self.input or 0,
            'cache_read': self.cache_read or 0,
            'output': self.output or 0,
            'turn': self.turn,
        }


@dataclass
class Log:
    conversation: str
    path: Path
    kind: str
    calls: dict = field(default_factory=dict)
    repeated: int = 0
    changed: int = 0
    unkeyed: int = 0
    bad_lines: int = 0
    without_usage: int = 0

    def ordered(self):
        return [self.calls[step] for step in sorted(self.calls)]


def read_log(path: Path, conversation: str) -> Log:
    log = Log(conversation, path, path.name.removesuffix('.jsonl'))
    turn = 0
    for raw in complete_lines(path.read_bytes()):
        if not raw.strip():
            continue
        try:
            rec = json.loads(raw, parse_constant=reject_constant)
        except ValueError:
            log.bad_lines += 1
            continue
        if not isinstance(rec, dict):
            log.bad_lines += 1
            continue
        if rec.get('type') == 'USER_INPUT':
            turn += 1
        elif rec.get('type') == 'PLANNER_RESPONSE':
            step = count(rec.get('step_index'), MAX_STEP)
            if step is None:
                log.unkeyed += 1
                continue
            tokens = [count(rec.get(k)) for k in ('input_tokens', 'cache_read_tokens', 'output_tokens')]
            if tokens == [None, None, None]:  # decision 30: no usage, no call (and no change to one)
                log.without_usage += 1
                continue
            created = rec.get('created_at') if isinstance(rec.get('created_at'), str) else None
            call = Call(conversation, step, turn or None, created, ts_ms(created), name(rec.get('model')), *tokens)
            old = log.calls.get(step)
            if old is not None:
                log.repeated += 1
                log.changed += old.facts() != call.facts()
            log.calls[step] = call
    return log


def varint(data: bytes, i: int):
    shift = value = 0
    while True:
        if i >= len(data) or shift > 63:
            raise ValueError('bad varint')
        b = data[i]
        i += 1
        value |= (b & 0x7F) << shift
        if b < 0x80:
            return value, i
        shift += 7


def proto_fields(data: bytes):
    """(number, wire type, value) of a protobuf message's top-level fields; raises on bad bytes."""
    i = 0
    while i < len(data):
        key, i = varint(data, i)
        number, wire = key >> 3, key & 7
        if wire == 0:
            value, i = varint(data, i)
        elif wire == 2:
            size, i = varint(data, i)
            value, i = data[i : i + size], i + size
        elif wire in (1, 5):
            width = 8 if wire == 1 else 4
            value, i = data[i : i + width], i + width
        else:
            raise ValueError(f'wire type {wire}')
        if i > len(data):
            raise ValueError('truncated')
        yield number, wire, value


def raw_summary_parent(blob):
    """raw_summary's field 17.5, the parent id agy keeps in its own summary; None when unreadable."""
    if not isinstance(blob, bytes):
        return None
    found = None
    try:
        for number, wire, value in proto_fields(blob):
            if number == 17 and wire == 2:
                for inner, inner_wire, text in proto_fields(value):
                    if inner == 5 and inner_wire == 2:
                        found = text.decode()
    except ValueError:  # UnicodeDecodeError too
        return None
    return found or None


@dataclass
class Facts:
    """What agy's state database (or, for one it does not list, ASM's ledger) says of a conversation."""

    listed: bool = False
    parent: str | None = None
    parent_from: str = ''
    nesting_depth: int = 0


@dataclass
class Seen:
    """What ASM's agy ledger remembers: the conversations it has seen under this root, the parents
    its owners table recorded, and the other roots it has conversations of."""

    ids: set = field(default_factory=set)
    parents: dict = field(default_factory=dict)
    other_roots: list = field(default_factory=list)


def open_read_only(path: Path):
    """A connection that cannot write: immutable when there is no write-ahead log to read."""
    wal = path.with_name(path.name + '-wal')
    mode = 'mode=ro' if wal.exists() and wal.stat().st_size > 0 else 'mode=ro&immutable=1'
    return sqlite3.connect(f'{path.resolve().as_uri()}?{mode}', uri=True)


def columns(db, table):
    return {row[1] for row in db.execute(f'PRAGMA table_info("{table}")')}


def read_state(root: Path) -> dict:
    """Facts of the conversations agy's state database lists; raises Missing or sqlite3's error."""
    path = root / 'conversation_summaries.db'
    if not path.is_file():
        raise Missing(f'{path.name} does not exist')
    db = open_read_only(path)
    try:
        have = columns(db, 'conversation_summaries')
        if 'conversation_id' not in have:
            raise Missing(f'{path.name} has no conversation_summaries.conversation_id')
        picked = ', '.join(
            c if c in have else 'NULL' for c in ('parent_conversation_id', 'nesting_depth', 'raw_summary')
        )
        rows = db.execute(f'SELECT conversation_id, {picked} FROM conversation_summaries').fetchall()
        table = {}
        if {'conversation_id', 'parent_id'} <= columns(db, 'conversation_parents'):
            table = {c: p for c, p in db.execute('SELECT conversation_id, parent_id FROM conversation_parents')}
    finally:
        db.close()
    facts = {}
    for cid, column, depth, raw in rows:
        if not name(cid):
            continue
        f = Facts(listed=True, nesting_depth=count(depth, MAX_STEP) or 0)
        for source, parent in (
            ('column', name(column)),
            ('parents_table', name(table.get(cid))),
            ('raw_summary', raw_summary_parent(raw)),
        ):
            if parent:
                f.parent, f.parent_from = parent, source
                break
        facts[cid] = f
    return facts


def history_ids(root: Path) -> set:
    path = root / 'history.jsonl'
    if not path.is_file():
        return set()
    ids = set()
    for raw in complete_lines(path.read_bytes()):
        try:
            row = json.loads(raw, parse_constant=reject_constant)
        except ValueError:
            continue
        if isinstance(row, dict) and row.get('type') != 'slash_command' and name(row.get('conversationId')):
            ids.add(row['conversationId'])
    return ids


def find_logs(root: Path) -> dict:
    brain = root / 'brain'
    logs = {}
    if not brain.is_dir():
        return logs
    for d in sorted(brain.iterdir()):
        if not d.is_dir():
            continue
        for log_name in LOG_NAMES:
            if (path := d / '.system_generated' / 'logs' / log_name).is_file():
                logs[d.name] = path
                break
    return logs


def tally(calls) -> dict:
    calls = list(calls)
    t = {
        'calls': len(calls),
        'input': sum(c.input or 0 for c in calls),
        'cache_read': sum(c.cache_read or 0 for c in calls),
        'output': sum(c.output or 0 for c in calls),
    }
    t['total_input'] = t['input'] + t['cache_read']
    t['unknown_tokens'] = sum(c.unknown for c in calls)
    return t


def model_counts(calls, base=False) -> Counter:
    return Counter(base_model(c.model) if base else c.model for c in calls)


def price_key(base):
    if base and base.startswith('claude-'):
        return re.sub(r'-[0-9]{8}$', '', base.removesuffix('[1m]'))
    return base


def catalog_rates(providers):
    accepted, long_rates = {}, {}
    for name in ('anthropic', 'google'):
        rows = {}
        for scope in ('pi', 'backup'):
            catalog = providers.get(name, {}).get(scope) or {}
            for model, row in sorted(catalog.get('models', {}).items()):
                if model.startswith('claude-') == (name == 'anthropic'):
                    rows.setdefault(price_key(model), row)
        for model, row in rows.items():
            tiers = row.get('tiers', [])
            if tiers and (name == 'google' or len(tiers) != 1 or tiers[0]['above'] != 100_000):
                continue
            bands = []
            for i, band in enumerate([row, *tiers]):
                values = [band.get(k) for k in ('input', 'cache_read', 'output')]
                if not all(type(n) in (Decimal, int, float) and 0 < n <= 10000 for n in values):
                    break
                rates = tuple(Decimal(str(n)) for n in values)
                old = LONG_PROMPT[model][1] if i and model in LONG_PROMPT else PRICES.get(model)
                if old and any(not Decimal(b) / 10 < n < Decimal(b) * 10 for n, b in zip(rates, old)):
                    break
                bands.append(rates)
            else:
                if tiers:
                    ratios = [a / b for a, b in zip(bands[1], bands[0])]
                    if any(abs(r / ratios[0] - 1) > Decimal('1e-9') for r in ratios):
                        continue
                    long_rates[model] = (100_000, bands[1])
                accepted[model] = bands[0]
    return accepted, long_rates


def price(call: Call):
    """(USD, status) of a call at its base model's rates: priced when every count is known;
    partial when one is not (its known parts, Codex's rule); unpriced (no amount) when the model
    has no price, its tier cannot be told, or what is known adds up to nothing. Never $0 for an
    unknown."""
    base = price_key(base_model(call.model))
    rates = PRICES.get(base)
    if rates is None:
        return None, 'unpriced'
    if base in LONG_PROMPT:
        if call.total_input is None:
            return None, 'unpriced'
        threshold, long_rates = LONG_PROMPT[base]
        if call.total_input > threshold:
            rates = long_rates
    counts = (call.input, call.cache_read, call.output)
    usd = sum((n * Decimal(r) for n, r in zip(counts, rates) if n is not None), Decimal(0)) / MILLION
    if not call.unknown:
        return usd, 'priced'
    return (usd, 'partial') if usd else (None, 'unpriced')


def window(model):
    """The context window of a model (by its base name), None when unknown."""
    return WINDOWS.get(base_model(model))


def costs(calls) -> dict:
    """The estimate of some calls: cost_usd (None when none of them has an amount), how many are
    priced / partial / unpriced, the raw names of those whose model has no price ('' for unknown),
    and cost_status: all (every call priced), none (no amount), partial, or '' without calls."""
    calls = list(calls)
    estimates = [price(c) for c in calls]
    amounts = [usd for usd, _ in estimates if usd is not None]
    statuses = Counter(status for _, status in estimates)
    if not calls:
        status = ''
    elif statuses['priced'] == len(calls):
        status = 'all'
    else:
        status = 'partial' if amounts else 'none'
    return {
        'cost_usd': sum(amounts, Decimal(0)) if amounts else None,
        'priced_calls': statuses['priced'],
        'partial_calls': statuses['partial'],
        'unpriced_calls': statuses['unpriced'],
        'unpriced_models': Counter(c.model or '' for c in calls if price_key(base_model(c.model)) not in PRICES),
        'cost_status': status,
    }


def money(usd):
    return None if usd is None else format(usd.normalize(), 'f')


@dataclass
class Drop:
    conversation: str
    turn: int | None
    prev_step: int
    step: int
    prev_model: str | None
    model: str | None
    prev_cache_read: int
    cache_read: int
    dropped: int
    reason: str


@dataclass
class Conversation:
    id: str
    facts: Facts
    log: Log | None
    row: bool = True
    owner: str = ''
    relation: str = 'root'

    def __post_init__(self):
        self.items = self.log.ordered() if self.log else []
        self.tally = tally(self.items)

    def ordered(self):
        return self.items

    calls = property(lambda self: self.tally['calls'])
    input = property(lambda self: self.tally['input'])
    cache_read = property(lambda self: self.tally['cache_read'])
    output = property(lambda self: self.tally['output'])
    total_input = property(lambda self: self.tally['total_input'])
    unknown_tokens = property(lambda self: self.tally['unknown_tokens'])
    parent = property(lambda self: self.facts.parent)
    parent_from = property(lambda self: self.facts.parent_from)

    @property
    def subagent(self):
        return self.facts.parent is not None or self.facts.nesting_depth > 0

    def models(self, base=False):
        return dict(model_counts(self.items, base))

    def pairs(self):
        if self.subagent:
            return []
        return [(a, b) for a, b in zip(self.items, self.items[1:]) if None not in (a.cache_read, b.cache_read)]

    def comparable(self):
        return len(self.pairs())

    def drops(self):
        out = []
        for a, b in self.pairs():
            if a.cache_read - b.cache_read < DROP_AT:
                continue
            switched = None not in (a.model, b.model) and base_model(a.model) != base_model(b.model)
            out.append(
                Drop(
                    self.id,
                    b.turn,
                    a.step,
                    b.step,
                    a.model,
                    b.model,
                    a.cache_read,
                    b.cache_read,
                    a.cache_read - b.cache_read,
                    'model_switch' if switched else 'unknown',
                )
            )
        return out


class Root(dict):
    """An agy root's conversations by id; state is how its state database read."""

    state = 'read'

    def rows(self):
        return {cid: c for cid, c in self.items() if c.row}


def walk(cid: str, parents: dict, known: set):
    """(owner, relation): up the parents while the next one is known and not yet passed."""
    own = parents.get(cid)
    if own is None:
        return cid, 'root'
    if own not in known:
        return cid, 'orphan'
    passed, current = {cid}, cid
    while (parent := parents.get(current)) in known:
        if parent in passed:
            return current, 'on_loop' if parent == cid else 'into_loop'
        passed.add(parent)
        current = parent
    return current, 'child'


def read_root(root: Path, seen: Seen | None = None) -> Root:
    seen = seen or Seen()
    convs = Root()
    try:
        facts = read_state(root)
    except (Missing, sqlite3.DatabaseError) as e:  # sessions.md: then the logs make the rows
        facts, convs.state = {}, f'degraded: {e}'
    logs = find_logs(root)
    history = history_ids(root)
    rows = set(facts) | history | seen.ids | (set(logs) if convs.state != 'read' else set())
    for cid in sorted(set(facts) | set(logs) | history | seen.ids):
        f = facts.get(cid, Facts())
        if not f.listed and (parent := name(seen.parents.get(cid))):
            f = Facts(parent=parent, parent_from='ledger')
        convs[cid] = Conversation(cid, f, read_log(logs[cid], cid) if cid in logs else None, row=cid in rows)
    parents = {cid: c.parent for cid, c in convs.items() if c.parent}
    for cid, c in convs.items():
        c.owner, c.relation = walk(cid, parents, rows) if c.row else ('', 'no_row')
    return convs


def held_calls(convs: Root) -> dict:
    """The calls each row's token columns sum: its own and those of every conversation it owns."""
    held = {cid: list(c.items) for cid, c in convs.rows().items()}
    for cid, c in convs.rows().items():
        if c.owner != cid:
            held[c.owner] += c.items
    return held


def context(calls):
    """(context_tokens, context_peak, context_model): the last and largest input + cache_read of
    the calls in step order, an unknown part adding 0, and the last one's model."""
    if not calls:
        return None, None, None
    sizes = [(c.input or 0) + (c.cache_read or 0) for c in calls]
    return sizes[-1], max(sizes), calls[-1].model


def expected_row(convs: Root, cid: str, held: list) -> dict:
    """What ASM's agy row should show: totals of the calls it holds, context of its own calls."""
    conv = convs[cid]
    t = tally(held)
    tokens, peak, model = context(conv.items)
    return {
        'tokens_in': t['input'],
        'tokens_cache_read': t['cache_read'],
        'tokens_out': t['output'],
        'tokens_cache_write': 0,
        'calls': t['calls'],
        'context_tokens': tokens,
        'context_peak': peak,
        'context_model': model,
        'usage_owner': conv.owner if conv.owner != cid else None,
    }


def expected_cost(convs: Root, cid: str, held: list) -> dict:
    """The estimate ASM's agy row should show (of the calls it holds) and its Ctx: its own last
    call's input + cache read over that call's model window (usage-cache.md §2), None when unknown."""
    c = costs(held)
    tokens, _, model = context(convs[cid].items)
    c['context_window'] = size = window(model) if tokens is not None else None
    c['ctx_ratio'] = tokens / size if size else None
    return c


def hourly(convs: Root) -> dict:
    """(owner, UTC hour, model or '', sub) -> the calls in that bucket (calls with a time only)."""
    buckets = defaultdict(list)
    for cid, conv in convs.rows().items():
        for c in conv.items:
            if c.ms is not None:
                buckets[(conv.owner, c.ms // HOUR_MS, c.model or '', int(conv.owner != cid))].append(c)
    return buckets


def blank(value):
    if value is None:
        return ''
    return int(value) if isinstance(value, bool) else value


def spread(counter: Counter) -> str:
    return ','.join(f'{m or UNKNOWN}={n}' for m, n in sorted(counter.items(), key=lambda kv: (-kv[1], kv[0] or '')))


def write_tsv(path: Path, header, rows):
    with path.open('w', newline='') as f:
        w = csv.writer(f, delimiter='\t', lineterminator='\n')
        w.writerow(header)
        w.writerows([blank(v) for v in row] for row in rows)


SUMS = ('calls', 'input', 'cache_read', 'output', 'total_input')
ROW_COSTS = ('cost_usd', 'cost_status', 'priced_calls', 'partial_calls', 'unpriced_calls', 'unpriced_models')
ROW_COSTS += ('context_window', 'ctx_ratio')
GROUP_COSTS = ('cost_usd', 'unpriced_calls')


def estimate_cells(call):
    usd, status = price(call)
    return [money(usd), status]


def group_cost_cells(group):
    k = costs(group)
    return [money(k['cost_usd']), k['unpriced_calls']]


def row_cost_cells(k):
    ratio = None if k['ctx_ratio'] is None else f'{k["ctx_ratio"]:.6f}'
    return [money(k['cost_usd']), k['cost_status'], k['priced_calls'], k['partial_calls'], k['unpriced_calls']] + [
        spread(k['unpriced_models']),
        k['context_window'],
        ratio,
    ]


def by_model(calls) -> dict:
    groups = defaultdict(list)
    for c in calls:
        groups[c.model or ''].append(c)
    return groups


def write_tables(convs: Root, tz, out: Path):
    rows = convs.rows()
    calls = [c for conv in rows.values() for c in conv.ordered()]
    owner_of = {cid: conv.owner for cid, conv in rows.items()}
    day_of = {(c.conversation, c.step): usage_day(c.ms, tz) for c in calls}
    day = lambda c: d.isoformat() if (d := day_of[(c.conversation, c.step)]) else ''  # noqa: E731
    write_tsv(
        out / 'calls.tsv',
        ('conversation', 'step_index', 'turn', 'created_at', 'ts_ms', 'day', 'model', 'model_base')
        + ('input', 'cache_read', 'output', 'total_input', 'owner', 'sub', 'cost_usd', 'price'),
        (
            [c.conversation, c.step, c.turn, c.created_at, c.ms, day(c), c.model, base_model(c.model)]
            + [c.input, c.cache_read, c.output, c.total_input, owner_of[c.conversation]]
            + [owner_of[c.conversation] != c.conversation, *estimate_cells(c)]
            for c in calls
        ),
    )
    lines = []
    for cid, conv in convs.items():
        items, log = conv.ordered(), conv.log
        last = items[-1] if items else None
        peak = max((c.total_input for c in items if c.total_input is not None), default=None)
        lines.append(
            [cid, conv.facts.listed, conv.row, conv.parent, conv.parent_from, conv.facts.nesting_depth]
            + [conv.subagent, conv.owner, conv.relation, log.kind if log else '']
            + [conv.tally[k] for k in (*SUMS, 'unknown_tokens')]
            + [spread(model_counts(items)), spread(model_counts(items, base=True))]
            + [last and last.step, last and last.model, last and last.total_input, peak]
            + [conv.comparable(), len(conv.drops())]
            + ([log.repeated, log.changed, log.unkeyed, log.bad_lines, log.without_usage] if log else [0] * 5)
        )
    write_tsv(
        out / 'conversations.tsv',
        ('conversation', 'listed', 'row', 'parent', 'parent_from', 'nesting_depth', 'subagent', 'owner', 'relation')
        + ('log', *SUMS, 'unknown_tokens', 'models', 'model_bases')
        + ('last_step', 'last_model', 'last_total_input', 'peak_total_input', 'comparable', 'drops')
        + ('repeated', 'changed', 'unkeyed', 'bad_lines', 'without_usage'),
        lines,
    )
    write_tsv(
        out / 'models.tsv',
        ('conversation', 'model', 'model_base', *SUMS),
        (
            [cid, model, base_model(model or None), *(tally(group)[k] for k in SUMS)]
            for cid, conv in sorted(rows.items())
            for model, group in sorted(by_model(conv.items).items())
        ),
    )
    by_owner = defaultdict(list)
    for c in calls:
        by_owner[owner_of[c.conversation]].append(c)
    members = Counter(owner_of.values())
    write_tsv(
        out / 'owners.tsv',
        ('owner', 'conversations', *SUMS, 'unknown_tokens', 'models', 'model_bases'),
        (
            [owner, members[owner], *(tally(by_owner[owner])[k] for k in (*SUMS, 'unknown_tokens'))]
            + [spread(model_counts(by_owner[owner])), spread(model_counts(by_owner[owner], base=True))]
            for owner in sorted(members)
        ),
    )
    held = held_calls(convs)
    row_costs = {cid: expected_cost(convs, cid, held[cid]) for cid in rows}
    write_tsv(
        out / 'rows.tsv',
        ('conversation', 'owner', 'usage_owner', *SUMS, 'context_tokens', 'context_peak', 'context_model', 'models')
        + ROW_COSTS,
        [
            [cid, conv.owner, r['usage_owner'], r['calls'], r['tokens_in'], r['tokens_cache_read'], r['tokens_out']]
            + [r['tokens_in'] + r['tokens_cache_read'], r['context_tokens'], r['context_peak'], r['context_model']]
            + [spread(model_counts(held[cid]))]
            + row_cost_cells(row_costs[cid])
            for cid, conv, r in ((cid, conv, expected_row(convs, cid, held[cid])) for cid, conv in sorted(rows.items()))
        ],
    )
    write_tsv(
        out / 'row_models.tsv',
        ('conversation', 'model', 'model_base', *SUMS, *GROUP_COSTS),
        (
            [cid, model, base_model(model or None), *(tally(group)[k] for k in SUMS), *group_cost_cells(group)]
            for cid in sorted(held)
            for model, group in sorted(by_model(held[cid]).items())
        ),
    )
    buckets = hourly(convs)
    write_tsv(
        out / 'hourly.tsv',
        ('owner', 'hour', 'start', 'model', 'sub', *SUMS),
        (
            [owner, hour, hour_start(hour), model, sub, *(tally(group)[k] for k in SUMS)]
            for (owner, hour, model, sub), group in sorted(buckets.items())
        ),
    )
    by_day = defaultdict(list)
    for c in calls:
        by_day[day(c)].append(c)
    write_tsv(
        out / 'days.tsv',
        ('day', *SUMS, 'conversations', 'owners', 'models', *GROUP_COSTS),
        (
            [d, *(tally(group)[k] for k in SUMS)]
            + [len({c.conversation for c in group}), len({owner_of[c.conversation] for c in group})]
            + [spread(model_counts(group)), *group_cost_cells(group)]
            for d, group in sorted(by_day.items())
        ),
    )
    by_day_model = defaultdict(list)
    for c in calls:
        by_day_model[(day(c), c.model or '')].append(c)
    write_tsv(
        out / 'day_models.tsv',
        ('day', 'model', 'model_base', *SUMS, *GROUP_COSTS),
        (
            [d, model, base_model(model or None), *(tally(group)[k] for k in SUMS), *group_cost_cells(group)]
            for (d, model), group in sorted(by_day_model.items())
        ),
    )
    drops = [d for conv in rows.values() for d in conv.drops()]
    write_tsv(
        out / 'drops.tsv',
        ('conversation', 'turn', 'prev_step', 'step', 'prev_model', 'model')
        + ('prev_cache_read', 'cache_read', 'dropped', 'reason'),
        (
            [d.conversation, d.turn, d.prev_step, d.step, d.prev_model, d.model]
            + [d.prev_cache_read, d.cache_read, d.dropped, d.reason]
            for d in drops
        ),
    )
    logs = [conv.log for conv in rows.values() if conv.log]
    relations = Counter(conv.relation for conv in convs.values())
    rowless = [conv for conv in convs.values() if not conv.row and conv.calls]
    total, statuses = costs(calls), Counter(k['cost_status'] for k in row_costs.values())
    named = defaultdict(list)
    for c in calls:
        named[c.model or ''].append(c)
    return {
        'state': convs.state,
        'conversations': len(convs),
        'rows': len(rows),
        'listed': sum(conv.facts.listed for conv in convs.values()),
        'with_log': sum(1 for conv in convs.values() if conv.log),
        'with_calls': sum(1 for conv in convs.values() if conv.calls),
        'unlisted_with_calls': sum(1 for conv in rows.values() if conv.calls and not conv.facts.listed),
        'rowless_with_calls': len(rowless),
        'rowless_calls': sum(conv.calls for conv in rowless),
        'calls': len(calls),
        'untimed_calls': sum(c.ms is None for c in calls),
        'tokens': {k: v for k, v in tally(calls).items() if k not in ('calls', 'unknown_tokens')},
        'unknown_tokens': sum(c.unknown for c in calls),
        **{
            k: sum(getattr(log, k) for log in logs)
            for k in ('repeated', 'changed', 'unkeyed', 'bad_lines', 'without_usage')
        },
        'models': {m or UNKNOWN: n for m, n in sorted(model_counts(calls).items(), key=lambda kv: kv[0] or '')},
        'model_bases': {
            m or UNKNOWN: n for m, n in sorted(model_counts(calls, base=True).items(), key=lambda kv: kv[0] or '')
        },
        'days': len(by_day),
        'hourly_buckets': len(buckets),
        'owners': {
            'owners': len(members),
            'roots': relations['root'],
            'children': relations['child'],
            'orphans': relations['orphan'],
            'on_loops': relations['on_loop'],
            'into_loops': relations['into_loop'],
            'subagents': sum(conv.subagent for conv in rows.values()),
        },
        'drops': {
            'comparable': sum(conv.comparable() for conv in rows.values()),
            'drops': len(drops),
            'model_switch': sum(d.reason == 'model_switch' for d in drops),
            'unknown': sum(d.reason == 'unknown' for d in drops),
        },
        'cost': {
            'cost_usd': money(total['cost_usd']),
            'calls': {k: total[f'{k}_calls'] for k in ('priced', 'partial', 'unpriced')},
            'unpriced_models': {m or UNKNOWN: n for m, n in sorted(total['unpriced_models'].items())},
            'rows': {'all': statuses['all'], 'partial': statuses['partial'], 'none': statuses['none']}
            | {'no_calls': statuses['']},
            'rows_with_ctx_ratio': sum(k['ctx_ratio'] is not None for k in row_costs.values()),
            'models': {
                m or UNKNOWN: {
                    'model_base': base_model(m or None),
                    'calls': len(group),
                    'cost_usd': money(k['cost_usd']),
                    'partial_calls': k['partial_calls'],
                    'unpriced_calls': k['unpriced_calls'],
                    'window': window(m or None),
                }
                for m, group in sorted(named.items())
                for k in [costs(group)]
            },
        },
    }


@dataclass
class Check:
    """One comparison: how many keys it looked at and each (conversation, key, field, expected,
    actual) that differs; note says why it could not run, or what it skipped."""

    name: str
    compared: int = 0
    diffs: list = field(default_factory=list)
    note: str = ''


def compare_keyed(check: Check, mine: dict, theirs: dict, fields, same=operator.eq) -> Check:
    """mine / theirs: (conversation, key) -> {field: value}; a field either side lacks is not compared."""
    keys = mine.keys() | theirs.keys()
    check.compared = len(keys)
    for k in sorted(keys, key=lambda k: tuple('' if v is None else v for v in k)):
        if k not in theirs:
            check.diffs.append((*k, 'missing', 'listed here', 'absent'))
        elif k not in mine:
            check.diffs.append((*k, 'extra', 'absent', 'present'))
        else:
            for f in fields:
                if f in mine[k] and f in theirs[k] and not same(mine[k][f], theirs[k][f]):
                    check.diffs.append((*k, f, mine[k][f], theirs[k][f]))
    return check


def same_amount(mine, theirs):
    """mine: an exact amount as text (None: no amount); theirs: the index's REAL. Equal when both
    have none, or they are less than TOLERANCE apart: an unpriced part stored as $0 differs."""
    if mine is None or theirs is None:
        return mine is None and theirs is None
    if isinstance(theirs, bool) or not isinstance(theirs, (int, float)):
        return False
    return abs(float(Decimal(mine)) - theirs) < TOLERANCE


def same_models(mine, theirs):
    """mine: the sorted raw names as a JSON array; theirs: the index's text. Compared as sets."""
    try:
        names = json.loads(theirs) if isinstance(theirs, str) else None
    except ValueError:
        return False
    if not isinstance(names, list) or not all(isinstance(n, str) for n in names):
        return False
    return sorted(set(names)) == json.loads(mine)


def compare_calls(check: Check, convs: Root, rows: dict, fields) -> Check:
    """rows: (conversation, step) -> {field: value} as the other side keeps the calls; a call
    without a time leaves ts out (ASM has to store some time)."""
    mine = {}
    for conv in convs.rows().values():
        for c in conv.ordered():
            want = c.stored()
            mine[(c.conversation, c.step)] = {f: want[f] for f in fields if not (f == 'ts' and want['ts'] is None)}
    theirs = {k: {f: (v or None) if f == 'model' else v for f, v in row.items()} for k, row in rows.items()}
    return compare_keyed(check, mine, theirs, fields)


def compare_owners(check: Check, convs: Root, owners: dict) -> Check:
    """owners: conversation -> owner as the other side keeps it; one it leaves out owns itself."""
    rows = convs.rows()
    for cid, conv in rows.items():
        if cid not in owners and not conv.calls:
            continue
        check.compared += 1
        theirs = owners.get(cid) or cid
        if theirs != conv.owner:
            check.diffs.append((cid, None, 'owner', conv.owner, theirs))
    for cid in sorted(set(owners) - set(rows)):
        check.diffs.append((cid, None, 'extra', 'absent', owners[cid]))
    return check


def bucket_key(hour, model, sub):
    return f'{hour} {model or UNKNOWN} {sub}'


def sums(group) -> dict:
    t = tally(group)
    return {'responses': t['calls'], 'input': t['input'], 'cache_read': t['cache_read'], 'output': t['output']}


def compare_hourly(convs: Root, rows: list, tz) -> list:
    """rows: (owner, hour, model, sub, responses, input, cache_read, output) of usage_hourly."""
    fields = ('responses', 'input', 'cache_read', 'output')
    mine = {(o, bucket_key(h, m, s)): sums(g) for (o, h, m, s), g in hourly(convs).items()}
    theirs = {}
    for owner, hour, model, sub, *values in rows:
        theirs[(owner, bucket_key(hour, model, sub))] = dict(zip(fields, values))
    hours = compare_keyed(Check('ledger.usage_hourly'), mine, theirs, fields)
    want = defaultdict(lambda: dict.fromkeys(('calls', 'input', 'cache_read', 'output'), 0))
    for conv in convs.rows().values():
        for c in conv.items:
            if (d := usage_day(c.ms, tz)) is not None:
                w = want[(None, d.isoformat())]
                w['calls'] += 1
                for f in ('input', 'cache_read', 'output'):
                    w[f] += getattr(c, f) or 0
    got = defaultdict(lambda: dict.fromkeys(('calls', 'input', 'cache_read', 'output'), 0))
    for _owner, hour, _model, _sub, responses, *values in rows:
        g = got[(None, usage_day(hour * HOUR_MS, tz).isoformat())]
        g['calls'] += responses
        for f, v in zip(('input', 'cache_read', 'output'), values):
            g[f] += v
    days = compare_keyed(Check('ledger.days'), dict(want), dict(got), ('calls', 'input', 'cache_read', 'output'))
    return [hours, days]


def connect_read_only(path: Path):
    """ASM's ledger or index, as open_read_only opens agy's state database: SQLite 3.51 will not open
    a WAL database without its -shm with mode=ro, and 3.50 leaves -wal / -shm beside it (r4)."""
    if not path.is_file():
        raise Missing(f'{path} does not exist')
    return open_read_only(path)


def read_seen(path: Path, root: Path) -> Seen:
    """The conversations ASM's agy ledger has seen under root and the parents it recorded."""
    db = connect_read_only(path)
    try:
        if not {'source_root', 'id'} <= columns(db, 'conversations'):
            raise Missing(f'{path.name}: conversations lacks source_root or id')
        here = os.path.realpath(root)
        seen = Seen()
        for source_root, cid in db.execute('SELECT source_root, id FROM conversations'):
            if source_root == here:
                seen.ids.add(cid)
            elif source_root not in seen.other_roots:
                seen.other_roots.append(source_root)
        if {'conversation_id', 'parent_id'} <= columns(db, 'owners'):
            seen.parents = dict(db.execute('SELECT conversation_id, parent_id FROM owners'))
    finally:
        db.close()
    seen.other_roots.sort()
    return seen


HOURLY_COLUMNS = ('owner_id', 'hour', 'model', 'sub', 'responses', 'input', 'cache_read', 'output')


def compare_ledger(convs: Root, path: Path, root: Path | None = None, tz=timezone.utc) -> list:
    db = connect_read_only(path)
    try:
        have = columns(db, 'responses')
        need = {'conversation_id', 'step_index', 'input', 'cache_read', 'output'}
        if not need <= have:
            raise Missing(f'{path.name}: responses lacks {sorted(need - have)}')
        fields = ['input', 'cache_read', 'output', *(f for f in ('ts', 'model', 'turn') if f in have)]
        where, args = '', ()
        if 'source_root' in have:
            roots = [r[0] for r in db.execute('SELECT DISTINCT source_root FROM responses')]
            if len(roots) > 1:
                wanted = os.path.realpath(root) if root is not None else None
                if wanted not in roots:
                    raise Missing(f'{path.name}: responses has several source roots {roots}, none is {wanted}')
                where, args = ' WHERE source_root = ?', (wanted,)
        query = f'SELECT conversation_id, step_index, {", ".join(fields)} FROM responses{where}'
        responses = {(r[0], r[1]): dict(zip(fields, r[2:])) for r in db.execute(query, args)}
        owners = None
        if {'conversation_id', 'owner_id'} <= columns(db, 'owners'):
            owners = dict(db.execute('SELECT conversation_id, owner_id FROM owners'))
        buckets = None
        if set(HOURLY_COLUMNS) <= columns(db, 'usage_hourly'):
            buckets = db.execute(f'SELECT {", ".join(HOURLY_COLUMNS)} FROM usage_hourly').fetchall()
    finally:
        db.close()
    checks = [compare_calls(Check('ledger.responses'), convs, responses, fields)]
    if owners is None:
        checks.append(Check('ledger.owners', note='no owners table with conversation_id, owner_id'))
    else:
        checks.append(compare_owners(Check('ledger.owners'), convs, owners))
    if buckets is None:
        note = f'no usage_hourly table with {", ".join(HOURLY_COLUMNS)}'
        checks += [Check('ledger.usage_hourly', note=note), Check('ledger.days', note=note)]
    else:
        checks += compare_hourly(convs, buckets, tz)
    return checks


SESSION_COLUMNS = (
    'tokens_in',
    'tokens_cache_read',
    'tokens_out',
    'tokens_cache_write',
    'context_tokens',
    'context_peak',
    'context_model',
    'usage_owner',
)


def compare_sessions(convs: Root, sessions: dict, groups: dict | None, present) -> list:
    """sessions: native id -> {column: value}; groups: (native id, model key) -> sums, or None."""
    rows = convs.rows()
    shown = sorted(set(rows) & set(sessions))
    listed = compare_keyed(
        Check('index.rows'), {(cid, None): {} for cid in rows}, {(cid, None): {} for cid in sessions}, ()
    )
    held = held_calls(convs)
    lacking = [c for c in SESSION_COLUMNS if c not in present] + ([] if groups is not None else ['calls'])
    totals = Check('index.sessions', note=f'not compared: {", ".join(lacking)}' if lacking else '')
    mine, theirs = {}, {}
    for cid in shown:
        want, got = expected_row(convs, cid, held[cid]), dict(sessions[cid])
        if groups is not None:
            got['calls'] = sum(v['responses'] for (g, _), v in groups.items() if g == cid)
        if got.get('usage_owner') is None and not convs[cid].calls:
            want.pop('usage_owner')  # a row without calls of its own may leave it out
        mine[(cid, None)] = want
        theirs[(cid, None)] = {f: v for f, v in got.items() if f in want}
    compare_keyed(totals, mine, theirs, (*SESSION_COLUMNS[:4], 'calls', *SESSION_COLUMNS[4:]))
    checks = [listed, totals]
    if groups is None:
        checks.append(Check('index.session_model_usage', note='no session_model_usage table'))
        return checks
    mine = {(cid, model or UNKNOWN): sums(group) for cid in shown for model, group in by_model(held[cid]).items()}
    theirs = {k: v for k, v in groups.items() if k[0] in shown}
    checks.append(
        compare_keyed(Check('index.session_model_usage'), mine, theirs, ('responses', 'input', 'cache_read', 'output'))
    )
    return checks


def compare_index(convs: Root, path: Path) -> list:
    db = connect_read_only(path)
    try:
        have = columns(db, 'agy_calls')
        need = {'session_id', 'step_index', 'input', 'cache_read', 'output'}
        if not need <= have:
            raise Missing(f'{path.name}: agy_calls lacks {sorted(need - have)}')
        fields = ['input', 'cache_read', 'output', *(f for f in ('ts', 'model', 'turn') if f in have)]
        query = f'SELECT session_id, step_index, {", ".join(fields)} FROM agy_calls'
        calls = {
            (r[0].removeprefix('agy:'), r[1]): dict(zip(fields, r[2:]))
            for r in db.execute(query)
            if isinstance(r[0], str) and r[0].startswith('agy:')
        }
        if 'id' not in columns(db, 'sessions'):
            raise Missing(f'{path.name}: sessions lacks id')
        present = [c for c in SESSION_COLUMNS if c in columns(db, 'sessions')]
        sessions = {}
        for sid, *values in db.execute(f"SELECT {', '.join(['id', *present])} FROM sessions WHERE id LIKE 'agy:%'"):
            row = dict(zip(present, values))
            if 'usage_owner' in row:
                row['usage_owner'] = row['usage_owner'].removeprefix('agy:') if row['usage_owner'] else None
            sessions[sid.removeprefix('agy:')] = row
        groups = None
        if {'session_id', 'model', 'responses', 'input', 'cache_read', 'output'} <= columns(db, 'session_model_usage'):
            groups = {}
            for sid, model, *values in db.execute(
                'SELECT session_id, model, sum(responses), sum(input), sum(cache_read), sum(output) '
                "FROM session_model_usage WHERE session_id LIKE 'agy:%' GROUP BY session_id, model"
            ):
                groups[(sid.removeprefix('agy:'), model or UNKNOWN)] = dict(
                    zip(('responses', 'input', 'cache_read', 'output'), values)
                )
    finally:
        db.close()
    checks = [compare_calls(Check('index.agy_calls'), convs, calls, fields)]
    return checks + compare_sessions(convs, sessions, groups, present)


def compare_prices(convs: Root, path: Path) -> list:
    """r2's checks, for agy-p3-price: each agy row's sessions.cost_usd and unpriced_models, and its
    (model) groups' session_model_usage.cost_usd summed over fast and long_prompt. Only rows and
    groups both sides have are compared (index.rows / index.session_model_usage report the rest)."""
    db = connect_read_only(path)
    try:
        have = columns(db, 'sessions')
        if 'id' not in have:
            raise Missing(f'{path.name}: sessions lacks id')
        present = [c for c in ('cost_usd', 'unpriced_models') if c in have]
        query = f"SELECT {', '.join(['id', *present])} FROM sessions WHERE id LIKE 'agy:%'"
        sessions = {sid.removeprefix('agy:'): dict(zip(present, values)) for sid, *values in db.execute(query)}
        stored = None
        if {'session_id', 'model', 'cost_usd'} <= columns(db, 'session_model_usage'):
            stored = {
                (sid.removeprefix('agy:'), model or UNKNOWN): usd
                for sid, model, usd in db.execute(
                    'SELECT session_id, model, sum(cost_usd) FROM session_model_usage '
                    "WHERE session_id LIKE 'agy:%' GROUP BY session_id, model"
                )
            }
    finally:
        db.close()
    held = held_calls(convs)
    shown = sorted(set(convs.rows()) & set(sessions))
    want = {cid: costs(held[cid]) for cid in shown}
    checks = []
    for column, expect, same in (
        ('cost_usd', lambda k: money(k['cost_usd']), same_amount),
        ('unpriced_models', lambda k: json.dumps(sorted(k['unpriced_models'])), same_models),
    ):
        check = Check(f'index.sessions.{column}')
        if column in present:
            mine = {(cid, None): {column: expect(want[cid])} for cid in shown}
            theirs = {(cid, None): {column: sessions[cid][column]} for cid in shown}
            compare_keyed(check, mine, theirs, (column,), same)
        else:
            check.note = f'no column sessions.{column}'
        checks.append(check)
    check = Check('index.session_model_usage.cost_usd')
    if stored is None:
        check.note = 'no column session_model_usage.cost_usd'
    else:
        mine = {}
        for cid in shown:
            for model, group in by_model(held[cid]).items():
                mine[(cid, model or UNKNOWN)] = {'cost_usd': money(costs(group)['cost_usd'])}
        both = mine.keys() & stored.keys()
        theirs = {k: {'cost_usd': stored[k]} for k in both}
        compare_keyed(check, {k: mine[k] for k in both}, theirs, ('cost_usd',), same_amount)
    checks.append(check)
    return checks


def local_zone():
    if tz := os.environ.get('TZ', '').lstrip(':'):
        return ZoneInfo(tz)
    link = os.path.realpath('/etc/localtime')
    if 'zoneinfo/' in link:
        return ZoneInfo(link.split('zoneinfo/', 1)[1])
    return datetime.now().astimezone().tzinfo


def write_comparison(out: Path, checks: list, notes: list, heading: list):
    write_tsv(
        out / 'comparison.tsv',
        ('check', 'conversation', 'key', 'field', 'expected', 'actual'),
        ([c.name, *d] for c in checks for d in c.diffs),
    )
    lines = ['# agy usage: reference vs ASM', '', *heading]
    lines += [f'- differences: {sum(len(c.diffs) for c in checks)}', '']
    lines += ['| check | compared | differences | note |', '|---|---|---|---|']
    lines += [f'| {c.name} | {c.compared} | {len(c.diffs)} | {c.note} |' for c in checks]
    lines += ['', *(f'- {note}' for note in notes)] if notes else []
    (out / 'comparison.md').write_text('\n'.join(lines) + '\n')


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('--agy-dir', type=Path, required=True, help='the agy root (a frozen copy)')
    ap.add_argument('--out', type=Path, required=True, help='where the tables go (under tmp/)')
    ap.add_argument('--tz', help="IANA zone of the 4:00 usage day (default: this Mac's)")
    ap.add_argument('--ledger', type=Path, help="ASM's usage-ledger-agy.sqlite to compare with")
    ap.add_argument('--index', type=Path, help="ASM's index to compare agy_calls and the agy rows with")
    ap.add_argument('--prices', type=Path)
    args = ap.parse_args(argv)
    if args.prices:
        data = json.loads(args.prices.read_bytes(), parse_float=Decimal)
        if data.get('version') == 1:
            rates, tiers = catalog_rates(data['providers'])
            for model in rates:
                LONG_PROMPT.pop(model, None)
            PRICES.update(rates)
            LONG_PROMPT.update(tiers)
    if not args.agy_dir.is_dir():
        ap.error(f'{args.agy_dir} is not a directory')
    tz = ZoneInfo(args.tz) if args.tz else local_zone()
    notes, seen = [], Seen()
    if args.ledger:
        try:
            seen = read_seen(args.ledger, args.agy_dir)
        except Missing as e:
            notes.append(f'ledger: seen conversations not read: {e}')
        if not seen.ids and seen.other_roots:
            notes.append(f'ledger: no conversations of {os.path.realpath(args.agy_dir)}; it has {seen.other_roots}')
    convs = read_root(args.agy_dir, seen)
    args.out.mkdir(parents=True, exist_ok=True)
    summary = {'agy_dir': str(args.agy_dir), 'tz': str(tz), 'seen': len(seen.ids), **write_tables(convs, tz, args.out)}
    differs = False
    if args.ledger or args.index:
        checks = []
        for label, path, run in (
            ('ledger', args.ledger, lambda p: compare_ledger(convs, p, args.agy_dir, tz)),
            ('index', args.index, lambda p: compare_index(convs, p) + compare_prices(convs, p)),
        ):
            if path is None:
                continue
            try:
                checks += run(path)
            except Missing as e:
                notes.append(f'{label}: not compared: {e}')
        notes += [f'{c.name}: {c.note}' for c in checks if c.note]
        heading = [f'- agy root: {args.agy_dir} (tz {tz}, state {convs.state})']
        heading += [f'- rows here: {summary["rows"]}, calls: {summary["calls"]}, seen in the ledger: {len(seen.ids)}']
        heading += [f'- {label}: {path}' for label, path in (('ledger', args.ledger), ('index', args.index)) if path]
        write_comparison(args.out, checks, notes, heading)
        summary['comparison'] = {
            'differences': sum(len(c.diffs) for c in checks),
            'checks': {c.name: {'compared': c.compared, 'differences': len(c.diffs)} for c in checks},
            'notes': notes,
        }
        differs = bool(summary['comparison']['differences'] or notes)
    (args.out / 'summary.json').write_text(json.dumps(summary, indent=1) + '\n')
    print(json.dumps(summary))
    return 1 if differs else 0


if __name__ == '__main__':
    sys.exit(main())
