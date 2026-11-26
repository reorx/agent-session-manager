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
from pathlib import Path
from zoneinfo import ZoneInfo

from expected_usage import (
    EFFORTS,
    base_model,
    compare_index,
    compare_ledger,
    day_start_ms,
    main,
    read_log,
    read_root,
    ts_ms,
    usage_day,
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

    def test_a_parent_known_only_from_its_log_or_history_still_owns(self):
        write_state(self.root, [(C, P, 1, None), (G, X, 1, None)])
        write_log(self.root, P, [call(1, 1, 0, 1)])
        (self.root / 'history.jsonl').write_text(
            json.dumps({'display': 'x', 'timestamp': 1, 'workspace': '/w', 'conversationId': X}) + '\n'
        )
        convs = read_root(self.root)
        self.assertEqual((convs[C].owner, convs[G].owner), (P, X))
        self.assertEqual(set(convs), {P, C, G, X})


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


class Comparisons(Base):
    def make_root(self):
        write_state(self.root, [(P, '', 0, None), (C, P, 1, None)])
        write_log(self.root, P, [user(0), call(1, 100, 0, 10), call(2, 50, 100, 5)])
        write_log(self.root, C, [call(1, 70, 0, 7, model=None)])
        return read_root(self.root)

    def ledger(self, responses, owners):
        path = self.dir / 'usage-ledger-agy.sqlite'
        db = sqlite3.connect(path)
        db.execute(
            'CREATE TABLE responses (conversation_id TEXT NOT NULL, step_index INTEGER NOT NULL, ts INTEGER NOT NULL, '
            'model TEXT, input INTEGER NOT NULL, cache_read INTEGER NOT NULL, output INTEGER NOT NULL, '
            'seen_at INTEGER NOT NULL, PRIMARY KEY (conversation_id, step_index)) WITHOUT ROWID'
        )
        db.execute(
            'CREATE TABLE owners (conversation_id TEXT PRIMARY KEY, owner_id TEXT NOT NULL, parent_id TEXT) WITHOUT ROWID'
        )
        db.executemany('INSERT INTO responses VALUES (?, ?, ?, ?, ?, ?, ?, 0)', responses)
        db.executemany('INSERT INTO owners VALUES (?, ?, ?)', owners)
        db.commit()
        db.close()
        return path

    def test_a_ledger_that_matches_has_no_differences_and_one_that_differs_says_why(self):
        convs = self.make_root()
        t = 1_795_514_400_000
        good = [
            (P, 1, t, 'gemini-4-neon-high', 100, 0, 10),
            (P, 2, t, 'gemini-4-neon-high', 50, 100, 5),
            (C, 1, t, None, 70, 0, 7),
        ]
        owners = [(P, P, None), (C, P, P)]
        self.assertEqual(compare_ledger(convs, self.ledger(good, owners)), [])
        (self.dir / 'usage-ledger-agy.sqlite').unlink()
        bad = [(P, 1, t, 'gemini-4-neon-high', 100, 10, 10), (C, 1, t + 1, 'x', 70, 0, 7), (X, 4, t, None, 1, 1, 1)]
        diffs = compare_ledger(convs, self.ledger(bad, [(P, P, None), (C, C, None)]))
        self.assertEqual(
            {(d[1], d[2], d[3]) for d in diffs},
            {
                (P, 1, 'cache_read'),
                (P, 2, 'missing'),
                (C, 1, 'ts'),
                (C, 1, 'model'),
                (X, 4, 'extra'),
                (C, None, 'owner'),
            },
        )
        self.assertEqual(len(diffs), 6)

    def test_a_ledger_of_several_roots_is_compared_on_this_root_only(self):
        convs = self.make_root()
        t = 1_795_514_400_000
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
                (here, P, 1, t, 'gemini-4-neon-high', 100, 0, 10),
                (here, P, 2, t, 'gemini-4-neon-high', 50, 100, 5),
                (here, C, 1, t, None, 70, 0, 7),
                ('/elsewhere', X, 1, t, None, 1, 1, 1),
            ],
        )
        db.commit()
        db.close()
        self.assertEqual(compare_ledger(convs, path, self.root), [])

    def test_an_index_s_calls_and_owners_are_compared_by_row_key(self):
        convs = self.make_root()
        path = self.dir / 'index.sqlite'
        db = sqlite3.connect(path)
        db.execute('CREATE TABLE sessions (id TEXT PRIMARY KEY, provider TEXT, native_id TEXT, usage_owner TEXT)')
        db.execute(
            'CREATE TABLE agy_calls (session_id TEXT NOT NULL, step_index INTEGER NOT NULL, turn INTEGER, ts INTEGER NOT NULL, '
            'model TEXT, input INTEGER NOT NULL, cache_read INTEGER NOT NULL, output INTEGER NOT NULL, PRIMARY KEY (session_id, step_index))'
        )
        db.executemany(
            'INSERT INTO sessions VALUES (?, ?, ?, ?)',
            [(f'agy:{P}', 'agy', P, None), (f'agy:{C}', 'agy', C, f'agy:{P}'), (P, 'claude', P, None)],
        )
        t = 1_795_514_400_000
        db.executemany(
            'INSERT INTO agy_calls VALUES (?, ?, ?, ?, ?, ?, ?, ?)',
            [
                (f'agy:{P}', 1, 1, t, 'gemini-4-neon-high', 100, 0, 10),
                (f'agy:{P}', 2, 2, t, 'gemini-4-neon-high', 50, 100, 5),
                (f'agy:{C}', 1, None, t, None, 70, 0, 7),
            ],
        )
        db.commit()
        db.close()
        self.assertEqual([(d[1], d[2], d[3], d[4], d[5]) for d in compare_index(convs, path)], [(P, 2, 'turn', 1, 2)])


if __name__ == '__main__':
    unittest.main()
