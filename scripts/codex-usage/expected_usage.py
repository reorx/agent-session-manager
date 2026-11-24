# /// script
# requires-python = ">=3.14"
# ///
"""Independent reference for Codex usage ingestion (plan 2026-11-23-codex-integration, P3 U3).

Lists every call of every Codex rollout (token_usage_record, one per thread and response id) and
checks each thread's sum against Codex's own running totals: the last counted record's
thread_token_usage minus what the thread inherited (a fork starts from its parent's totals: the
first record's thread_token_usage minus its own usage). Shares no code with crates/core/src/codex/
usage.rs. Reads a Codex home (plain and .zst rollouts, the state database through an immutable
read-only connection) and, to compare, ASM's Codex ledger read-only; never writes either. Writes
only under --out, which is required: point it at the git-ignored tmp/. Run from the repo root.

Tests (behavior contracts; -B keeps __pycache__ out of scripts/):
  uv run python -B scripts/codex-usage/test_expected_usage.py

List and check a Codex home (a frozen copy, never ~/.codex while Codex runs):
  uv run scripts/codex-usage/expected_usage.py --codex <home> --out tmp/<date>-codex-usage-ref
  -> calls.tsv (one call per line), threads.tsv (per thread: calls, check), scalar.tsv (threads
     with only the client's total, threads.tokens_used), summary.json

Compare with what ASM recorded (`asm index` with ASM_CODEX_DIR=<home>, ASM_DB=<scratch index>;
the Codex ledger is usage-ledger-codex.sqlite beside it):
  uv run scripts/codex-usage/expected_usage.py --codex <home> --ledger <ledger> --out <dir>
  -> also comparison.tsv (each call that differs, and why) and comparison.md

Rules (the plan's usage-cache.md, independently restated):
- a call is a token_usage_record with a response id, of the rollout's thread; a response id seen
  again in the same rollout is the same call; only lines ending in a newline are read;
- tokens are usage's fields as written: a field that is missing or not a whole number from 0 up
  (to 2**40) is unknown, not 0; normal input = input - cached - cache write when all three are
  known and cached + cache write <= input;
- the model is the latest turn_context of the call's turn before it, else the latest turn_context
  before it, else the state database's threads.model, else unknown;
- a thread's check: for every field Codex's totals have, last total - inherited == the sum of
  the calls (a missing call field counts 0).
"""

import argparse
import csv
import json
import sqlite3
import sys
from compression import zstd
from dataclasses import dataclass, field
from pathlib import Path

FIELDS = ('input', 'cached', 'cache_write', 'output', 'reasoning', 'total')
USAGE_KEYS = {
    'input': 'input_tokens',
    'cached': 'cached_input_tokens',
    'cache_write': 'cache_write_input_tokens',
    'output': 'output_tokens',
    'reasoning': 'reasoning_output_tokens',
    'total': 'total_tokens',
}
MAX_COUNT = 2**40


def count(value):
    """A whole number from 0 up to MAX_COUNT, else unknown (bools are not numbers here)."""
    if isinstance(value, bool) or not isinstance(value, int):
        return None
    return value if 0 <= value <= MAX_COUNT else None


def tokens_of(usage):
    if not isinstance(usage, dict):
        return dict.fromkeys(FIELDS)
    return {f: count(usage.get(USAGE_KEYS[f])) for f in FIELDS}


def normal_input(t):
    i, c, w = t['input'], t['cached'], t['cache_write']
    if None in (i, c, w) or c + w > i:
        return None
    return i - c - w


@dataclass
class Call:
    thread: str
    response: str
    seq: int
    turn: str | None
    ts: str | None
    model: str | None
    model_from: str
    tokens: dict
    session: str | None
    window: int | None = None


@dataclass
class Thread:
    id: str
    path: str
    calls: list = field(default_factory=list)
    inherited: dict | None = None
    reported: dict | None = None
    repeated: int = 0
    unkeyed: int = 0
    bad_lines: int = 0
    model_provider: str | None = None

    def check(self):
        """None without Codex's totals; else whether reported - inherited == the sums."""
        if self.reported is None:
            return None
        inherited = self.inherited or {}
        for f in FIELDS:
            r = self.reported.get(f)
            if r is None:
                continue
            total = sum(c.tokens[f] or 0 for c in self.calls)
            if r - (inherited.get(f) or 0) != total:
                return False
        return True


def complete_lines(data: bytes):
    """The lines that end in a newline; a last line still being written is left out."""
    end = data.rfind(b'\n')
    return [] if end < 0 else data[: end + 1].split(b'\n')[:-1]


def read_bytes(path: Path) -> bytes:
    data = path.read_bytes()
    return zstd.decompress(data) if path.name.endswith('.zst') else data


def text(value):
    return value if isinstance(value, str) else None


def read_rollout(path: Path, thread: str, state_model: str | None) -> Thread:
    t = Thread(thread, str(path))
    turn_models, last_model, seen = {}, None, set()
    last_ts = None
    awaiting = None
    foreign = False
    for raw in complete_lines(read_bytes(path)):
        try:
            rec = json.loads(raw)
        except ValueError:
            t.bad_lines += 1
            continue
        if not isinstance(rec, dict):
            t.bad_lines += 1
            continue
        p = rec.get('payload') if isinstance(rec.get('payload'), dict) else {}
        kind = rec.get('type')
        if kind == 'token_usage_record' and text(p.get('thread_id')) not in (None, thread):
            foreign = True
            continue
        if isinstance(rec.get('timestamp'), str):
            last_ts = rec['timestamp']
        if kind == 'session_meta' and text(p.get('id')) == thread and not t.calls:
            t.model_provider = text(p.get('model_provider'))
        elif kind == 'event_msg' and p.get('type') == 'token_count' and isinstance(p.get('info'), dict):
            if foreign:
                foreign = False
            elif awaiting is not None:
                awaiting.window = count(p['info'].get('model_context_window')) or None
                awaiting = None
        elif kind == 'turn_context':
            model = text(p.get('model'))
            if model:
                if text(p.get('turn_id')) is not None:
                    turn_models[p['turn_id']] = model
                last_model = model
        elif kind == 'token_usage_record':
            response = text(p.get('response_id'))
            if not response:
                t.unkeyed += 1
                continue
            if response in seen:
                t.repeated += 1
                continue
            seen.add(response)
            usage = tokens_of(p.get('usage'))
            if isinstance(p.get('thread_token_usage'), dict):
                total = tokens_of(p['thread_token_usage'])
                if t.reported is None and not t.calls:
                    t.inherited = {
                        f: None if total[f] is None or usage[f] is None else max(total[f] - usage[f], 0) for f in FIELDS
                    }
                t.reported = total
            turn = text(p.get('turn_id'))
            if turn is not None and turn in turn_models:
                model, source = turn_models[turn], 'turn'
            elif last_model is not None:
                model, source = last_model, 'previous'
            elif state_model:
                model, source = state_model, 'state'
            else:
                model, source = None, 'unknown'
            awaiting = Call(
                thread, response, len(t.calls), turn, last_ts, model, source, usage, text(p.get('session_id'))
            )
            t.calls.append(awaiting)
            foreign = False
    return t


def rollout_thread(path: Path) -> str | None:
    """The thread id a rollout file is named after (rollout-<time>-<uuid>.jsonl[.zst])."""
    name = path.name.removesuffix('.zst').removesuffix('.jsonl')
    parts = name.split('-')
    return '-'.join(parts[-5:]) if len(parts) >= 10 else None


def state_threads(home: Path) -> dict:
    """id -> (model, tokens_used) from the state database, read without writing anything."""
    dbs = sorted(
        home.glob('state_*.sqlite'), key=lambda p: int(p.stem.split('_')[1]) if p.stem.split('_')[1].isdigit() else -1
    )
    if not dbs:
        return {}
    conn = sqlite3.connect(f'file:{dbs[-1]}?mode=ro&immutable=1', uri=True)
    try:
        cols = {r[1] for r in conn.execute('PRAGMA table_info(threads)')}
        model = 'model' if 'model' in cols else 'NULL'
        used = 'tokens_used' if 'tokens_used' in cols else 'NULL'
        return {r[0]: (r[1], r[2]) for r in conn.execute(f'SELECT id, {model}, {used} FROM threads')}
    finally:
        conn.close()


def read_home(home: Path):
    state = state_threads(home)
    files = {}
    for sub in ('sessions', 'archived_sessions'):
        for path in sorted((home / sub).rglob('rollout-*')):
            thread = rollout_thread(path)
            # a thread's plain file wins over a compressed copy of it, as Codex reads it
            if thread and path.is_file() and (thread not in files or files[thread].name.endswith('.zst')):
                files[thread] = path
    threads = {tid: read_rollout(path, tid, (state.get(tid) or (None, None))[0]) for tid, path in sorted(files.items())}
    scalar = {
        tid: used
        for tid, (_, used) in sorted(state.items())
        if used is not None and not (threads.get(tid) and threads[tid].calls)
    }
    return threads, scalar


def ledger_calls(path: Path) -> dict:
    conn = sqlite3.connect(f'file:{path}?mode=ro', uri=True)
    try:
        rows = conn.execute(
            'SELECT thread_id, response_id, seq, turn_id, ts, model, model_from, input, cached, cache_write, output, reasoning, total FROM responses'
        )
        return {(r[0], r[1]): r[2:] for r in rows}
    finally:
        conn.close()


def iso_ms(ts):
    from datetime import datetime

    try:
        return int(datetime.fromisoformat(ts.replace('Z', '+00:00')).timestamp() * 1000) if ts else None
    except ValueError:
        return None


def compare(threads: dict, ledger: dict):
    """Every difference between the calls listed here and the ledger's: (thread, response, why)."""
    out = []
    listed = set()
    for t in threads.values():
        for c in t.calls:
            key = (c.thread, c.response)
            listed.add(key)
            row = ledger.get(key)
            if row is None:
                out.append((*key, 'not in the ledger'))
                continue
            seq, turn, ts, model, source, *parts = row
            mine = [c.tokens[f] for f in FIELDS]
            if parts != mine:
                out.append((*key, f'tokens {parts} != {mine}'))
            if (seq, turn, model, source) != (c.seq, c.turn, c.model, c.model_from):
                out.append(
                    (*key, f'place/model {(seq, turn, model, source)} != {(c.seq, c.turn, c.model, c.model_from)}')
                )
            if iso_ms(c.ts) is not None and ts != iso_ms(c.ts):
                out.append((*key, f'time {ts} != {iso_ms(c.ts)}'))
    for key in sorted(set(ledger) - listed):
        out.append((*key, 'only in the ledger (its rollout is gone or was not listed)'))
    return out


def write_tsv(path: Path, header, rows):
    with path.open('w', newline='') as f:
        w = csv.writer(f, delimiter='\t', lineterminator='\n')
        w.writerow(header)
        w.writerows(rows)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('--codex', type=Path, required=True)
    ap.add_argument('--ledger', type=Path)
    ap.add_argument('--out', type=Path, required=True)
    args = ap.parse_args(argv)
    args.out.mkdir(parents=True, exist_ok=True)
    threads, scalar = read_home(args.codex)
    blank = lambda v: '' if v is None else v
    write_tsv(
        args.out / 'calls.tsv',
        ('thread', 'response', 'seq', 'turn', 'ts', 'model', 'model_from', 'normal_input', *FIELDS),
        (
            [
                c.thread,
                c.response,
                c.seq,
                blank(c.turn),
                blank(c.ts),
                blank(c.model),
                c.model_from,
                blank(normal_input(c.tokens)),
                *(blank(c.tokens[f]) for f in FIELDS),
            ]
            for t in threads.values()
            for c in t.calls
        ),
    )
    checks = {tid: t.check() for tid, t in threads.items() if t.calls}
    write_tsv(
        args.out / 'threads.tsv',
        ('thread', 'calls', 'check', 'repeated', 'unkeyed', 'bad_lines', 'path'),
        (
            [
                tid,
                len(t.calls),
                {True: 'agrees', False: 'differs', None: 'no totals'}[checks[tid]],
                t.repeated,
                t.unkeyed,
                t.bad_lines,
                t.path,
            ]
            for tid, t in threads.items()
            if t.calls
        ),
    )
    write_tsv(
        args.out / 'scalar.tsv',
        ('thread', 'source', 'tokens_used'),
        ((tid, 'state_database', used) for tid, used in sorted(scalar.items())),
    )
    summary = {
        'rollouts': len(threads),
        'threads_with_calls': len(checks),
        'calls': sum(len(t.calls) for t in threads.values()),
        'checks': {
            k: sum(1 for v in checks.values() if v is w)
            for k, w in (('agrees', True), ('differs', False), ('no_totals', None))
        },
        'scalar_only': len(scalar),
    }
    if args.ledger:
        diffs = compare(threads, ledger_calls(args.ledger))
        write_tsv(args.out / 'comparison.tsv', ('thread', 'response', 'why'), diffs)
        bad = sorted({d[0] for d in diffs})
        summary['comparison'] = {
            'differences': len(diffs),
            'threads_differing': len(bad),
            'threads_consistent': len(checks) - len(set(bad) & set(checks)),
        }
        lines = [
            f'# Codex usage: script vs ledger',
            '',
            f'- calls listed: {summary["calls"]}',
            f'- differences: {len(diffs)} in {len(bad)} threads',
            '',
        ]
        lines += [f'- `{t}`: ' + '; '.join(d[2] for d in diffs if d[0] == t)[:400] for t in bad]
        (args.out / 'comparison.md').write_text('\n'.join(lines) + '\n')
    (args.out / 'summary.json').write_text(json.dumps(summary, indent=1) + '\n')
    print(json.dumps(summary))
    return 0


if __name__ == '__main__':
    sys.exit(main())
