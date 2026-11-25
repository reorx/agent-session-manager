"""Behavior contracts for the independent Codex cache audit."""

import json
import tempfile
import unittest
from compression import zstd
from pathlib import Path

from expected_cache import diagnose, read_records


def context(model, turn='one'):
    return {'type': 'turn_context', 'payload': {'turn_id': turn, 'model': model}}


def call(response, cached, *, turn='one', written=0, thread='main'):
    return {
        'type': 'token_usage_record',
        'payload': {
            'thread_id': thread,
            'turn_id': turn,
            'response_id': response,
            'usage': {'input_tokens': 50000, 'cached_input_tokens': cached, 'cache_write_input_tokens': written},
        },
    }


class TestDiagnosis(unittest.TestCase):
    def test_threshold_and_turn_position(self):
        rows = diagnose([context('a'), call('a', 40000), call('b', 30001), call('c', 20001, turn='two')], 'main')
        self.assertEqual([row.comparable for row in rows], [False, True, True])
        self.assertEqual([row.dropped for row in rows], [None, None, 10000])
        self.assertEqual((rows[-1].turn, rows[-1].turn_call, rows[-1].seq), ('two', 0, 2))

    def test_boundaries_survive_a_switch_back_and_do_not_use_nested_compaction(self):
        rows = diagnose(
            [
                context('a'),
                call('a', 40000),
                context('b'),
                context('a'),
                call('b', 30000),
                {'type': 'compacted', 'payload': {}},
                call('c', 20000),
                {'type': 'event_msg', 'payload': {'type': 'compacted'}},
                call('d', 10000),
            ],
            'main',
        )
        self.assertEqual(
            [(r.dropped, r.compacted, r.model_changed) for r in rows],
            [(None, False, False), (None, False, True), (None, True, False), (10000, False, False)],
        )

    def test_unsplit_calls_do_not_supply_a_zero_or_bridge_comparison(self):
        rows = diagnose(
            [
                context('a'),
                call('a', 40000),
                call('b', 1000, written=None),
                call('c', 0),
                call('d', 30000),
                call('e', 500, written=50000),
                call('f', 0),
            ],
            'main',
        )
        self.assertEqual([row.comparable for row in rows], [False, False, False, True, False, False])
        self.assertFalse(any(r.dropped for r in rows))

    def test_rollout_rollback_starts_a_new_comparison_baseline(self):
        records = [
            context('a'),
            call('before', 40000),
            {'type': 'event_msg', 'payload': {'type': 'thread_rolled_back', 'num_turns': 1}},
            call('after', 29000),
            {'type': 'event_msg', 'payload': {'type': 'thread_rolled_back', 'num_turns': 0}},
            call('continuous', 18000),
        ]
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / 'rollout.jsonl.zst'
            data = ''.join(json.dumps(record) + '\n' for record in records).encode()
            path.write_bytes(zstd.compress(data))
            rows = diagnose(read_records(path), 'main')
        self.assertEqual(
            [(r.response, r.comparable, r.dropped, r.rolled_back) for r in rows],
            [
                ('before', 0, None, 0),
                ('after', 0, None, 1),
                ('continuous', 1, 11000, 0),
            ],
        )

    def test_repeats_and_foreign_responses_are_outside_the_thread(self):
        rows = diagnose(
            [
                context('a'),
                call('a', 40000),
                call('a', 2000),
                call('other', 1000, thread='foreign'),
                call('b', 0),
            ],
            'main',
        )
        self.assertEqual([(r.response, r.dropped) for r in rows], [('a', None), ('b', 40000)])

    def test_subagent_calls_keep_positions_without_diagnoses(self):
        rows = diagnose(
            [context('a'), call('a', 40000, thread='child'), call('b', 1000, thread='child')], 'child', subagent=True
        )
        self.assertEqual([(r.turn_call, r.comparable, r.dropped) for r in rows], [(0, False, None), (1, False, None)])

    def test_incomplete_tail_is_ignored_in_a_compressed_rollout(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / 'rollout.jsonl.zst'
            path.write_bytes(zstd.compress(b'{"type": "compacted"}\n{"type":"turn_context"}'))
            self.assertEqual(list(read_records(path)), [{'type': 'compacted'}])


if __name__ == '__main__':
    unittest.main()
