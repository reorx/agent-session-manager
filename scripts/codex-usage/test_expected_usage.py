"""Behavior contracts of the independent Codex usage reference, written before it.

Run from the repo root (-B keeps __pycache__ out of scripts/):
  uv run python -B scripts/codex-usage/test_expected_usage.py
"""

import json
import sqlite3
import tempfile
import unittest
from compression import zstd
from pathlib import Path

from expected_usage import FIELDS, compare, normal_input, read_home, read_rollout, tokens_of

THREAD = '019a0001-c0de-7000-8000-000000000001'


def usage(i, c, w, o, r, drop=()):
    u = {
        'input_tokens': i,
        'cached_input_tokens': c,
        'cache_write_input_tokens': w,
        'output_tokens': o,
        'reasoning_output_tokens': r,
        'total_tokens': i + o,
    }
    return {k: v for k, v in u.items() if k not in drop}


def record(response, u, turn='t1', thread_total=None, session=THREAD, ts='2026-10-10T00:00:00.000Z'):
    p = {'thread_id': THREAD, 'turn_id': turn, 'session_id': session, 'response_id': response, 'usage': u}
    if thread_total is not None:
        p['thread_token_usage'] = thread_total
    return {'timestamp': ts, 'type': 'token_usage_record', 'payload': p}


def context(turn, model):
    return {
        'timestamp': '2026-10-10T00:00:00.000Z',
        'type': 'turn_context',
        'payload': {'turn_id': turn, 'model': model},
    }


def write(path: Path, records, tail=''):
    text = ''.join(json.dumps(r) + '\n' for r in records) + tail
    path.parent.mkdir(parents=True, exist_ok=True)
    data = text.encode()
    path.write_bytes(zstd.compress(data) if path.name.endswith('.zst') else data)
    return path


def plus(a, b):
    return {k: a.get(k, 0) + b.get(k, 0) for k in set(a) | set(b)}


class Behaviors(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def read(self, records, tail='', name='r.jsonl', state_model=None):
        return read_rollout(write(self.dir / name, records, tail), THREAD, state_model)

    def test_the_plan_s_split_and_a_missing_field_is_not_zero(self):
        t = tokens_of(usage(1000, 600, 100, 200, 80))
        self.assertEqual(normal_input(t), 300)
        missing = tokens_of(usage(500, 0, 0, 20, 0, drop=('cache_write_input_tokens',)))
        self.assertIsNone(missing['cache_write'])
        self.assertEqual(missing['cached'], 0)
        self.assertIsNone(normal_input(missing), 'no cache write written: does not split')
        self.assertIsNone(normal_input(tokens_of(usage(100, 90, 20, 10, 30))), 'contradictory parts do not split')
        self.assertEqual(
            tokens_of({'input_tokens': -1, 'output_tokens': True, 'cached_input_tokens': 2**41})['input'], None
        )
        self.assertEqual(set(tokens_of(None)), set(FIELDS))

    def test_the_same_tokens_twice_are_two_calls_and_a_response_again_is_one(self):
        u = usage(10, 0, 0, 1, 0)
        t = self.read([record('a', u), record('b', u), record('a', u)])
        self.assertEqual([c.response for c in t.calls], ['a', 'b'])
        self.assertEqual(t.repeated, 1)

    def test_the_model_is_the_turn_s_then_the_previous_then_the_state_s(self):
        u = usage(10, 0, 0, 1, 0)
        t = self.read(
            [
                record('s', u, turn='t0'),
                context('t1', 'm1'),
                record('a', u),
                context('t1', 'm2'),
                record('b', u),
                record('c', u, turn='t2'),
                context('t2', 'm3'),
            ],
            state_model='ms',
        )
        self.assertEqual(
            [(c.model, c.model_from) for c in t.calls],
            [('ms', 'state'), ('m1', 'turn'), ('m2', 'turn'), ('m2', 'previous')],
        )
        self.assertEqual(self.read([record('x', u)], name='n.jsonl').calls[0].model_from, 'unknown')

    def test_a_fork_s_totals_check_by_differences(self):
        inherited = usage(5000, 4000, 0, 300, 0)
        u1, u2 = usage(100, 50, 0, 10, 0), usage(200, 150, 0, 20, 0)
        t1 = plus(inherited, u1)
        good = self.read([record('a', u1, thread_total=t1), record('b', u2, thread_total=plus(t1, u2))])
        self.assertTrue(good.check())
        self.assertEqual(good.inherited['input'], 5000)
        bad = self.read(
            [record('a', u1, thread_total=t1), record('b', u2, thread_total=plus(t1, usage(201, 150, 0, 20, 0)))],
            name='bad.jsonl',
        )
        self.assertFalse(bad.check())
        self.assertIsNone(self.read([record('a', u1)], name='none.jsonl').check(), 'no totals, nothing to check')

    def test_only_whole_lines_are_read(self):
        u = usage(10, 0, 0, 1, 0)
        partial = json.dumps(record('b', u))[:30]
        t = self.read([record('a', u)], tail=partial)
        self.assertEqual([c.response for c in t.calls], ['a'])
        self.assertEqual(self.read([], tail='not json\n', name='bad.jsonl').bad_lines, 1)

    def test_a_compressed_rollout_gives_the_calls_of_the_plain_one(self):
        records = [context('t1', 'm'), record('a', usage(10, 5, 0, 1, 0)), record('b', usage(20, 5, 0, 2, 1))]
        plain = read_rollout(write(self.dir / 'p.jsonl', records), THREAD, None)
        packed = read_rollout(write(self.dir / 'p.jsonl.zst', records), THREAD, None)
        self.assertEqual([vars(c) for c in plain.calls], [vars(c) for c in packed.calls])

    def make_home(self):
        home = self.dir / 'home'
        rollout = home / 'sessions/2026/10/10' / f'rollout-2026-10-10T00-00-00-{THREAD}.jsonl'
        write(rollout, [context('t1', 'm'), record('a', usage(10, 5, 0, 1, 0))])
        conn = sqlite3.connect(home / 'state_5.sqlite')
        conn.execute('CREATE TABLE threads (id TEXT, model TEXT, tokens_used INTEGER)')
        conn.executemany(
            'INSERT INTO threads VALUES (?, ?, ?)',
            [(THREAD, 'm', 11), ('scalar', 'm', 4321), ('zero', 'm', 0), ('unknown', 'm', None)],
        )
        conn.commit()
        conn.close()
        return home

    def test_threads_with_only_the_client_s_total_are_listed_apart(self):
        threads, scalar = read_home(self.make_home())
        self.assertEqual(list(threads), [THREAD])
        self.assertEqual(scalar, {'scalar': 4321, 'zero': 0})

    def test_a_foreign_record_does_not_consume_the_local_response_key(self):
        foreign = record('a', usage(100, 0, 0, 10, 0), session='parent')
        foreign['payload']['thread_id'] = 'another-thread'
        local = record('a', usage(20, 0, 0, 2, 0))
        t = self.read([foreign, local])
        self.assertEqual([(c.response, c.seq, c.tokens['output']) for c in t.calls], [('a', 0, 2)])

    def test_a_ledger_that_differs_is_reported_with_why(self):
        threads, _ = read_home(self.make_home())
        ok = {(THREAD, 'a'): (0, 't1', 1791590400000, 'm', 'turn', 10, 5, 0, 1, None, 11)}
        # the record wrote no reasoning: the ledger keeps it unknown too
        threads[THREAD].calls[0].tokens['reasoning'] = None
        self.assertEqual(compare(threads, ok), [])
        wrong = {
            (THREAD, 'a'): (0, 't1', 1791590400000, 'm', 'turn', 10, 5, 0, 2, None, 11),
            (THREAD, 'gone'): (1, 't1', 0, 'm', 'turn', 1, 0, 0, 0, 0, 1),
        }
        why = [d[2] for d in compare(threads, wrong)]
        self.assertTrue(why[0].startswith('tokens'), why)
        self.assertIn('only in the ledger', why[1])


if __name__ == '__main__':
    unittest.main()
