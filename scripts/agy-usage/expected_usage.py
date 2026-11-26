# /// script
# requires-python = ">=3.14"
# ///
"""Independent reference for agy usage ingestion (plan 2026-11-24-agy-integration, P3 usage-cache.md).

Lists every model call of every Antigravity CLI (agy) conversation log, the owner each call
counts to, the 4:00 usage days and the cache read drops. Written from the plan and agy's raw
files only; shares no code with crates/core/src/agy/ or index/agy_*.rs, so a difference between
the two means one of them is wrong. Reads an agy root without writing it (the state database
through a read-only connection: immutable when it has no write-ahead log, else mode=ro), and,
to compare, ASM's agy ledger or index read-only. Writes only under --out, which is required:
point it at the git-ignored tmp/. Run from the repo root.

Tests (behavior contracts; -B keeps __pycache__ out of scripts/):
  uv run --no-project --python 3.14 python -B scripts/agy-usage/test_expected_usage.py

List an agy root (a frozen copy, never ~/.gemini/antigravity-cli while agy runs):
  uv run --no-project --python 3.14 python -B scripts/agy-usage/expected_usage.py \
    --agy-dir <root> --out tmp/<date>-<task>/agy-usage-ref [--tz Asia/Shanghai]

Compare with what ASM recorded (ASM_AGY_DIR=<root>, ASM_DB=<scratch index>; the agy ledger is
usage-ledger-agy.sqlite beside the index). Either or both; exits 1 when anything differs:
  ... expected_usage.py --agy-dir <root> --out <dir> --ledger <ledger> --index <index>
  -> also comparison.tsv (source, conversation, step_index, field, expected, actual) and
     comparison.md. Ledger: responses (tokens, ts, model) and owners. Index: agy_calls (tokens,
     ts, model, turn) and sessions.usage_owner. Columns the other side lacks are not compared;
     a missing table or key column is written to comparison.md.

Outputs (tab separated, a header line, blank = unknown; sorted by the first columns):
  calls.tsv          conversation step_index turn created_at ts_ms day model model_base input
                     cache_read output total_input owner sub
  conversations.tsv  conversation listed parent parent_from nesting_depth subagent owner relation
                     log calls input cache_read output total_input unknown_tokens models
                     model_bases last_step last_model last_total_input peak_total_input
                     comparable drops repeated changed unkeyed bad_lines
  models.tsv         conversation model model_base calls input cache_read output total_input
  owners.tsv         owner conversations calls input cache_read output total_input
                     unknown_tokens models model_bases
  days.tsv           day calls input cache_read output total_input conversations owners models
  day_models.tsv     day model model_base calls input cache_read output total_input
  drops.tsv          conversation turn prev_step step prev_model model prev_cache_read
                     cache_read dropped reason
  summary.json       the counts of all the above
  conversations.tsv holds each conversation's own calls; an ASM session row that owns others
  shows owners.tsv instead. models / model_bases are `name=calls` joined by `,` (most calls
  first), with `(unknown)` for calls without a model.

Rules (usage-cache.md, independently restated):
- A conversation is known when agy's state database (conversation_summaries) lists it, its
  brain/<id>/.system_generated/logs/ has a log, or history.jsonl names it (conversationId, not a
  slash_command). Its log is transcript_full.jsonl, else transcript.jsonl. Only lines ending in a
  newline are read; a line that is not a JSON object is a bad line.
- A call is a PLANNER_RESPONSE record. Its key is (conversation, step_index); a record without a
  whole-number step_index is unkeyed and left out. A step_index seen again is the same call and
  its last record counts (an upsert); `changed` counts repeats that differ in time, model or tokens.
- input_tokens is the uncached input, cache_read_tokens the cache read, output_tokens the output;
  total input = input + cache_read. A field that is missing or not a whole number from 0 to 2**63-1
  is unknown: blank in calls.tsv, adds 0 to sums, and the call counts in unknown_tokens.
- model is the record's non-empty string `model`, else unknown (a null model keeps its tokens);
  model_base strips one effort suffix (-low -medium -high -xhigh -max) with something before it.
- created_at is RFC 3339 (offset required) in unix ms; the usage day is the local date when the
  local time is 04:00 or later, else the day before (--tz, default this Mac's zone; blank day when
  the time is unknown).
- turn is the number of USER_INPUT records before the call in the log, blank before the first.
- A conversation's parent is, in order: its parent_conversation_id column, conversation_parents,
  raw_summary field 17.5. Its owner: walk up the parents while the next parent is a known
  conversation not yet passed; where the walk stops is the owner (Codex's rule). relation: root
  (no parent), child, orphan (parent not known: owns itself), on_loop (the parents lead back to it),
  into_loop (they run into a loop it is not on). Every call counts to exactly one owner; sub = 1
  when that owner is another conversation.
- Cache read drops: in step_index order, adjacent calls of a conversation that is not a
  subagent (no parent and nesting_depth 0) with both cache reads known are compared; a drop is
  prev cache_read >= cache_read + 10,000. reason is model_switch when both models are known and
  their base names differ, else unknown (agy logs no cache writes, TTL or server reason).
"""

import argparse
import csv
import json
import os
import re
import sqlite3
import sys
from collections import Counter, defaultdict
from dataclasses import dataclass, field
from datetime import date, datetime, time, timedelta, timezone
from pathlib import Path
from zoneinfo import ZoneInfo

EFFORTS = ('-low', '-medium', '-high', '-xhigh', '-max')
DROP_AT = 10_000
MAX_COUNT = 2**63 - 1
EPOCH = datetime(1970, 1, 1, tzinfo=timezone.utc)
DAY_STARTS = time(4)
LOG_NAMES = ('transcript_full.jsonl', 'transcript.jsonl')
RFC3339 = re.compile(r'(\d{4}-\d{2}-\d{2}[Tt]\d{2}:\d{2}:\d{2})(?:\.(\d+))?([Zz]|[+-]\d{2}:\d{2})')
UNKNOWN = '(unknown)'


class Missing(Exception):
    """A compared database lacks a table or a key column."""


def count(value):
    """A whole number from 0 up to MAX_COUNT, else unknown (bools are not numbers here)."""
    if isinstance(value, bool) or not isinstance(value, int):
        return None
    return value if 0 <= value <= MAX_COUNT else None


def name(value):
    return value if isinstance(value, str) and value else None


def base_model(model):
    """The model without its effort suffix (claude-opus-5-5-high -> claude-opus-5-5)."""
    if model is None:
        return None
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
            step = count(rec.get('step_index'))
            if step is None:
                log.unkeyed += 1
                continue
            created = rec.get('created_at') if isinstance(rec.get('created_at'), str) else None
            call = Call(
                conversation,
                step,
                turn or None,
                created,
                ts_ms(created),
                name(rec.get('model')),
                count(rec.get('input_tokens')),
                count(rec.get('cache_read_tokens')),
                count(rec.get('output_tokens')),
            )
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
    """What agy's state database says about a conversation."""

    listed: bool = False
    parent: str | None = None
    parent_from: str = ''
    nesting_depth: int = 0


def open_read_only(path: Path):
    """A connection that cannot write: immutable when there is no write-ahead log to read."""
    wal = path.with_name(path.name + '-wal')
    mode = 'mode=ro' if wal.exists() and wal.stat().st_size > 0 else 'mode=ro&immutable=1'
    return sqlite3.connect(f'{path.resolve().as_uri()}?{mode}', uri=True)


def columns(db, table):
    return {row[1] for row in db.execute(f'PRAGMA table_info("{table}")')}


def read_state(root: Path) -> dict:
    path = root / 'conversation_summaries.db'
    if not path.is_file():
        return {}
    db = open_read_only(path)
    try:
        have = columns(db, 'conversation_summaries')
        if 'conversation_id' not in have:
            return {}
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
        f = Facts(listed=True, nesting_depth=count(depth) or 0)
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


def read_root(root: Path) -> dict:
    facts = read_state(root)
    logs = find_logs(root)
    known = set(facts) | set(logs) | history_ids(root)
    convs = {
        cid: Conversation(cid, facts.get(cid, Facts()), read_log(logs[cid], cid) if cid in logs else None)
        for cid in sorted(known)
    }
    parents = {cid: c.parent for cid, c in convs.items() if c.parent}
    for cid, c in convs.items():
        c.owner, c.relation = walk(cid, parents, known)
    return convs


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


def write_tables(convs: dict, tz, out: Path):
    calls = [c for conv in convs.values() for c in conv.ordered()]
    owner_of = {cid: conv.owner for cid, conv in convs.items()}
    day_of = {(c.conversation, c.step): usage_day(c.ms, tz) for c in calls}
    day = lambda c: d.isoformat() if (d := day_of[(c.conversation, c.step)]) else ''  # noqa: E731
    write_tsv(
        out / 'calls.tsv',
        ('conversation', 'step_index', 'turn', 'created_at', 'ts_ms', 'day', 'model', 'model_base')
        + ('input', 'cache_read', 'output', 'total_input', 'owner', 'sub'),
        (
            [c.conversation, c.step, c.turn, c.created_at, c.ms, day(c), c.model, base_model(c.model)]
            + [c.input, c.cache_read, c.output, c.total_input, owner_of[c.conversation]]
            + [owner_of[c.conversation] != c.conversation]
            for c in calls
        ),
    )
    rows = []
    for cid, conv in convs.items():
        items, log = conv.ordered(), conv.log
        last = items[-1] if items else None
        peak = max((c.total_input for c in items if c.total_input is not None), default=None)
        rows.append(
            [cid, conv.facts.listed, conv.parent, conv.parent_from, conv.facts.nesting_depth, conv.subagent]
            + [conv.owner, conv.relation, log.kind if log else '']
            + [conv.tally[k] for k in (*SUMS, 'unknown_tokens')]
            + [spread(model_counts(items)), spread(model_counts(items, base=True))]
            + [last and last.step, last and last.model, last and last.total_input, peak]
            + [conv.comparable(), len(conv.drops())]
            + ([log.repeated, log.changed, log.unkeyed, log.bad_lines] if log else [0, 0, 0, 0])
        )
    write_tsv(
        out / 'conversations.tsv',
        ('conversation', 'listed', 'parent', 'parent_from', 'nesting_depth', 'subagent', 'owner', 'relation', 'log')
        + (*SUMS, 'unknown_tokens', 'models', 'model_bases')
        + ('last_step', 'last_model', 'last_total_input', 'peak_total_input', 'comparable', 'drops')
        + ('repeated', 'changed', 'unkeyed', 'bad_lines'),
        rows,
    )
    by_model = defaultdict(list)
    for c in calls:
        by_model[(c.conversation, c.model or '')].append(c)
    write_tsv(
        out / 'models.tsv',
        ('conversation', 'model', 'model_base', *SUMS),
        (
            [cid, model, base_model(model or None), *(tally(group)[k] for k in SUMS)]
            for (cid, model), group in sorted(by_model.items())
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
    by_day = defaultdict(list)
    for c in calls:
        by_day[day(c)].append(c)
    write_tsv(
        out / 'days.tsv',
        ('day', *SUMS, 'conversations', 'owners', 'models'),
        (
            [d, *(tally(group)[k] for k in SUMS)]
            + [len({c.conversation for c in group}), len({owner_of[c.conversation] for c in group})]
            + [spread(model_counts(group))]
            for d, group in sorted(by_day.items())
        ),
    )
    by_day_model = defaultdict(list)
    for c in calls:
        by_day_model[(day(c), c.model or '')].append(c)
    write_tsv(
        out / 'day_models.tsv',
        ('day', 'model', 'model_base', *SUMS),
        (
            [d, model, base_model(model or None), *(tally(group)[k] for k in SUMS)]
            for (d, model), group in sorted(by_day_model.items())
        ),
    )
    drops = [d for conv in convs.values() for d in conv.drops()]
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
    logs = [conv.log for conv in convs.values() if conv.log]
    relations = Counter(conv.relation for conv in convs.values())
    return {
        'conversations': len(convs),
        'listed': sum(conv.facts.listed for conv in convs.values()),
        'with_log': len(logs),
        'with_calls': sum(1 for conv in convs.values() if conv.calls),
        'unlisted_with_calls': sum(1 for conv in convs.values() if conv.calls and not conv.facts.listed),
        'calls': len(calls),
        'tokens': {k: v for k, v in tally(calls).items() if k not in ('calls', 'unknown_tokens')},
        'unknown_tokens': sum(c.unknown for c in calls),
        **{k: sum(getattr(log, k) for log in logs) for k in ('repeated', 'changed', 'unkeyed', 'bad_lines')},
        'models': {m or UNKNOWN: n for m, n in sorted(model_counts(calls).items(), key=lambda kv: kv[0] or '')},
        'model_bases': {
            m or UNKNOWN: n for m, n in sorted(model_counts(calls, base=True).items(), key=lambda kv: kv[0] or '')
        },
        'days': len(by_day),
        'owners': {
            'owners': len(members),
            'roots': relations['root'],
            'children': relations['child'],
            'orphans': relations['orphan'],
            'on_loops': relations['on_loop'],
            'into_loops': relations['into_loop'],
            'subagents': sum(conv.subagent for conv in convs.values()),
        },
        'drops': {
            'comparable': sum(conv.comparable() for conv in convs.values()),
            'drops': len(drops),
            'model_switch': sum(d.reason == 'model_switch' for d in drops),
            'unknown': sum(d.reason == 'unknown' for d in drops),
        },
    }


def compare_calls(source: str, convs: dict, rows: dict, fields) -> list:
    """Each difference between the calls here and rows {(conversation, step): {field: value}}."""
    mine = {(c.conversation, c.step): c for conv in convs.values() for c in conv.ordered()}
    diffs = []
    for key in sorted(mine.keys() | rows.keys()):
        if key not in rows:
            diffs.append((source, *key, 'missing', 'listed here', 'absent'))
            continue
        if key not in mine:
            diffs.append((source, *key, 'extra', 'absent', 'present'))
            continue
        c, row = mine[key], rows[key]
        want = {'ts': c.ms, 'model': c.model, 'input': c.input, 'cache_read': c.cache_read}
        want |= {'output': c.output, 'turn': c.turn}
        for f in fields:
            got = row[f] or None if f == 'model' else row[f]
            if got != want[f]:
                diffs.append((source, *key, f, want[f], got))
    return diffs


def compare_owners(source: str, convs: dict, owners: dict) -> list:
    """owners: conversation -> owner as the other side keeps it; one it leaves out owns itself."""
    diffs = []
    for cid, conv in convs.items():
        if cid not in owners and not conv.calls:
            continue
        theirs = owners.get(cid) or cid
        if theirs != conv.owner:
            diffs.append((source, cid, None, 'owner', conv.owner, theirs))
    for cid in sorted(set(owners) - set(convs)):
        diffs.append((source, cid, None, 'extra', 'absent', owners[cid]))
    return diffs


def connect_read_only(path: Path):
    if not path.is_file():
        raise Missing(f'{path} does not exist')
    return sqlite3.connect(f'{path.resolve().as_uri()}?mode=ro', uri=True)


def compare_ledger(convs: dict, path: Path, root: Path | None = None) -> list:
    db = connect_read_only(path)
    try:
        have = columns(db, 'responses')
        need = {'conversation_id', 'step_index', 'input', 'cache_read', 'output'}
        if not need <= have:
            raise Missing(f'{path.name}: responses lacks {sorted(need - have)}')
        fields = ['input', 'cache_read', 'output', *(f for f in ('ts', 'model') if f in have)]
        where, args = '', ()
        if 'source_root' in have:
            roots = [r[0] for r in db.execute('SELECT DISTINCT source_root FROM responses')]
            if len(roots) > 1:
                wanted = os.path.realpath(root) if root is not None else None
                if wanted not in roots:
                    raise Missing(f'{path.name}: responses has several source roots {roots}, none is {wanted}')
                where, args = ' WHERE source_root = ?', (wanted,)
        query = f'SELECT conversation_id, step_index, {", ".join(fields)} FROM responses{where}'
        rows = {(r[0], r[1]): dict(zip(fields, r[2:])) for r in db.execute(query, args)}
        owners = None
        if {'conversation_id', 'owner_id'} <= columns(db, 'owners'):
            owners = dict(db.execute('SELECT conversation_id, owner_id FROM owners'))
    finally:
        db.close()
    diffs = compare_calls('ledger', convs, rows, fields)
    return diffs + (compare_owners('ledger', convs, owners) if owners is not None else [])


def compare_index(convs: dict, path: Path) -> list:
    db = connect_read_only(path)
    try:
        have = columns(db, 'agy_calls')
        need = {'session_id', 'step_index', 'input', 'cache_read', 'output'}
        if not need <= have:
            raise Missing(f'{path.name}: agy_calls lacks {sorted(need - have)}')
        fields = ['input', 'cache_read', 'output', *(f for f in ('ts', 'model', 'turn') if f in have)]
        query = f'SELECT session_id, step_index, {", ".join(fields)} FROM agy_calls'
        rows = {
            (r[0].removeprefix('agy:'), r[1]): dict(zip(fields, r[2:]))
            for r in db.execute(query)
            if isinstance(r[0], str) and r[0].startswith('agy:')
        }
        owners = None
        if {'id', 'usage_owner'} <= columns(db, 'sessions'):
            owners = {
                sid.removeprefix('agy:'): owner.removeprefix('agy:') if owner else None
                for sid, owner in db.execute("SELECT id, usage_owner FROM sessions WHERE id LIKE 'agy:%'")
            }
    finally:
        db.close()
    diffs = compare_calls('index', convs, rows, fields)
    return diffs + (compare_owners('index', convs, owners) if owners is not None else [])


def local_zone():
    if tz := os.environ.get('TZ', '').lstrip(':'):
        return ZoneInfo(tz)
    link = os.path.realpath('/etc/localtime')
    if 'zoneinfo/' in link:
        return ZoneInfo(link.split('zoneinfo/', 1)[1])
    return datetime.now().astimezone().tzinfo


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('--agy-dir', type=Path, required=True, help='the agy root (a frozen copy)')
    ap.add_argument('--out', type=Path, required=True, help='where the tables go (under tmp/)')
    ap.add_argument('--tz', help="IANA zone of the 4:00 usage day (default: this Mac's)")
    ap.add_argument('--ledger', type=Path, help="ASM's usage-ledger-agy.sqlite to compare with")
    ap.add_argument('--index', type=Path, help="ASM's index to compare agy_calls and usage_owner with")
    args = ap.parse_args(argv)
    if not args.agy_dir.is_dir():
        ap.error(f'{args.agy_dir} is not a directory')
    tz = ZoneInfo(args.tz) if args.tz else local_zone()
    convs = read_root(args.agy_dir)
    args.out.mkdir(parents=True, exist_ok=True)
    summary = {'agy_dir': str(args.agy_dir), 'tz': str(tz), **write_tables(convs, tz, args.out)}
    differs = False
    if args.ledger or args.index:
        diffs, notes = [], []
        for label, path, run in (
            ('ledger', args.ledger, lambda p: compare_ledger(convs, p, args.agy_dir)),
            ('index', args.index, lambda p: compare_index(convs, p)),
        ):
            if path is None:
                continue
            try:
                diffs += run(path)
            except Missing as e:
                notes.append(f'{label}: not compared: {e}')
        write_tsv(
            args.out / 'comparison.tsv', ('source', 'conversation', 'step_index', 'field', 'expected', 'actual'), diffs
        )
        by_field = Counter(f'{d[0]}.{d[3]}' for d in diffs)
        summary['comparison'] = {'differences': len(diffs), 'by_field': dict(sorted(by_field.items())), 'notes': notes}
        lines = ['# agy usage: reference vs ASM', '', f'- calls listed here: {summary["calls"]}']
        lines += [f'- {label}: {path}' for label, path in (('ledger', args.ledger), ('index', args.index)) if path]
        lines += [f'- differences: {len(diffs)}', *(f'  - {k}: {n}' for k, n in sorted(by_field.items()))]
        lines += [f'- {note}' for note in notes]
        (args.out / 'comparison.md').write_text('\n'.join(lines) + '\n')
        differs = bool(diffs or notes)
    (args.out / 'summary.json').write_text(json.dumps(summary, indent=1) + '\n')
    print(json.dumps(summary))
    return 1 if differs else 0


if __name__ == '__main__':
    sys.exit(main())
