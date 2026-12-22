"""Behavior contracts of the independent agy usage reference, written before it.

Every agy root here is built by the test itself (no real samples). Run from the repo root
(-B keeps __pycache__ out of scripts/):
  uv run --no-project --python 3.14 python -B scripts/agy-usage/test_expected_usage.py
"""

import json
import random
import sqlite3
import tempfile
import unittest
from datetime import date, datetime, timedelta, timezone
from decimal import Decimal
from pathlib import Path
from zoneinfo import ZoneInfo

from expected_usage import (
    EFFORTS,
    Call,
    base_model,
    compare_index,
    compare_ledger,
    compare_prices,
    day_start_ms,
    main,
    price,
    read_log,
    read_root,
    read_seen,
    ts_ms,
    usage_day,
    window,
)

SHANGHAI = ZoneInfo('Asia/Shanghai')
NEW_YORK = ZoneInfo('America/New_York')

P = '11111111-1111-4111-8111-111111111111'
C = '22222222-2222-4222-8222-222222222222'
G = '33333333-3333-4333-8333-333333333333'
X = '44444444-4444-4444-8444-444444444444'


def call(step, input_tokens, cache_read, output, *, model='gemini-4-neon-high', at='2026-11-24T10:00:00Z', drop=()):
    rec = {
        'step_index': step,
        'source': 'MODEL',
        'type': 'PLANNER_RESPONSE',
        'status': 'DONE',
        'created_at': at,
        'model': model,
        'input_tokens': input_tokens,
        'cache_read_tokens': cache_read,
        'output_tokens': output,
    }
    return {k: v for k, v in rec.items() if k not in drop}


def user(step, text='hi'):
    return {'step_index': step, 'source': 'USER_EXPLICIT', 'type': 'USER_INPUT', 'content': text}


def generic(step):
    return {'step_index': step, 'source': 'MODEL', 'type': 'GENERIC', 'status': 'DONE', 'content': 'ok'}


def write_log(root: Path, cid, records, *, tail='', name='transcript_full.jsonl'):
    path = root / 'brain' / cid / '.system_generated' / 'logs' / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(''.join(json.dumps(r) + '\n' for r in records) + tail)
    return path


def varint(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        out.append(b | (0x80 if n else 0))
        if not n:
            return bytes(out)


def field(number, payload: bytes):
    return varint(number << 3 | 2) + varint(len(payload)) + payload


def raw_summary(parent=None):
    """A raw_summary blob with a created time (field 7) and, when given, the parent at 17.5."""
    blob = field(7, varint(1 << 3 | 0) + varint(1_790_000_000))
    if parent is not None:
        blob += field(17, field(1, b'x') + field(5, parent.encode()))
    return blob


def write_state(root: Path, rows, parents=()):
    """rows: (id, parent_conversation_id, nesting_depth, raw_summary) in agy's own columns."""
    root.mkdir(parents=True, exist_ok=True)
    db = sqlite3.connect(root / 'conversation_summaries.db')
    db.execute(
        'CREATE TABLE conversation_summaries (conversation_id text, title text NOT NULL DEFAULT "", '
        'parent_conversation_id text NOT NULL DEFAULT "", nesting_depth integer NOT NULL DEFAULT 0, '
        'raw_summary blob, PRIMARY KEY (conversation_id))'
    )
    db.execute('CREATE TABLE conversation_parents (conversation_id TEXT PRIMARY KEY, parent_id TEXT NOT NULL)')
    db.executemany(
        'INSERT INTO conversation_summaries (conversation_id, parent_conversation_id, nesting_depth, raw_summary) '
        'VALUES (?, ?, ?, ?)',
        rows,
    )
    db.executemany('INSERT INTO conversation_parents VALUES (?, ?)', parents)
    db.commit()
    db.close()


def totals(row):
    return (row.calls, row.input, row.cache_read, row.output, row.total_input)


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        self.root = self.dir / 'agy'

    def tearDown(self):
        self.tmp.cleanup()


class Calls(Base):
    def test_uncached_input_and_cache_reads_add_up_to_the_total_input(self):
        # agy's input_tokens leaves the cache read out: 20,000 + 3,000 + 500 uncached, 43,000 read
        log = read_log(
            write_log(
                self.root, P, [user(0), call(1, 20_000, 0, 300), call(3, 3_000, 20_000, 100), call(5, 500, 23_000, 50)]
            ),
            P,
        )
        self.assertEqual([c.step for c in log.ordered()], [1, 3, 5])
        self.assertEqual([c.total_input for c in log.ordered()], [20_000, 23_000, 23_500])
        convs = read_root(self.root)
        self.assertEqual(totals(convs[P]), (3, 23_500, 43_000, 450, 66_500))

    def test_a_repeated_step_index_is_one_call_and_its_last_record_counts(self):
        log = read_log(
            write_log(
                self.root, P, [call(1, 100, 0, 10), call(2, 200, 0, 20), call(2, 250, 0, 25), call(2, 250, 0, 25)]
            ),
            P,
        )
        self.assertEqual([(c.step, c.input, c.output) for c in log.ordered()], [(1, 100, 10), (2, 250, 25)])
        self.assertEqual((log.repeated, log.changed), (2, 1), 'two repeats, one of them changed the tokens')

    def test_a_call_without_a_model_keeps_its_tokens_under_an_unknown_model(self):
        write_log(
            self.root,
            P,
            [
                call(1, 1_000, 0, 10, model=None),
                call(2, 2_000, 1_000, 20, drop=('model',)),
                call(3, 3_000, 2_000, 30, model=''),
                call(4, 4_000, 3_000, 40, model=7),
                call(5, 5_000, 4_000, 50, model='gemini-3.8-flash-low'),
            ],
        )
        conv = read_root(self.root)[P]
        self.assertEqual(totals(conv), (5, 15_000, 10_000, 150, 25_000))
        self.assertEqual(conv.models(), {None: 4, 'gemini-3.8-flash-low': 1})
        self.assertEqual(conv.models(base=True), {None: 4, 'gemini-3.8-flash': 1})

    def test_a_token_field_agy_did_not_write_as_a_count_is_unknown_and_adds_nothing(self):
        log = read_log(
            write_log(
                self.root,
                P,
                [
                    call(1, 1_000, 500, 10, drop=('cache_read_tokens',)),
                    call(2, -1, 500, True),
                    call(3, 2.0, 500, 2**63),
                    call(4, 100, 200, 30),
                ],
            ),
            P,
        )
        calls = log.ordered()
        self.assertEqual(
            [(c.input, c.cache_read, c.output) for c in calls][:3],
            [(1000, None, 10), (None, 500, None), (None, 500, None)],
        )
        self.assertEqual([c.total_input for c in calls], [None, None, None, 300])
        conv = read_root(self.root)[P]
        self.assertEqual(totals(conv), (4, 1_100, 1_200, 40, 2_300))
        self.assertEqual(conv.unknown_tokens, 3)

    def test_a_token_count_above_2_to_the_40_is_unknown_like_a_missing_field(self):
        # Codex's codex/usage.rs::count: a count past 1 << 40 is not a count, not clamped either
        write_state(self.root, [(P, '', 0, None)])
        write_log(self.root, P, [call(1, 2**40, 0, 1), call(2, 2**40 + 1, 5, 2**41), call(3, 9, 2**40 + 7, 3)])
        calls = read_root(self.root)[P].ordered()
        self.assertEqual(
            [(c.input, c.cache_read, c.output) for c in calls], [(2**40, 0, 1), (None, 5, None), (9, None, 3)]
        )
        conv = read_root(self.root)[P]
        self.assertEqual(totals(conv), (3, 2**40 + 9, 5, 4, 2**40 + 14))
        self.assertEqual(conv.unknown_tokens, 2)

    def test_a_response_without_any_token_count_is_not_a_call_and_is_counted_apart(self):
        # r4 (I7, decision 30): Codex enters usage records only. A PLANNER_RESPONSE with none of the three
        # counts (absent, null, or all past 1 << 40) gives no call and changes none
        none = ('input_tokens', 'cache_read_tokens', 'output_tokens')
        write_state(self.root, [(P, '', 0, None)])
        write_log(
            self.root,
            P,
            [
                user(0),
                call(1, 100, 0, 10),
                call(2, 0, 0, 0, drop=none),
                call(3, 2**40 + 1, 2**41, 2**63),
                call(4, None, None, None),
                call(5, None, 7, None),  # one count known: a call with unknown parts
                call(1, 0, 0, 0, drop=none),  # step 1 again without usage: its call stays
            ],
        )
        log = read_log(self.root / 'brain' / P / '.system_generated' / 'logs' / 'transcript_full.jsonl', P)
        self.assertEqual(
            [(c.step, c.input, c.cache_read, c.output) for c in log.ordered()], [(1, 100, 0, 10), (5, None, 7, None)]
        )
        self.assertEqual((log.without_usage, log.repeated, log.changed), (4, 0, 0))
        out = self.dir / 'out'
        main(['--agy-dir', str(self.root), '--out', str(out), '--tz', 'UTC'])
        conv = read_tsv(out / 'conversations.tsv')[0]
        self.assertEqual((conv['calls'], conv['unknown_tokens'], conv['without_usage']), ('2', '1', '4'))
        self.assertEqual(read_tsv(out / 'rows.tsv')[0]['calls'], '2')
        summary = json.loads((out / 'summary.json').read_text())
        self.assertEqual((summary['calls'], summary['without_usage']), (2, 4))

    def test_only_whole_lines_of_json_objects_with_a_step_index_are_calls(self):
        partial = json.dumps(call(9, 999, 0, 9))[:40]
        log = read_log(
            write_log(
                self.root,
                P,
                [call(1, 10, 0, 1), generic(2), call('3', 10, 0, 1), call(-1, 10, 0, 1), call(True, 10, 0, 1), [1, 2]],
                tail='{not json\n\n' + partial,
            ),
            P,
        )
        self.assertEqual([c.step for c in log.ordered()], [1])
        self.assertEqual((log.unkeyed, log.bad_lines), (3, 2), 'three calls without a step, a list and a broken line')

    def test_the_full_log_is_read_and_the_short_one_only_without_it(self):
        write_log(self.root, P, [call(1, 10, 0, 1)])
        write_log(self.root, P, [call(1, 99, 0, 9), call(2, 99, 0, 9)], name='transcript.jsonl')
        write_log(self.root, C, [call(1, 7, 0, 7)], name='transcript.jsonl')
        convs = read_root(self.root)
        self.assertEqual((convs[P].log.kind, totals(convs[P])[:2]), ('transcript_full', (1, 10)))
        self.assertEqual((convs[C].log.kind, totals(convs[C])[:2]), ('transcript', (1, 7)))

    def test_a_call_s_turn_is_the_number_of_user_inputs_before_it(self):
        log = read_log(
            write_log(
                self.root,
                P,
                [call(0, 1, 0, 1), user(1), call(2, 1, 0, 1), generic(3), call(4, 1, 0, 1), user(5), call(6, 1, 0, 1)],
            ),
            P,
        )
        self.assertEqual([(c.step, c.turn) for c in log.ordered()], [(0, None), (2, 1), (4, 1), (6, 2)])


class Models(unittest.TestCase):
    def test_the_effort_suffix_is_stripped_once_for_the_base_name(self):
        cases = {
            'claude-opus-5-5-high': 'claude-opus-5-5',
            'claude-sonnet-5-5-low': 'claude-sonnet-5-5',
            'gemini-4-neon-xhigh': 'gemini-4-neon',
            'gemini-4-neon-high': 'gemini-4-neon',
            'gemini-3.8-flash-low': 'gemini-3.8-flash',
            'gpt-oss-120b-medium': 'gpt-oss-120b',
            'gemini-4-argon-max': 'gemini-4-argon',
            'gemini-pro-orchestrator': 'gemini-pro-orchestrator',
            'neon-highest': 'neon-highest',
            'max': 'max',
            '-high': '-high',
            'a-low-high': 'a-low',
        }
        self.assertEqual({m: base_model(m) for m in cases}, cases)
        self.assertIsNone(base_model(None))

    def test_any_base_with_any_effort_suffix_strips_back_to_the_base(self):
        rng = random.Random(20261126)
        alphabet = 'abcdefghijklmnopqrstuvwxyz0123456789.-'
        for _ in range(2000):
            stem = rng.choice('abcdefghijklmnopqrstuvwxyz') + ''.join(
                rng.choice(alphabet) for _ in range(rng.randrange(0, 20))
            )
            if stem.endswith(EFFORTS):
                continue
            self.assertEqual(base_model(stem), stem, stem)
            for suffix in EFFORTS:
                self.assertEqual(base_model(stem + suffix), stem, stem + suffix)


class Days(Base):
    def test_created_at_is_rfc_3339_in_unix_milliseconds(self):
        self.assertEqual(ts_ms('2026-11-24T10:55:22Z'), 1_795_517_722_000)
        self.assertEqual(ts_ms('2026-11-24T18:55:22.5+08:00'), 1_795_517_722_500)
        for bad in (None, 17, '', '2026-11-24T10:55:22', '2026-11-24', 'yesterday', '20261124T105522Z'):
            self.assertIsNone(ts_ms(bad), bad)

    def test_a_usage_day_starts_at_four_local_time(self):
        at = lambda s: ts_ms(s)  # noqa: E731
        self.assertEqual(usage_day(at('2026-11-24T15:30:00Z'), SHANGHAI), date(2026, 11, 24))  # 23:30
        self.assertEqual(usage_day(at('2026-11-24T19:59:59Z'), SHANGHAI), date(2026, 11, 24))  # 03:59:59 next day
        self.assertEqual(usage_day(at('2026-11-24T20:00:00Z'), SHANGHAI), date(2026, 11, 25))  # 04:00
        # New York springs forward at 02:00 on 2026-03-08: 04:00 EDT is 08:00Z, not 09:00Z
        self.assertEqual(usage_day(at('2026-03-08T07:59:59Z'), NEW_YORK), date(2026, 3, 7))
        self.assertEqual(usage_day(at('2026-03-08T08:00:00Z'), NEW_YORK), date(2026, 3, 8))
        self.assertIsNone(usage_day(None, SHANGHAI))

    def test_every_instant_falls_between_its_day_s_start_and_the_next(self):
        rng = random.Random(4)
        zones = [SHANGHAI, NEW_YORK, ZoneInfo('Asia/Kolkata'), ZoneInfo('Australia/Lord_Howe'), ZoneInfo('UTC')]
        lo, hi = ts_ms('2025-01-01T00:00:00Z'), ts_ms('2028-01-01T00:00:00Z')
        for _ in range(5000):
            ms, tz = rng.randrange(lo, hi), rng.choice(zones)
            day = usage_day(ms, tz)
            self.assertLessEqual(day_start_ms(day, tz), ms)
            self.assertLess(ms, day_start_ms(day + timedelta(days=1), tz))

    def test_days_sum_calls_across_four_am(self):
        write_log(
            self.root,
            P,
            [
                call(1, 100, 0, 1, at='2026-11-24T15:30:00Z'),
                call(2, 200, 100, 2, at='2026-11-24T19:59:59Z'),
                call(3, 300, 300, 3, at='2026-11-24T20:00:00Z', model='gemini-3.8-flash-low'),
                call(4, 400, 0, 4, at='not a time'),
            ],
        )
        out = self.dir / 'out'
        main(['--agy-dir', str(self.root), '--out', str(out), '--tz', 'Asia/Shanghai'])
        days = read_tsv(out / 'days.tsv')
        self.assertEqual(
            [(d['day'], d['calls'], d['input'], d['cache_read'], d['output'], d['total_input']) for d in days],
            [
                ('', '1', '400', '0', '4', '400'),
                ('2026-11-24', '2', '300', '100', '3', '400'),
                ('2026-11-25', '1', '300', '300', '3', '600'),
            ],
        )
        models = read_tsv(out / 'day_models.tsv')
        self.assertEqual(
            [(m['day'], m['model'], m['model_base'], m['calls']) for m in models],
            [
                ('', 'gemini-4-neon-high', 'gemini-4-neon', '1'),
                ('2026-11-24', 'gemini-4-neon-high', 'gemini-4-neon', '2'),
                ('2026-11-25', 'gemini-3.8-flash-low', 'gemini-3.8-flash', '1'),
            ],
        )


def read_tsv(path: Path):
    lines = path.read_text().splitlines()
    header = lines[0].split('\t')
    return [dict(zip(header, line.split('\t'), strict=True)) for line in lines[1:]]


class Owners(Base):
    def test_parents_come_from_the_column_then_the_parents_table_then_the_raw_summary(self):
        write_state(
            self.root,
            [
                (P, '', 0, raw_summary()),
                (C, P, 1, raw_summary(X)),
                (G, '', 2, raw_summary(C)),
                (X, '', 1, raw_summary()),
            ],
            parents=[(C, X), (X, P)],
        )
        convs = read_root(self.root)
        self.assertEqual(
            {cid: (c.parent, c.parent_from) for cid, c in convs.items()},
            {P: (None, ''), C: (P, 'column'), G: (C, 'raw_summary'), X: (P, 'parents_table')},
        )

    def test_a_child_s_calls_count_once_in_its_root_owner(self):
        write_state(self.root, [(P, '', 0, None), (C, P, 1, None), (G, '', 2, raw_summary(C))])
        write_log(self.root, P, [call(1, 1_000, 0, 10), call(2, 100, 1_000, 20)])
        write_log(self.root, C, [call(1, 2_000, 0, 30)])
        write_log(self.root, G, [call(1, 3_000, 500, 40), call(2, 4_000, 0, 50, model='gemini-3.8-flash-low')])
        convs = read_root(self.root)
        self.assertEqual({cid: c.owner for cid, c in convs.items()}, {P: P, C: P, G: P})
        self.assertEqual(totals(convs[C]), (1, 2_000, 0, 30, 2_000), 'a child keeps its own tokens')
        out = self.dir / 'out'
        main(['--agy-dir', str(self.root), '--out', str(out), '--tz', 'UTC'])
        owners = read_tsv(out / 'owners.tsv')
        self.assertEqual(
            [
                (o['owner'], o['conversations'], o['calls'], o['input'], o['cache_read'], o['output'], o['total_input'])
                for o in owners
            ],
            [(P, '3', '5', '10100', '1500', '150', '11600')],
        )
        calls = read_tsv(out / 'calls.tsv')
        self.assertEqual(
            sorted((c['conversation'], c['step_index'], c['owner'], c['sub']) for c in calls)[:3],
            [(P, '1', P, '0'), (P, '2', P, '0'), (C, '1', P, '1')],
        )

    def test_a_loop_stops_where_the_walk_would_repeat_and_an_orphan_owns_itself(self):
        a, b, loop, orphan, chain = (f'aaaaaaa{i}-0000-4000-8000-000000000000' for i in range(5))
        write_state(
            self.root,
            [
                (a, b, 1, None),
                (b, a, 1, None),
                (loop, loop, 1, None),
                (orphan, 'not-known', 1, None),
                (chain, a, 2, None),
            ],
        )
        for cid in (a, b, loop, orphan, chain):
            write_log(self.root, cid, [call(1, 100, 0, 1)])
        convs = read_root(self.root)
        self.assertEqual(
            {cid: c.owner for cid, c in convs.items()},
            {a: b, b: a, loop: loop, orphan: orphan, chain: b},
        )
        out = self.dir / 'out'
        main(['--agy-dir', str(self.root), '--out', str(out), '--tz', 'UTC'])
        owners = read_tsv(out / 'owners.tsv')
        self.assertEqual(sum(int(o['calls']) for o in owners), 5, 'every call is in one owner only')
        summary = json.loads((out / 'summary.json').read_text())
        self.assertEqual(
            {k: summary['owners'][k] for k in ('on_loops', 'into_loops', 'orphans')},
            {'on_loops': 3, 'into_loops': 1, 'orphans': 1},
            'a, b and the self loop are on loops; the chain runs into one',
        )

    def test_rows_still_in_the_write_ahead_log_are_read(self):
        write_state(self.root, [(P, '', 0, None)])
        writer = sqlite3.connect(self.root / 'conversation_summaries.db')
        try:
            writer.execute('PRAGMA journal_mode=WAL')
            writer.execute('PRAGMA wal_autocheckpoint=0')
            writer.execute(
                'INSERT INTO conversation_summaries (conversation_id, parent_conversation_id) VALUES (?, ?)', (C, P)
            )
            writer.commit()
            self.assertGreater((self.root / 'conversation_summaries.db-wal').stat().st_size, 0)
            convs = read_root(self.root)
        finally:
            writer.close()
        self.assertEqual((convs[C].parent, convs[C].owner), (P, P))

    def test_a_parent_known_only_from_history_still_owns(self):
        # r1 (F1): history.jsonl gives a never-seen conversation a history-only row (sessions.md),
        # so it is known; a parent with only a log is not (next class)
        write_state(self.root, [(G, X, 1, None)])
        (self.root / 'history.jsonl').write_text(
            json.dumps({'display': 'x', 'timestamp': 1, 'workspace': '/w', 'conversationId': X}) + '\n'
        )
        convs = read_root(self.root)
        self.assertEqual((convs[G].owner, convs[X].row), (X, True))
        self.assertEqual(set(convs), {G, X})


def write_ledger(path: Path, *, conversations=(), responses=(), owners=(), hourly=(), turn=True):
    """An ASM agy ledger as usage-cache.md lays it out (conversations as sessions.md's v1)."""
    db = sqlite3.connect(path)
    db.execute(
        'CREATE TABLE conversations (source_root TEXT NOT NULL, id TEXT NOT NULL, facts TEXT NOT NULL DEFAULT "{}", '
        'PRIMARY KEY (source_root, id)) WITHOUT ROWID'
    )
    db.execute(
        'CREATE TABLE responses (conversation_id TEXT NOT NULL, step_index INTEGER NOT NULL, '
        + ('turn INTEGER, ' if turn else '')
        + 'ts INTEGER NOT NULL, model TEXT, input INTEGER NOT NULL, cache_read INTEGER NOT NULL, '
        'output INTEGER NOT NULL, seen_at INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (conversation_id, step_index)) '
        'WITHOUT ROWID'
    )
    db.execute(
        'CREATE TABLE owners (conversation_id TEXT PRIMARY KEY, owner_id TEXT NOT NULL, parent_id TEXT) WITHOUT ROWID'
    )
    db.execute(
        'CREATE TABLE usage_hourly (owner_id TEXT NOT NULL, hour INTEGER NOT NULL, model TEXT NOT NULL, '
        'sub INTEGER NOT NULL, responses INTEGER NOT NULL, input INTEGER NOT NULL, cache_read INTEGER NOT NULL, '
        'output INTEGER NOT NULL, PRIMARY KEY (owner_id, hour, model, sub)) WITHOUT ROWID'
    )
    db.executemany('INSERT INTO conversations (source_root, id) VALUES (?, ?)', conversations)
    cols = 'conversation_id, step_index, ' + ('turn, ' if turn else '') + 'ts, model, input, cache_read, output'
    db.executemany(
        f'INSERT INTO responses ({cols}) VALUES ({", ".join("?" * len(cols.split(", ")))})',
        [r if turn else r[:2] + r[3:] for r in responses],
    )
    db.executemany('INSERT INTO owners VALUES (?, ?, ?)', owners)
    db.executemany('INSERT INTO usage_hourly VALUES (?, ?, ?, ?, ?, ?, ?, ?)', hourly)
    db.commit()
    db.close()
    return path


class KnownRows(Base):
    """r1 (F1): a conversation is known exactly when ASM gives it a row (sessions.md's rules)."""

    def here(self):
        return str(self.root.resolve())

    def test_a_parent_with_only_a_log_has_no_row_so_its_child_owns_itself_and_its_calls_are_not_counted(self):
        write_state(self.root, [(C, P, 1, None)])
        write_log(self.root, P, [call(1, 10, 0, 1)])
        write_log(self.root, C, [call(1, 20, 0, 2)])
        convs = read_root(self.root)
        self.assertEqual((convs[P].row, convs[C].row), (False, True))
        self.assertEqual((convs[C].owner, convs[C].relation), (C, 'orphan'))
        out = self.dir / 'out'
        main(['--agy-dir', str(self.root), '--out', str(out), '--tz', 'UTC'])
        self.assertEqual([(c['conversation'], c['owner']) for c in read_tsv(out / 'calls.tsv')], [(C, C)])
        self.assertEqual([o['owner'] for o in read_tsv(out / 'owners.tsv')], [C])
        conv = {r['conversation']: r for r in read_tsv(out / 'conversations.tsv')}
        self.assertEqual(
            (conv[P]['row'], conv[P]['calls'], conv[P]['owner'], conv[P]['relation']), ('0', '1', '', 'no_row')
        )
        summary = json.loads((out / 'summary.json').read_text())
        self.assertEqual((summary['rows'], summary['rowless_with_calls'], summary['rowless_calls']), (1, 1, 1))
        self.assertEqual(summary['calls'], 1)

    def test_a_parent_asm_has_seen_under_this_root_owns_once_its_ledger_is_given(self):
        write_state(self.root, [(C, P, 1, None), (G, X, 1, None)])
        write_log(self.root, C, [call(1, 20, 0, 2)])
        ledger = write_ledger(self.dir / 'usage-ledger-agy.sqlite', conversations=[(self.here(), P), ('/else', X)])
        blind = read_root(self.root)
        self.assertEqual((blind[C].owner, blind[G].owner, P in blind), (C, G, False))
        seen = read_seen(ledger, self.root)
        convs = read_root(self.root, seen)
        self.assertEqual((convs[C].owner, convs[P].row, convs[P].relation), (P, True, 'root'))
        self.assertEqual((convs[G].owner, X in convs), (G, False), 'X was seen under another root')
        self.assertEqual(seen.other_roots, ['/else'])

    def test_a_conversation_agy_dropped_keeps_its_row_and_the_parent_asm_recorded(self):
        write_state(self.root, [(P, '', 0, None)])
        write_log(self.root, P, [call(1, 10, 0, 1)])
        write_log(self.root, C, [call(1, 20, 0, 2), call(2, 30, 20, 3)])
        ledger = write_ledger(
            self.dir / 'usage-ledger-agy.sqlite',
            conversations=[(self.here(), P), (self.here(), C)],
            owners=[(P, P, None), (C, P, P)],
        )
        convs = read_root(self.root, read_seen(ledger, self.root))
        self.assertEqual(
            (convs[C].row, convs[C].facts.listed, convs[C].parent, convs[C].parent_from, convs[C].owner),
            (True, False, P, 'ledger', P),
        )
        out = self.dir / 'out'
        main(['--agy-dir', str(self.root), '--out', str(out), '--tz', 'UTC', '--ledger', str(ledger)])
        owners = read_tsv(out / 'owners.tsv')
        self.assertEqual([(o['owner'], o['calls'], o['input']) for o in owners], [(P, '3', '60')])

    def test_without_a_readable_state_database_the_logs_make_rows(self):
        write_log(self.root, P, [call(1, 10, 0, 1)])
        write_log(self.root, C, [call(1, 20, 0, 2)])
        for state in ('missing', 'not a database', 'no table'):
            with self.subTest(state=state):
                path = self.root / 'conversation_summaries.db'
                path.unlink(missing_ok=True)
                if state == 'not a database':
                    path.write_bytes(b'not a database' * 300)
                elif state == 'no table':
                    sqlite3.connect(path).close()
                convs = read_root(self.root)
                self.assertEqual({cid: (c.row, c.owner) for cid, c in convs.items()}, {P: (True, P), C: (True, C)})
                self.assertTrue(convs.state.startswith('degraded'), convs.state)
        write_state(self.root, [(P, '', 0, None)])
        convs = read_root(self.root)
        self.assertEqual((convs.state, convs[P].row, convs[C].row), ('read', True, False))


class Rows(Base):
    """r1 (F4): what each ASM row, model group and hourly bucket should hold."""

    def make_root(self):
        # P owns C and, through C, G; C calls after P's last call (context is still P's own), P's
        # peak is not its last call, and G's cache read is unknown (it adds 0 to G's context)
        write_state(self.root, [(P, '', 0, None), (C, P, 1, None), (G, C, 2, None)])
        write_log(
            self.root,
            P,
            [
                user(0),
                call(1, 1_500, 0, 10, at='2026-11-24T10:00:00Z'),
                call(2, 100, 1_000, 20, at='2026-11-24T10:30:00Z'),
            ],
        )
        write_log(
            self.root,
            C,
            [
                call(1, 2_000, 0, 30, at='2026-11-24T10:59:59.999Z', model='gemini-3.8-flash-low'),
                call(2, 500, 2_000, 40, at='2026-11-24T11:00:00Z', model='gemini-3.8-flash-low'),
            ],
        )
        write_log(self.root, G, [call(1, 7, 0, 1, at='2026-11-24T11:00:00Z', model=None, drop=('cache_read_tokens',))])

    def test_a_row_sums_its_own_calls_and_those_it_owns_and_its_context_is_its_own_last_call(self):
        self.make_root()
        out = self.dir / 'out'
        main(['--agy-dir', str(self.root), '--out', str(out), '--tz', 'UTC'])
        rows = {r['conversation']: r for r in read_tsv(out / 'rows.tsv')}
        pick = ('usage_owner', 'calls', 'input', 'cache_read', 'output', 'total_input')
        pick += ('context_tokens', 'context_peak', 'context_model')
        self.assertEqual(
            {cid: tuple(r[k] for k in pick) for cid, r in rows.items()},
            {
                P: ('', '5', '4107', '3000', '101', '7107', '1100', '1500', 'gemini-4-neon-high'),
                C: (P, '2', '2500', '2000', '70', '4500', '2500', '2500', 'gemini-3.8-flash-low'),
                G: (P, '1', '7', '0', '1', '7', '7', '7', ''),
            },
        )
        groups = [
            (m['conversation'], m['model'], m['calls'], m['input'], m['output'])
            for m in read_tsv(out / 'row_models.tsv')
        ]
        self.assertEqual(
            groups,
            [
                (P, '', '1', '7', '1'),
                (P, 'gemini-3.8-flash-low', '2', '2500', '70'),
                (P, 'gemini-4-neon-high', '2', '1600', '30'),
                (C, 'gemini-3.8-flash-low', '2', '2500', '70'),
                (G, '', '1', '7', '1'),
            ],
        )

    def test_hourly_buckets_are_utc_hours_by_owner_model_and_sub(self):
        self.make_root()
        out = self.dir / 'out'
        main(['--agy-dir', str(self.root), '--out', str(out), '--tz', 'Asia/Kolkata'])
        h10 = ts_ms('2026-11-24T10:00:00Z') // 3_600_000
        self.assertEqual(
            [
                (h['owner'], h['hour'], h['start'], h['model'], h['sub'], h['calls'], h['input'])
                for h in read_tsv(out / 'hourly.tsv')
            ],
            [
                (P, str(h10), '2026-11-24T10:00:00Z', 'gemini-3.8-flash-low', '1', '1', '2000'),
                (P, str(h10), '2026-11-24T10:00:00Z', 'gemini-4-neon-high', '0', '2', '1600'),
                (P, str(h10 + 1), '2026-11-24T11:00:00Z', '', '1', '1', '7'),
                (P, str(h10 + 1), '2026-11-24T11:00:00Z', 'gemini-3.8-flash-low', '1', '1', '500'),
            ],
        )

    def test_conversations_on_a_loop_each_hold_their_own_calls_and_the_other_s(self):
        a, b = (f'aaaaaaa{i}-0000-4000-8000-000000000000' for i in range(2))
        write_state(self.root, [(a, b, 1, None), (b, a, 1, None)])
        write_log(self.root, a, [call(1, 100, 0, 1)])
        write_log(self.root, b, [call(1, 20, 0, 1)])
        out = self.dir / 'out'
        main(['--agy-dir', str(self.root), '--out', str(out), '--tz', 'UTC'])
        rows = {r['conversation']: (r['usage_owner'], r['calls'], r['input']) for r in read_tsv(out / 'rows.tsv')}
        self.assertEqual(rows, {a: (b, '2', '120'), b: (a, '2', '120')})


class Drops(Base):
    def main_log(self, records):
        write_state(self.root, [(P, '', 0, None)])
        write_log(self.root, P, records)
        return read_root(self.root)[P]

    def test_adjacent_main_calls_that_read_10k_or_more_less_are_drops_with_an_observation(self):
        conv = self.main_log(
            [
                user(0),
                call(1, 9, 50_000, 1),
                call(3, 9, 40_000, 1),  # exactly 10,000 less: a drop, same model
                call(5, 9, 30_001, 1),  # 9,999 less: not a drop
                call(7, 9, 10_000, 1, model='gemini-3.8-flash-low'),  # 20,001 less on another model
                user(8),
                call(9, 9, 0, 1, model='gemini-3.8-flash-medium'),  # same base model, other effort
                call(11, 9, 50_000, 1, model=None),
                call(13, 9, 0, 1),  # the call before it has no model: no switch to show
            ]
        )
        self.assertEqual(
            [(d.prev_step, d.step, d.turn, d.prev_cache_read, d.cache_read, d.dropped, d.reason) for d in conv.drops()],
            [
                (1, 3, 1, 50_000, 40_000, 10_000, 'unknown'),
                (5, 7, 1, 30_001, 10_000, 20_001, 'model_switch'),
                (7, 9, 2, 10_000, 0, 10_000, 'unknown'),
                (11, 13, 2, 50_000, 0, 50_000, 'unknown'),
            ],
        )
        self.assertEqual(conv.comparable(), 6)

    def test_calls_are_compared_in_step_order_not_file_order(self):
        conv = self.main_log([call(3, 9, 10_000, 1), call(1, 9, 40_000, 1), call(5, 9, 40_000, 1)])
        self.assertEqual([(d.prev_step, d.step, d.dropped) for d in conv.drops()], [(1, 3, 30_000)])

    def test_an_unknown_cache_read_is_not_compared_on_either_side(self):
        conv = self.main_log([call(1, 9, 40_000, 1), call(2, 9, 0, 1, drop=('cache_read_tokens',)), call(3, 9, 0, 1)])
        self.assertEqual((conv.drops(), conv.comparable()), ([], 0))

    def test_sub_conversations_are_not_diagnosed(self):
        write_state(self.root, [(P, '', 0, None), (C, P, 1, None), (G, '', 1, None)])
        for cid in (C, G):
            write_log(self.root, cid, [call(1, 9, 40_000, 1), call(2, 9, 0, 1)])
        convs = read_root(self.root)
        self.assertEqual([(convs[c].drops(), convs[c].comparable()) for c in (C, G)], [([], 0), ([], 0)])

    def test_zero_drops_and_no_calls_are_told_apart(self):
        write_state(self.root, [(P, '', 0, None), (C, '', 0, None)])
        write_log(self.root, P, [call(1, 9, 1_000, 1), call(2, 9, 2_000, 1)])
        out = self.dir / 'out'
        main(['--agy-dir', str(self.root), '--out', str(out), '--tz', 'UTC'])
        rows = {r['conversation']: r for r in read_tsv(out / 'conversations.tsv')}
        self.assertEqual((rows[P]['comparable'], rows[P]['drops']), ('1', '0'))
        self.assertEqual(
            (rows[C]['calls'], rows[C]['comparable'], rows[C]['drops'], rows[C]['log']), ('0', '0', '0', '')
        )
        self.assertEqual(read_tsv(out / 'drops.tsv'), [])


class Outputs(Base):
    def make_root(self):
        write_state(self.root, [(P, '', 0, None), (C, P, 1, None)])
        write_log(
            self.root, P, [user(0), call(1, 20_000, 0, 300), call(3, 3_000, 60_000, 100, at='2026-11-24T20:00:00Z')]
        )
        write_log(self.root, C, [call(1, 500, 0, 5, model=None)])
        return self.root

    def listing(self, root):
        return sorted((str(p.relative_to(root)), p.stat().st_size, p.stat().st_mtime_ns) for p in root.rglob('*'))

    def test_the_run_writes_its_tables_and_leaves_the_agy_root_as_it_was(self):
        root = self.make_root()
        before = self.listing(root)
        out = self.dir / 'out'
        self.assertEqual(main(['--agy-dir', str(root), '--out', str(out), '--tz', 'Asia/Shanghai']), 0)
        self.assertEqual(self.listing(root), before, 'nothing in the agy root was written')
        names = {p.name for p in out.iterdir()}
        self.assertEqual(
            names,
            {
                'calls.tsv',
                'conversations.tsv',
                'models.tsv',
                'owners.tsv',
                'days.tsv',
                'day_models.tsv',
                'drops.tsv',
                'rows.tsv',
                'row_models.tsv',
                'hourly.tsv',
                'summary.json',
            },
        )
        calls = read_tsv(out / 'calls.tsv')
        self.assertEqual(
            [
                (c['conversation'], c['step_index'], c['turn'], c['ts_ms'], c['day'], c['model'], c['total_input'])
                for c in calls
            ],
            [
                (P, '1', '1', '1795514400000', '2026-11-24', 'gemini-4-neon-high', '20000'),
                (P, '3', '1', '1795550400000', '2026-11-25', 'gemini-4-neon-high', '63000'),
                (C, '1', '', '1795514400000', '2026-11-24', '', '500'),
            ],
        )
        conv = {r['conversation']: r for r in read_tsv(out / 'conversations.tsv')}
        self.assertEqual(
            (conv[P]['models'], conv[P]['model_bases'], conv[P]['last_total_input'], conv[P]['peak_total_input']),
            ('gemini-4-neon-high=2', 'gemini-4-neon=2', '63000', '63000'),
        )
        self.assertEqual((conv[C]['owner'], conv[C]['subagent'], conv[C]['models']), (P, '1', '(unknown)=1'))
        models = read_tsv(out / 'models.tsv')
        self.assertEqual(
            [(m['conversation'], m['model'], m['calls'], m['input']) for m in models],
            [(P, 'gemini-4-neon-high', '2', '23000'), (C, '', '1', '500')],
        )
        summary = json.loads((out / 'summary.json').read_text())
        self.assertEqual(
            (summary['conversations'], summary['with_calls'], summary['calls'], summary['tokens']['total_input']),
            (2, 2, 3, 83_500),
        )
        self.assertEqual(summary['models'], {'gemini-4-neon-high': 2, '(unknown)': 1})


def priced(model, input_tokens, cache_read, output):
    return price(Call(P, 1, None, None, None, model, input_tokens, cache_read, output))


def amount(text):
    return Decimal(text) if text else Decimal(0)


class Prices(Base):
    def test_catalog_resolution(self):
        from expected_usage import catalog_rates

        short = dict(input=2, cache_read=1, output=4)
        long = dict(input=4, cache_read=2, output=8, above=100000)
        entries = dict(
            google=dict(
                pi=dict(
                    models={
                        'gemini-new': short,
                        'gemini-invalid': dict(short, tiers=[long]),
                        'gemini-4-neon': dict(short, input=300),
                    }
                ),
                backup=dict(models={'gemini-new': dict(short, output=8)}),
            ),
            anthropic=dict(pi=dict(models={'claude-new-20261222': dict(short, tiers=[long])})),
        )
        rates, tiers = catalog_rates(entries)
        self.assertEqual(rates['gemini-new'], (2, 1, 4))
        self.assertNotIn('gemini-invalid', rates)
        self.assertNotIn('gemini-4-neon', rates)
        self.assertEqual(tiers['claude-new'], (100000, (4, 2, 8)))

    """r2: Standard-tier estimates of each call, row, model group and 4:00 day. Rates are
    pricing.md §1's (agy-p3-research) and kb/refs/claude-api-pricing.md's, written out here again;
    decision 26: Carbon / Argon and 3.8 Flash at their raised prices only."""

    def run_main(self, tz='UTC'):
        out = self.dir / f'out-{tz.replace("/", "-")}'
        main(['--agy-dir', str(self.root), '--out', str(out), '--tz', tz])
        return out

    def test_each_part_of_a_call_is_priced_at_its_own_rate_per_million(self):
        rates = {  # input, cache read, output in USD per million tokens
            'gemini-4-neon-high': ('3', '0.15', '15'),
            'gemini-4-hydrogen-low': ('1.50', '0.075', '7.50'),
            'gemini-4-carbon-medium': ('4', '0.20', '20'),
            'gemini-4-argon-xhigh': ('4', '0.20', '20'),
            'gemini-3.8-flash-low': ('1.50', '0.15', '7.50'),
            'gemini-3.5-flash-lite': ('0.30', '0.03', '2.50'),
            'claude-opus-5-5-high': ('4', '0.20', '20'),
            'claude-sonnet-5-5-low': ('2', '0.10', '10'),
        }
        for model, (i, r, o) in rates.items():
            with self.subTest(model=model):
                self.assertEqual(priced(model, 1_000_000, 0, 0), (Decimal(i), 'priced'))
                self.assertEqual(priced(model, 0, 1_000_000, 0), (Decimal(r), 'priced'))
                self.assertEqual(priced(model, 0, 0, 1_000_000), (Decimal(o), 'priced'))

    def test_uncached_input_and_cache_reads_are_priced_apart(self):
        # 20,000 × $3 + 180,000 × $0.15 + 1,500 × $15 per million = $0.06 + $0.027 + $0.0225
        self.assertEqual(priced('gemini-4-neon-high', 20_000, 180_000, 1_500), (Decimal('0.1095'), 'priced'))
        write_state(self.root, [(P, '', 0, None)])
        write_log(self.root, P, [user(0), call(1, 20_000, 180_000, 1_500)])
        out = self.run_main()
        self.assertEqual([(c['cost_usd'], c['price']) for c in read_tsv(out / 'calls.tsv')], [('0.1095', 'priced')])
        row = read_tsv(out / 'rows.tsv')[0]
        self.assertEqual(
            (row['cost_usd'], row['cost_status'], row['unpriced_calls'], row['unpriced_models']),
            ('0.1095', 'all', '0', ''),
        )

    def test_the_raised_prices_apply_whatever_the_call_s_date(self):
        # flash: 1,000 × 1.50 + 10,000 × 0.15 + 100 × 7.50 = 3,750 millionths; carbon: 1,000 × 4 + 100 × 20
        write_state(self.root, [(P, '', 0, None)])
        flash = 'gemini-3.8-flash-low'
        write_log(
            self.root,
            P,
            [
                call(1, 1_000, 10_000, 100, model=flash, at='2026-11-18T10:00:00Z'),
                call(2, 1_000, 10_000, 100, model=flash, at='2027-01-02T10:00:00Z'),
                call(3, 1_000, 0, 100, model='gemini-4-carbon-medium', at='2026-11-20T10:00:00Z'),
            ],
        )
        calls = read_tsv(self.run_main() / 'calls.tsv')
        self.assertEqual([c['cost_usd'] for c in calls], ['0.00375', '0.00375', '0.006'])

    def test_a_row_of_priced_and_unpriced_models_shows_the_priced_part_and_counts_the_rest(self):
        write_state(self.root, [(P, '', 0, None), (C, '', 0, None), (G, '', 0, None), (X, '', 0, None)])
        oss = 'gpt-oss-120b-medium'
        write_log(
            self.root,
            P,
            [
                call(1, 1_000, 0, 100),  # Neon: 3,000 + 1,500 millionths
                call(2, 5_000, 0, 50, model=oss),
                call(3, 10, 0, 1, model=None),
                call(4, 2_000, 0, 0, model=oss),
            ],
        )
        write_log(self.root, C, [call(1, 5_000, 0, 50, model=oss)])
        write_log(self.root, G, [call(1, 1_000, 0, 100)])
        out = self.run_main()
        rows = {r['conversation']: r for r in read_tsv(out / 'rows.tsv')}
        pick = ('cost_usd', 'cost_status', 'priced_calls', 'partial_calls', 'unpriced_calls', 'unpriced_models')
        self.assertEqual(
            {cid: tuple(r[k] for k in pick) for cid, r in rows.items()},
            {
                P: ('0.0045', 'partial', '1', '0', '3', f'{oss}=2,(unknown)=1'),
                C: ('', 'none', '0', '0', '1', f'{oss}=1'),
                G: ('0.0045', 'all', '1', '0', '0', ''),
                X: ('', '', '0', '0', '0', ''),
            },
            'an unpriced part is no amount, not $0',
        )
        groups = [
            (m['model'], m['calls'], m['cost_usd'], m['unpriced_calls'])
            for m in read_tsv(out / 'row_models.tsv')
            if m['conversation'] == P
        ]
        self.assertEqual(groups, [('', '1', '', '1'), (NEON, '1', '0.0045', '0'), (oss, '2', '', '2')])
        cost = json.loads((out / 'summary.json').read_text())['cost']
        self.assertEqual(cost['cost_usd'], '0.009')
        self.assertEqual(cost['calls'], {'priced': 2, 'partial': 0, 'unpriced': 4})
        self.assertEqual(cost['unpriced_models'], {oss: 3, '(unknown)': 1})
        self.assertEqual(cost['rows'], {'all': 1, 'partial': 1, 'none': 1, 'no_calls': 1})
        self.assertEqual(
            cost['models'],
            {
                NEON: {
                    'model_base': 'gemini-4-neon',
                    'calls': 2,
                    'cost_usd': '0.009',
                    'partial_calls': 0,
                    'unpriced_calls': 0,
                    'window': 512_000,
                },
                oss: {
                    'model_base': 'gpt-oss-120b',
                    'calls': 3,
                    'cost_usd': None,
                    'partial_calls': 0,
                    'unpriced_calls': 3,
                    'window': 131_072,
                },
                '(unknown)': {
                    'model_base': None,
                    'calls': 1,
                    'cost_usd': None,
                    'partial_calls': 0,
                    'unpriced_calls': 1,
                    'window': None,
                },
            },
        )

    def test_claude_5_5_with_an_effort_suffix_is_priced_as_its_base_model(self):
        # Opus 5.5: 10,000 × 4 + 50,000 × 0.20 + 2,000 × 20 = 90,000 millionths; Sonnet 5.5 half of it
        self.assertEqual(priced('claude-opus-5-5-high', 10_000, 50_000, 2_000), (Decimal('0.09'), 'priced'))
        self.assertEqual(priced('claude-opus-5-5', 10_000, 50_000, 2_000), (Decimal('0.09'), 'priced'))
        self.assertEqual(priced('claude-sonnet-5-5-low', 10_000, 50_000, 2_000), (Decimal('0.045'), 'priced'))
        # no long-prompt tier for Opus / Sonnet 5.5: 900,000 of prompt at the standard rates
        self.assertEqual(priced('claude-opus-5-5-medium', 100_000, 800_000, 0), (Decimal('0.56'), 'priced'))
        self.assertEqual(priced('claude-opus-5-5-thinking', 10_000, 50_000, 2_000), (None, 'unpriced'))

    def test_claude_haiku_5_5_prices_a_prompt_over_100k_at_its_long_prompt_rates(self):
        # up to 100,000 of prompt (input + cache read) $0.10 / $0.01 / $0.50, over it $0.50 / $0.05 / $2.50
        self.assertEqual(priced('claude-haiku-5-5-medium', 0, 100_000, 1_000), (Decimal('0.0015'), 'priced'))
        self.assertEqual(priced('claude-haiku-5-5-medium', 1, 100_000, 1_000), (Decimal('0.0075005'), 'priced'))
        self.assertEqual(priced('claude-haiku-5-5', 100_001, 0, 0), (Decimal('0.0500005'), 'priced'))
        self.assertEqual(priced('claude-haiku-5-5-low', 1_000, None, 10), (None, 'unpriced'), 'its tier is unknown')

    def test_models_without_a_public_price_are_unpriced_not_free(self):
        for model in (
            'gpt-oss-120b-medium',
            'gpt-oss-120b',
            'gemini-pro-orchestrator',
            'gemini-pro-orchestrator-high',
            'gemini-4-hydrogen-sonar',
            'gemini-4-hydrogen-tiered-high',
            'gemini-4-hydrogen-tiered-xhigh',
            'gemini-4-neon-ultra',
            'gemini-4',
            None,
        ):
            with self.subTest(model=model):
                self.assertEqual(priced(model, 1_000, 1_000, 1_000), (None, 'unpriced'))
                self.assertEqual(priced(model, 0, 0, 0), (None, 'unpriced'))
        self.assertEqual(priced('gemini-4-hydrogen-high', 1_000_000, 0, 0), (Decimal('1.5'), 'priced'))
        self.assertEqual(priced(NEON, 0, 0, 0), (Decimal(0), 'priced'), 'a known zero is $0')

    def test_a_call_with_model_null_is_unpriced_and_has_no_window(self):
        write_state(self.root, [(P, '', 0, None)])
        write_log(self.root, P, [call(1, 1_000, 0, 10), call(2, 3_000, 9_000, 20, model=None)])
        out = self.run_main()
        self.assertEqual(
            [(c['model'], c['cost_usd'], c['price']) for c in read_tsv(out / 'calls.tsv')],
            [(NEON, '0.00315', 'priced'), ('', '', 'unpriced')],
        )
        row = read_tsv(out / 'rows.tsv')[0]
        pick = ('cost_usd', 'cost_status', 'unpriced_models', 'context_tokens', 'context_model', 'context_window')
        self.assertEqual(
            tuple(row[k] for k in (*pick, 'ctx_ratio')), ('0.00315', 'partial', '(unknown)=1', '12000', '', '', '')
        )
        self.assertIsNone(window(None))

    def test_only_agy_names_lose_an_effort_suffix(self):
        # decision 24: only agy ends a model name in an effort. Codex names such as gpt-6.1-codex-max are
        # whole names; this script reads agy alone, so it strips every name it meets, and the rule is
        # keyed by source so that it does not carry over to another source's names
        self.assertEqual(base_model('gpt-6.1-codex-max', source='codex'), 'gpt-6.1-codex-max')
        self.assertEqual(base_model('gpt-6.2-sol-high', source='codex'), 'gpt-6.2-sol-high')
        self.assertEqual(base_model('claude-opus-5-5-high', source='claude'), 'claude-opus-5-5-high')
        self.assertEqual(base_model('claude-opus-5-5-high', source='agy'), 'claude-opus-5-5')
        self.assertEqual(base_model('gpt-6.1-codex-max'), 'gpt-6.1-codex')
        self.assertEqual(priced('gpt-6.2-sol', 1_000, 0, 0), (None, 'unpriced'), 'agy has no Codex prices')

    def test_a_priced_model_with_an_unknown_count_is_priced_on_what_is_known(self):
        # Codex's rule (scripts/codex-usage/expected_price.py): the known parts, marked partial; with
        # nothing known to price it is no amount, never $0
        self.assertEqual(priced(NEON, 1_000, 1_000, None), (Decimal('0.00315'), 'partial'))
        self.assertEqual(priced(NEON, None, 0, 0), (None, 'unpriced'))
        write_state(self.root, [(P, '', 0, None)])
        write_log(self.root, P, [call(1, 1_000, 0, 100), call(2, 1_000, 1_000, 0, drop=('output_tokens',))])
        row = read_tsv(self.run_main() / 'rows.tsv')[0]
        pick = ('cost_usd', 'cost_status', 'priced_calls', 'partial_calls', 'unpriced_calls', 'unpriced_models')
        self.assertEqual(tuple(row[k] for k in pick), ('0.00765', 'partial', '1', '1', '0', ''))

    def test_a_row_s_estimate_includes_the_calls_of_the_conversations_it_owns(self):
        write_state(self.root, [(P, '', 0, None), (C, P, 1, None)])
        write_log(self.root, P, [call(1, 1_000, 0, 100)])
        write_log(self.root, C, [call(1, 1_000, 0, 0), call(2, 1, 0, 0, model='gemini-4-hydrogen-sonar')])
        out = self.run_main()
        rows = {r['conversation']: r for r in read_tsv(out / 'rows.tsv')}
        pick = ('cost_usd', 'cost_status', 'priced_calls', 'unpriced_calls', 'unpriced_models')
        self.assertEqual(
            {cid: tuple(r[k] for k in pick) for cid, r in rows.items()},
            {
                P: ('0.0075', 'partial', '2', '1', 'gemini-4-hydrogen-sonar=1'),
                C: ('0.003', 'partial', '1', '1', 'gemini-4-hydrogen-sonar=1'),
            },
        )
        groups = [(m['model'], m['cost_usd']) for m in read_tsv(out / 'row_models.tsv') if m['conversation'] == P]
        self.assertEqual(groups, [('gemini-4-hydrogen-sonar', ''), (NEON, '0.0075')])
        self.assertEqual(json.loads((out / 'summary.json').read_text())['cost']['cost_usd'], '0.0075', 'once each')

    def test_amounts_split_into_4am_days(self):
        write_state(self.root, [(P, '', 0, None)])
        write_log(
            self.root,
            P,
            [
                call(1, 1_000, 0, 0, at='2026-11-24T19:59:59Z'),  # 03:59:59 in Shanghai: 11-24, $0.003
                call(2, 0, 0, 1_000, at='2026-11-24T20:00:00Z'),  # 04:00: 11-25, $0.015
                call(3, 10, 0, 1, model=None, at='2026-11-24T20:30:00Z'),
                call(4, 10, 0, 1, model='gpt-oss-120b-medium', at='2026-11-26T05:00:00Z'),  # 13:00 on 11-26
            ],
        )
        out = self.run_main('Asia/Shanghai')
        days = [(d['day'], d['calls'], d['cost_usd'], d['unpriced_calls']) for d in read_tsv(out / 'days.tsv')]
        self.assertEqual(
            days, [('2026-11-24', '1', '0.003', '0'), ('2026-11-25', '2', '0.015', '1'), ('2026-11-26', '1', '', '1')]
        )
        models = [(m['day'], m['model'], m['cost_usd'], m['unpriced_calls']) for m in read_tsv(out / 'day_models.tsv')]
        self.assertEqual(
            models,
            [
                ('2026-11-24', NEON, '0.003', '0'),
                ('2026-11-25', '', '', '1'),
                ('2026-11-25', NEON, '0.015', '0'),
                ('2026-11-26', 'gpt-oss-120b-medium', '', '1'),
            ],
        )
        utc = [(d['day'], d['calls'], d['cost_usd']) for d in read_tsv(self.run_main('UTC') / 'days.tsv')]
        self.assertEqual(utc, [('2026-11-24', '3', '0.018'), ('2026-11-26', '1', '')])

    def test_estimates_add_up_the_same_across_calls_rows_groups_and_days(self):
        rng = random.Random(20261126)
        models = [NEON, 'gemini-3.8-flash-low', 'claude-haiku-5-5-medium', 'claude-opus-5-5-high']
        models += ['gpt-oss-120b-medium', None, 'gemini-4-hydrogen-tiered-high']
        ids = [f'{i:08x}-0000-4000-8000-000000000000' for i in range(6)]
        parents = {ids[3]: ids[0], ids[4]: ids[3], ids[5]: ids[1]}
        lo = ts_ms('2026-11-24T00:00:00Z')
        tokens = lambda: None if rng.random() < 0.1 else rng.randrange(0, 300_000)  # noqa: E731
        for run in range(20):
            root = self.dir / f'agy-{run}'
            write_state(root, [(cid, parents.get(cid, ''), int(cid in parents), None) for cid in ids])
            for cid in ids:
                records = []
                for step in range(rng.randrange(0, 12)):
                    at = datetime.fromtimestamp((lo + rng.randrange(0, 3 * 86_400_000)) / 1000, timezone.utc)
                    stamp = at.strftime('%Y-%m-%dT%H:%M:%S.%f')[:-3] + 'Z'
                    records.append(call(step, tokens(), tokens(), tokens(), model=rng.choice(models), at=stamp))
                write_log(root, cid, records)
            out = self.dir / f'out-{run}'
            main(['--agy-dir', str(root), '--out', str(out), '--tz', 'Asia/Shanghai'])
            calls = read_tsv(out / 'calls.tsv')
            total = sum(amount(c['cost_usd']) for c in calls)
            unpriced = sum(c['cost_usd'] == '' for c in calls)
            for table in ('days', 'day_models'):
                rows = read_tsv(out / f'{table}.tsv')
                self.assertEqual(sum(amount(r['cost_usd']) for r in rows), total, table)
                self.assertEqual(sum(int(r['unpriced_calls']) for r in rows), unpriced, table)
            rows = read_tsv(out / 'rows.tsv')
            owners = [r for r in rows if not r['usage_owner']]
            self.assertEqual(sum(amount(r['cost_usd']) for r in owners), total, 'each call in one owner row')
            self.assertEqual(sum(int(r['unpriced_calls']) for r in owners), unpriced)
            groups = read_tsv(out / 'row_models.tsv')
            for r in rows:
                mine = [g for g in groups if g['conversation'] == r['conversation']]
                self.assertEqual(sum(amount(g['cost_usd']) for g in mine), amount(r['cost_usd']))
                with_amount = int(r['priced_calls']) + int(r['partial_calls'])
                self.assertEqual(r['cost_usd'] == '', with_amount == 0, 'no amount only when nothing was priced')
                self.assertEqual(with_amount + int(r['unpriced_calls']), int(r['calls']))
            for g in groups:
                if g['cost_usd'] == '':
                    self.assertEqual(g['unpriced_calls'], g['calls'], 'a group without an amount priced nothing')
            summary = json.loads((out / 'summary.json').read_text())['cost']
            self.assertEqual(amount(summary['cost_usd']), total)
            self.assertEqual(sum(m['calls'] for m in summary['models'].values()), len(calls))

    def test_doubling_every_count_doubles_the_estimate_of_a_model_without_tiers(self):
        rng = random.Random(26)
        for _ in range(500):
            model = rng.choice([NEON, 'gemini-4-carbon-low', 'gemini-3.8-flash-high', 'claude-sonnet-5-5-max'])
            counts = [rng.randrange(0, 10**9) for _ in range(3)]
            usd, status = priced(model, *counts)
            self.assertEqual(priced(model, *(2 * n for n in counts)), (2 * usd, status))
            self.assertEqual(
                sum(priced(model, *(n if i == j else 0 for j, n in enumerate(counts)))[0] for i in range(3)), usd
            )


class Contexts(Base):
    """r2: Ctx is the last own call's input + cache read over its model's window (usage-cache.md §2)."""

    def test_windows_are_agy_s_own_for_neon_and_flash_the_public_ones_else_and_unknown_otherwise(self):
        windows = {
            NEON: 512_000,  # decision 24
            'gemini-4-neon': 512_000,
            'gemini-4-hydrogen-low': 1_048_576,
            'gemini-4-carbon-medium': 1_048_576,
            'gemini-4-argon-high': 1_048_576,
            'gemini-3.8-flash-low': 256_000,  # r3, decision 29: agy's gen_metadata, not the API's 1,048,576
            'claude-opus-5-5-high': 1_000_000,
            'claude-sonnet-5-5-low': 1_000_000,
            'gpt-oss-120b-medium': 131_072,  # a window without a price
            'claude-haiku-5-5-low': None,  # a price without a window
            'gemini-3.5-flash-lite': None,
            'gemini-4-hydrogen-tiered-high': None,
            'gemini-4-hydrogen-sonar': None,
            'gemini-pro-orchestrator': None,
            None: None,
        }
        self.assertEqual({m: window(m) for m in windows}, windows)

    def test_a_row_s_ratio_is_its_own_last_call_over_that_call_s_model_window(self):
        write_state(self.root, [(P, '', 0, None), (C, P, 1, None), (G, '', 0, None), (X, '', 0, None)])
        write_log(self.root, P, [call(1, 6_000, 300_000, 10), call(2, 2_000, 254_000, 10)])
        write_log(self.root, C, [call(1, 65_536, 0, 1, model='gpt-oss-120b-medium')])
        write_log(self.root, G, [call(1, 500_000, 0, 1), call(2, 4_000, 60_000, 1, model='gemini-3.8-flash-low')])
        write_log(self.root, X, [call(1, 7, 0, 1, model=None)])
        out = self.dir / 'out'
        main(['--agy-dir', str(self.root), '--out', str(out), '--tz', 'UTC'])
        pick = ('context_tokens', 'context_peak', 'context_model', 'context_window', 'ctx_ratio')
        rows = {r['conversation']: tuple(r[k] for k in pick) for r in read_tsv(out / 'rows.tsv')}
        self.assertEqual(
            rows,
            {
                P: ('256000', '306000', NEON, '512000', '0.500000'),
                C: ('65536', '65536', 'gpt-oss-120b-medium', '131072', '0.500000'),
                G: ('64000', '500000', 'gemini-3.8-flash-low', '256000', '0.250000'),
                X: ('7', '7', '', '', ''),
            },
        )
        self.assertEqual(json.loads((out / 'summary.json').read_text())['cost']['rows_with_ctx_ratio'], 3)


def found(checks):
    """(check, conversation, key, field) of every difference the checks report."""
    return {(c.name, *d[:3]) for c in checks for d in c.diffs}


T10, T1930, T20 = 1_795_514_400_000, 1_795_548_600_000, 1_795_550_400_000  # 2026-11-24 10:00, 19:30, 20:00 UTC
H10, H19, H20 = 498_754, 498_763, 498_764  # those times // 3,600,000
NEON = 'gemini-4-neon-high'


class Comparisons(Base):
    """P owns C; C's call is at 04:00 Shanghai, the next usage day there."""

    def make_root(self, ledger=None):
        write_state(self.root, [(P, '', 0, None), (C, P, 1, None)])
        write_log(
            self.root,
            P,
            [user(0), call(1, 100, 0, 10, at='2026-11-24T10:00:00Z'), call(2, 50, 100, 5, at='2026-11-24T19:30:00Z')],
        )
        write_log(self.root, C, [call(1, 70, 0, 7, model=None, at='2026-11-24T20:00:00Z')])
        return read_root(self.root, read_seen(ledger, self.root) if ledger else None)

    RESPONSES = [
        (P, 1, 1, T10, NEON, 100, 0, 10),
        (P, 2, 1, T1930, NEON, 50, 100, 5),
        (C, 1, None, T20, None, 70, 0, 7),
    ]
    OWNERS = [(P, P, None), (C, P, P)]
    HOURLY = [(P, H10, NEON, 0, 1, 100, 0, 10), (P, H19, NEON, 0, 1, 50, 100, 5), (P, H20, '', 1, 1, 70, 0, 7)]

    def ledger(self, name='usage-ledger-agy.sqlite', **tables):
        here = str(self.root.resolve())
        tables = {'responses': self.RESPONSES, 'owners': self.OWNERS, 'hourly': self.HOURLY} | tables
        return write_ledger(self.dir / name, conversations=[(here, P), (here, C)], **tables)

    def test_a_ledger_that_matches_has_no_differences_and_one_that_differs_says_why(self):
        convs = self.make_root()
        checks = compare_ledger(convs, self.ledger(), self.root, SHANGHAI)
        self.assertEqual(found(checks), set())
        self.assertEqual(
            {c.name: c.compared for c in checks},
            {'ledger.responses': 3, 'ledger.owners': 2, 'ledger.usage_hourly': 3, 'ledger.days': 2},
        )
        bad = [
            (P, 1, 1, T10, NEON, 100, 10, 10),
            (C, 1, None, T20 + 1, 'x', 70, 0, 7),
            (X, 4, None, T10, None, 1, 1, 1),
        ]
        checks = compare_ledger(
            convs, self.ledger('bad.sqlite', responses=bad, owners=[(P, P, None), (C, C, None)]), self.root, SHANGHAI
        )
        self.assertEqual(
            found(checks),
            {
                ('ledger.responses', P, 1, 'cache_read'),
                ('ledger.responses', P, 2, 'missing'),
                ('ledger.responses', C, 1, 'ts'),
                ('ledger.responses', C, 1, 'model'),
                ('ledger.responses', X, 4, 'extra'),
                ('ledger.owners', C, None, 'owner'),
            },
        )
        self.assertEqual(sum(len(c.diffs) for c in checks), 6)

    def test_the_ledger_s_turn_is_compared_when_it_keeps_one(self):
        # r1 (F2): the index restores agy_calls.turn from the ledger
        convs = self.make_root()
        turns = [(P, 1, 1, T10, NEON, 100, 0, 10), (P, 2, 2, T1930, NEON, 50, 100, 5), (C, 1, 1, T20, None, 70, 0, 7)]
        checks = compare_ledger(convs, self.ledger(responses=turns), self.root, SHANGHAI)
        self.assertEqual(found(checks), {('ledger.responses', P, 2, 'turn'), ('ledger.responses', C, 1, 'turn')})
        checks = compare_ledger(convs, self.ledger('no-turn.sqlite', turn=False), self.root, SHANGHAI)
        self.assertEqual(found(checks), set())

    def test_a_count_asm_could_not_take_is_expected_as_0_in_its_not_null_columns(self):
        # r1 (F3): past 1 << 40 a count is unknown, and ASM keeps an unknown count as 0
        write_state(self.root, [(P, '', 0, None)])
        write_log(self.root, P, [call(1, 2**40 + 1, 5, 9, at='2026-11-24T10:00:00Z')])
        convs = read_root(self.root)
        hourly = [(P, H10, NEON, 0, 1, 0, 5, 9)]
        here = str(self.root.resolve())
        for stored, differs in ((0, set()), (2**40 + 1, {('ledger.responses', P, 1, 'input')})):
            with self.subTest(stored=stored):
                path = write_ledger(
                    self.dir / f'cap-{stored}.sqlite',
                    conversations=[(here, P)],
                    responses=[(P, 1, None, T10, NEON, stored, 5, 9)],
                    owners=[(P, P, None)],
                    hourly=hourly,
                )
                self.assertEqual(found(compare_ledger(convs, path, self.root, SHANGHAI)), differs)

    def test_a_call_without_a_time_is_not_compared_on_ts_and_is_in_no_bucket(self):
        write_state(self.root, [(P, '', 0, None)])
        write_log(self.root, P, [call(1, 10, 0, 1, at='not a time')])
        convs = read_root(self.root)
        here = str(self.root.resolve())
        tables = {
            'conversations': [(here, P)],
            'responses': [(P, 1, None, 0, NEON, 10, 0, 1)],
            'owners': [(P, P, None)],
        }
        self.assertEqual(found(compare_ledger(convs, write_ledger(self.dir / 'a.sqlite', **tables), self.root)), set())
        bucketed = write_ledger(self.dir / 'b.sqlite', hourly=[(P, 0, NEON, 0, 1, 10, 0, 1)], **tables)
        self.assertEqual(
            found(compare_ledger(convs, bucketed, self.root)),
            {('ledger.usage_hourly', P, f'0 {NEON} 0', 'extra'), ('ledger.days', None, '1969-12-31', 'extra')},
            'where ASM files a call without a time shows as extra',
        )

    def test_hourly_buckets_and_4am_days_are_compared_by_owner_hour_model_and_sub(self):
        convs = self.make_root()
        moved = [(P, H10, NEON, 0, 1, 100, 0, 10), (P, H19, NEON, 0, 1, 50, 100, 5), (P, H19, '', 1, 1, 70, 0, 7)]
        checks = compare_ledger(convs, self.ledger(hourly=moved), self.root, SHANGHAI)
        self.assertEqual(
            found(checks),
            {
                ('ledger.usage_hourly', P, f'{H20} (unknown) 1', 'missing'),
                ('ledger.usage_hourly', P, f'{H19} (unknown) 1', 'extra'),
                ('ledger.days', None, '2026-11-24', 'calls'),
                ('ledger.days', None, '2026-11-24', 'input'),
                ('ledger.days', None, '2026-11-24', 'output'),
                ('ledger.days', None, '2026-11-25', 'missing'),
            },
        )
        counted = [(P, H10, NEON, 0, 1, 100, 0, 10), (P, H19, NEON, 0, 2, 50, 100, 5), (P, H20, '', 0, 1, 70, 0, 7)]
        checks = compare_ledger(convs, self.ledger('counted.sqlite', hourly=counted), self.root, SHANGHAI)
        self.assertEqual(
            found(checks),
            {
                ('ledger.usage_hourly', P, f'{H19} {NEON} 0', 'responses'),
                ('ledger.usage_hourly', P, f'{H20} (unknown) 1', 'missing'),
                ('ledger.usage_hourly', P, f'{H20} (unknown) 0', 'extra'),
                ('ledger.days', None, '2026-11-24', 'calls'),
            },
        )

    def test_a_ledger_of_several_roots_is_compared_on_this_root_only(self):
        convs = self.make_root()
        path = self.dir / 'roots.sqlite'
        db = sqlite3.connect(path)
        db.execute(
            'CREATE TABLE responses (source_root TEXT, conversation_id TEXT, step_index INTEGER, ts INTEGER, '
            'model TEXT, input INTEGER, cache_read INTEGER, output INTEGER)'
        )
        here = str(self.root.resolve())
        db.executemany(
            'INSERT INTO responses VALUES (?, ?, ?, ?, ?, ?, ?, ?)',
            [
                (here, P, 1, T10, NEON, 100, 0, 10),
                (here, P, 2, T1930, NEON, 50, 100, 5),
                (here, C, 1, T20, None, 70, 0, 7),
                ('/elsewhere', X, 1, T10, None, 1, 1, 1),
            ],
        )
        db.commit()
        db.close()
        checks = compare_ledger(convs, path, self.root, SHANGHAI)
        self.assertEqual(found(checks), set())
        self.assertEqual([c.name for c in checks if c.note], ['ledger.owners', 'ledger.usage_hourly', 'ledger.days'])

    def index(self, name='index.sqlite', *, sessions=None, groups=None, calls=None, full=True, group_cost=True):
        """An ASM index's agy parts: sessions (row totals, context and estimate), session_model_usage, agy_calls.
        A sessions or groups tuple may stop before the estimate columns (left NULL / '[]')."""
        path = self.dir / name
        db = sqlite3.connect(path)
        usage = (
            ', tokens_in INTEGER, tokens_out INTEGER, tokens_cache_read INTEGER, tokens_cache_write INTEGER, '
            'context_tokens INTEGER, context_peak INTEGER, context_model TEXT, cost_usd REAL, '
            "unpriced_models TEXT NOT NULL DEFAULT '[]'"
        )
        db.execute(
            'CREATE TABLE sessions (id TEXT PRIMARY KEY, provider TEXT, native_id TEXT, usage_owner TEXT'
            + (usage if full else '')
            + ')'
        )
        db.execute(
            'CREATE TABLE session_model_usage (session_id TEXT NOT NULL, model TEXT NOT NULL, fast INTEGER NOT NULL, '
            'long_prompt INTEGER NOT NULL, responses INTEGER NOT NULL, input INTEGER NOT NULL, '
            'cache_write_5m INTEGER NOT NULL DEFAULT 0, cache_write_1h INTEGER NOT NULL DEFAULT 0, '
            'cache_read INTEGER NOT NULL, output INTEGER NOT NULL, web_search INTEGER NOT NULL DEFAULT 0'
            + (', cost_usd REAL' if group_cost else '')
            + ', PRIMARY KEY (session_id, model, fast, long_prompt))'
        )
        db.execute(
            'CREATE TABLE agy_calls (session_id TEXT NOT NULL, step_index INTEGER NOT NULL, turn INTEGER, ts INTEGER NOT NULL, '
            'model TEXT, input INTEGER NOT NULL, cache_read INTEGER NOT NULL, output INTEGER NOT NULL, PRIMARY KEY (session_id, step_index))'
        )
        if sessions is None:
            # r2: P's Neon calls cost 450 + 240 millionths; C's call has no model, so both rows list ''
            sessions = [
                (f'agy:{P}', 'agy', P, None, 220, 22, 100, 0, 150, 150, NEON, 0.00069, '[""]'),
                (f'agy:{C}', 'agy', C, f'agy:{P}', 70, 7, 0, 0, 70, 70, None, None, '[""]'),
                (P, 'claude', P, None, 9, 9, 9, 9, 9, 9, 'claude-opus-5-5', 1.0, '[]'),
            ]
        names = ['id', 'provider', 'native_id', 'usage_owner', 'tokens_in', 'tokens_out', 'tokens_cache_read']
        names += [
            'tokens_cache_write',
            'context_tokens',
            'context_peak',
            'context_model',
            'cost_usd',
            'unpriced_models',
        ]
        width = 13 if full else 4
        for s in sessions:
            s = s[:width]
            db.execute(f'INSERT INTO sessions ({", ".join(names[: len(s)])}) VALUES ({", ".join("?" * len(s))})', s)
        if groups is None:
            groups = [
                (f'agy:{P}', NEON, 0, 0, 1, 100, 0, 10, 0.00045),
                (f'agy:{P}', NEON, 0, 1, 1, 50, 100, 5, 0.00024),
                (f'agy:{P}', '', 0, 0, 1, 70, 0, 7, None),
                (f'agy:{C}', '', 0, 0, 1, 70, 0, 7, None),
                (P, 'claude-opus-5-5', 0, 0, 1, 9, 9, 9, 1.0),
            ]
        names = ['session_id', 'model', 'fast', 'long_prompt', 'responses', 'input', 'cache_read', 'output', 'cost_usd']
        for g in groups:
            g = g[: 9 if group_cost else 8]
            db.execute(
                f'INSERT INTO session_model_usage ({", ".join(names[: len(g)])}) VALUES ({", ".join("?" * len(g))})', g
            )
        if calls is None:
            calls = [
                (f'agy:{P}', 1, 1, T10, NEON, 100, 0, 10),
                (f'agy:{P}', 2, 1, T1930, NEON, 50, 100, 5),
                (f'agy:{C}', 1, None, T20, None, 70, 0, 7),
            ]
        db.executemany('INSERT INTO agy_calls VALUES (?, ?, ?, ?, ?, ?, ?, ?)', calls)
        db.commit()
        db.close()
        return path

    def test_an_index_s_calls_and_owners_are_compared_by_row_key(self):
        convs = self.make_root()
        calls = [
            (f'agy:{P}', 1, 1, T10, NEON, 100, 0, 10),
            (f'agy:{P}', 2, 2, T1930, NEON, 50, 100, 5),
            (f'agy:{C}', 1, None, T20, None, 70, 0, 7),
        ]
        checks = compare_index(convs, self.index(calls=calls, full=False))
        self.assertEqual(found(checks), {('index.agy_calls', P, 2, 'turn')})
        self.assertIn('tokens_in', next(c.note for c in checks if c.name == 'index.sessions'))

    def test_an_index_s_rows_hold_their_totals_context_owner_and_model_groups(self):
        # r1 (F4): the row's tokens and calls are its own and its subagents'; context is its own last call
        convs = self.make_root()
        checks = compare_index(convs, self.index())
        self.assertEqual(found(checks), set())
        self.assertEqual(
            {c.name: c.compared for c in checks},
            {'index.agy_calls': 3, 'index.rows': 2, 'index.sessions': 2, 'index.session_model_usage': 3},
        )
        sessions = [
            (f'agy:{P}', 'agy', P, None, 150, 22, 100, 0, 100, 150, NEON),
            (f'agy:{C}', 'agy', C, None, 70, 7, 0, 3, 70, 70, 'x'),
            (f'agy:{X}', 'agy', X, None, 0, 0, 0, 0, None, None, None),
        ]
        groups = [
            (f'agy:{P}', NEON, 0, 0, 2, 150, 100, 15),
            (f'agy:{P}', '', 0, 0, 2, 70, 0, 7),
            (f'agy:{C}', '', 0, 0, 1, 70, 0, 7),
        ]
        checks = compare_index(convs, self.index('bad.sqlite', sessions=sessions, groups=groups))
        self.assertEqual(
            found(checks),
            {
                ('index.rows', X, None, 'extra'),
                ('index.sessions', P, None, 'tokens_in'),
                ('index.sessions', P, None, 'calls'),
                ('index.sessions', P, None, 'context_tokens'),
                ('index.sessions', C, None, 'usage_owner'),
                ('index.sessions', C, None, 'tokens_cache_write'),
                ('index.sessions', C, None, 'context_model'),
                ('index.session_model_usage', P, '(unknown)', 'responses'),
            },
        )

    def test_comparing_writes_one_line_per_difference_and_exits_1(self):
        self.make_root()
        out = self.dir / 'out'
        ledger, index = self.ledger(), self.index()
        args = ['--agy-dir', str(self.root), '--out', str(out), '--tz', 'Asia/Shanghai']
        self.assertEqual(main([*args, '--ledger', str(ledger), '--index', str(index)]), 0)
        self.assertEqual(read_tsv(out / 'comparison.tsv'), [])
        report = (out / 'comparison.md').read_text()
        self.assertIn('| ledger.usage_hourly | 3 | 0 |', report)
        bad = self.index('bad.sqlite', calls=[(f'agy:{P}', 1, 1, T10, NEON, 100, 0, 10)])
        self.assertEqual(main([*args, '--index', str(bad)]), 1)
        self.assertEqual(
            [(d['check'], d['conversation'], d['key'], d['field']) for d in read_tsv(out / 'comparison.tsv')],
            [('index.agy_calls', P, '2', 'missing'), ('index.agy_calls', C, '1', 'missing')],
        )

    def test_a_wal_ledger_and_index_closed_without_their_shm_are_read_without_writing_beside_them(self):
        # r4: SQLite 3.51 will not open such a database with mode=ro ('unable to open database file');
        # 3.50 opens it but leaves -wal / -shm beside ASM's files, and cannot in a read-only folder
        self.make_root()
        for writable in (True, False):
            with self.subTest(writable=writable):
                folder = self.dir / f'asm-{writable}'
                folder.mkdir()
                ledger = self.ledger(f'{folder.name}/usage-ledger-agy.sqlite')
                index = self.index(f'{folder.name}/index.sqlite')
                for path in (ledger, index):
                    db = sqlite3.connect(path)
                    db.execute('PRAGMA journal_mode=WAL')
                    db.execute('PRAGMA wal_checkpoint(TRUNCATE)')
                    db.close()
                    for suffix in ('-wal', '-shm'):  # a build that keeps them on close (persistent WAL)
                        Path(f'{path}{suffix}').unlink(missing_ok=True)
                    self.assertEqual(path.read_bytes()[18:20], b'\x02\x02', 'a WAL database')
                names = sorted(p.name for p in folder.iterdir())
                folder.chmod(0o755 if writable else 0o555)
                try:
                    convs = read_root(self.root, read_seen(ledger, self.root))
                    checks = compare_ledger(convs, ledger, self.root, SHANGHAI) + compare_index(convs, index)
                    checks += compare_prices(convs, index)
                finally:
                    folder.chmod(0o755)
                self.assertEqual(found(checks), set())
                self.assertEqual(sorted(p.name for p in folder.iterdir()), names, 'nothing written beside them')

    def test_an_index_s_estimates_and_unpriced_models_are_compared_per_row_and_model_group(self):
        # r2: the three checks for agy-p3-price; groups are summed over fast and long_prompt
        convs = self.make_root()
        checks = compare_prices(convs, self.index())
        self.assertEqual(found(checks), set())
        self.assertEqual(
            {c.name: c.compared for c in checks},
            {
                'index.sessions.cost_usd': 2,
                'index.sessions.unpriced_models': 2,
                'index.session_model_usage.cost_usd': 3,
            },
        )
        sessions = [
            (f'agy:{P}', 'agy', P, None, 220, 22, 100, 0, 150, 150, NEON, 0.00069, f'["", "{NEON}"]'),
            (f'agy:{C}', 'agy', C, f'agy:{P}', 70, 7, 0, 0, 70, 70, None, 0.0, '[]'),
        ]
        groups = [
            (f'agy:{P}', NEON, 0, 0, 1, 100, 0, 10, 0.00045),
            (f'agy:{P}', NEON, 0, 1, 1, 50, 100, 5, None),
            (f'agy:{P}', '', 0, 0, 1, 70, 0, 7, 0.0),
            (f'agy:{C}', '', 0, 0, 1, 70, 0, 7, None),
        ]
        checks = compare_prices(convs, self.index('bad.sqlite', sessions=sessions, groups=groups))
        self.assertEqual(
            found(checks),
            {
                ('index.sessions.unpriced_models', P, None, 'unpriced_models'),
                ('index.sessions.cost_usd', C, None, 'cost_usd'),
                ('index.sessions.unpriced_models', C, None, 'unpriced_models'),
                ('index.session_model_usage.cost_usd', P, NEON, 'cost_usd'),
                ('index.session_model_usage.cost_usd', P, '(unknown)', 'cost_usd'),
            },
            'an unpriced row or group stored as $0 differs from no amount',
        )

    def test_amounts_within_a_billionth_of_a_dollar_are_equal_and_unpriced_models_are_a_set(self):
        convs = self.make_root()
        for stored, same in ((0.00069 + 9e-10, True), (0.00069 - 9e-10, True), (0.00069 + 1.1e-9, False)):
            with self.subTest(stored=stored):
                sessions = [(f'agy:{P}', 'agy', P, None, 220, 22, 100, 0, 150, 150, NEON, stored, '[""]')]
                checks = compare_prices(convs, self.index(f'{stored}.sqlite', sessions=sessions))
                self.assertEqual(found(checks) == set(), same)
        root = self.dir / 'two'
        write_state(root, [(P, '', 0, None)])
        write_log(root, P, [call(1, 10, 0, 1, model='gpt-oss-120b-medium'), call(2, 10, 0, 1, model=None)])
        convs = read_root(root)
        for stored, same in (
            ('["gpt-oss-120b-medium", ""]', True),
            ('["", "gpt-oss-120b-medium", ""]', True),
            ('["", "gpt-oss-120b"]', False),
            ('["gpt-oss-120b-medium"]', False),
            ('gpt-oss-120b-medium', False),
        ):
            with self.subTest(stored=stored):
                sessions = [(f'agy:{P}', 'agy', P, None, 20, 2, 0, 0, 10, 10, None, None, stored)]
                checks = compare_prices(convs, self.index(f'{len(stored)}.sqlite', sessions=sessions, groups=[]))
                self.assertEqual(found(checks) == set(), same)

    def test_an_index_without_the_estimate_columns_says_so(self):
        convs = self.make_root()
        notes = {c.name: c.note for c in compare_prices(convs, self.index(full=False, group_cost=False))}
        self.assertEqual(
            set(notes),
            {'index.sessions.cost_usd', 'index.sessions.unpriced_models'} | {'index.session_model_usage.cost_usd'},
        )
        self.assertTrue(all(notes.values()), notes)
        out = self.dir / 'out'
        index = self.index('partial.sqlite', group_cost=False)
        args = ['--agy-dir', str(self.root), '--out', str(out), '--tz', 'UTC', '--index', str(index)]
        self.assertEqual(main(args), 1, 'a check that could not run fails the comparison')
        self.assertIn('no column session_model_usage.cost_usd', (out / 'comparison.md').read_text())


if __name__ == '__main__':
    unittest.main()
