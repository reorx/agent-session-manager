"""Behavior contracts written before the independent reference implementation.

Run from the repo root (-B keeps __pycache__ out of scripts/):
  uv run --with 'pydantic>=2,<3' python -B scripts/cache-breaks/test_expected_breaks.py
"""

import unittest
from expected_breaks import (
    Call,
    Request,
    Tokens,
    evaluate,
    usage_tokens,
    prompt_tokens,
    extract,
    prefix_after,
    opens_user_turn,
)


def call(id, **kwargs):
    return Call(session='fixture', id=id, ts=kwargs.pop('ts', 0), model=kwargs.pop('model', 'opus'), **kwargs)


class Behaviors(unittest.TestCase):
    def test_turn_preserves_compact_before_its_first_call(self):
        a = call('a', prompt=40000, old=Tokens(input=40000))
        b = call('b', compacted=True, events=[(1, 'compact'), (2, 'turn')])
        self.assertEqual(evaluate([a, b], True)[1]['cause'], 'compaction')
        self.assertEqual(evaluate([a, b], False)[1]['cause'], 'compaction')
        b.events.reverse()
        self.assertEqual(evaluate([a, b], True)[1]['cause'], 'compaction')

    def test_turn_clears_only_after_call_since_latest_compact(self):
        a = call('a', prompt=40000)
        b = call('b', prompt=42000, read=40000, events=[(1, 'compact')])
        c = call('c', prompt=45000, events=[(2, 'turn')])
        self.assertEqual(evaluate([a, b, c], True)[-1]['cause'], 'unknown')
        c.events = [(2, 'compact'), (3, 'turn')]
        self.assertEqual(evaluate([a, b, c], True)[-1]['cause'], 'compaction')

    def test_user_boundary_semantics_exclude_harness_and_include_accepted_plan(self):
        def record(content='hello', **fields):
            return dict(type='user', message={'content': content}, **fields)

        excluded = [
            record(isMeta=True),
            record(isCompactSummary=True),
            record(origin={'kind': 'auto-continuation'}),
            record(origin={'kind': 'task-notification'}),
            record('[Request interrupted by user]'),
            record('<bash-stdout>result</bash-stdout>'),
            record('<system-reminder>context</system-reminder>'),
            record('[Image: source: x]'),
            record([{'type': 'tool_result', 'content': 'done'}]),
            record(''),
        ]
        for r in excluded:
            with self.subTest(record=r):
                self.assertFalse(opens_user_turn(r))
        for r in [
            record(),
            record([{'type': 'image'}]),
            record(origin={'kind': 'auto-continuation'}, planContent='plan'),
            record('<command-name>/compact</command-name>'),
        ]:
            with self.subTest(record=r):
                self.assertTrue(opens_user_turn(r))

    def test_compact_survives_cache_hit_until_first_real_break(self):
        calls = [
            call('a', prompt=40000),
            call('b', compacted=True, prompt=42000, read=40000),
            call('c', prompt=45000, read=0),
            call('d', prompt=46000, read=0),
        ]
        rows = evaluate(calls, True)
        self.assertIsNone(rows[1]['cause'])
        self.assertEqual(rows[2]['cause'], 'compaction')
        self.assertEqual(rows[3]['cause'], 'unknown')

    def test_user_turn_clears_pending_compact_in_record_order(self):
        def response(mid, read):
            return {
                'type': 'assistant',
                'message': {
                    'id': mid,
                    'model': 'opus',
                    'usage': {'input_tokens': 40000 - read, 'cache_read_input_tokens': read},
                },
            }

        records = [
            response('a', 0),
            {'type': 'system', 'subtype': 'compact_boundary'},
            response('b', 40000),
            {'type': 'user', 'message': {'content': 'new question'}},
            response('c', 0),
        ]
        rows = evaluate(extract(enumerate(records, 1), 'fixture'), True)
        self.assertEqual(rows[-1]['cause'], 'unknown')
        # Compact after the user boundary must set the flag again.
        records.insert(-1, {'type': 'system', 'subtype': 'compact_boundary'})
        self.assertEqual(evaluate(extract(enumerate(records, 1), 'fixture'), True)[-1]['cause'], 'compaction')

    def test_summary_and_tool_result_do_not_open_user_turn(self):
        def response(mid, read):
            return {
                'type': 'assistant',
                'message': {
                    'id': mid,
                    'model': 'opus',
                    'usage': {'input_tokens': 40000 - read, 'cache_read_input_tokens': read},
                },
            }

        records = [
            response('a', 0),
            {'type': 'user', 'isCompactSummary': True, 'message': {'content': 'summary'}},
            response('b', 40000),
            {'type': 'user', 'message': {'content': [{'type': 'tool_result', 'content': 'result'}]}},
            response('c', 0),
        ]
        self.assertEqual(evaluate(extract(enumerate(records, 1), 'fixture'), True)[-1]['cause'], 'compaction')

    def test_truncated_prefix_merges_equal_ttl_neighbors(self):
        c = call('a', read=25000, tokens=Tokens(write1=10000))
        self.assertEqual(prefix_after([(10000, 3600000), (30000, 3600000)], c), [(35000, 3600000)])

    def test_iterations_bill_all_but_compare_last_message(self):
        u = {
            'input_tokens': 0,
            'iterations': [
                {'type': 'compaction', 'input_tokens': 20000},
                {'type': 'message', 'cache_read_input_tokens': 30000, 'output_tokens': 4},
            ],
        }
        self.assertEqual(usage_tokens(u).prompt, 50000)
        self.assertEqual(prompt_tokens(u), (30000, 30000))

    def test_rewind_compares_ancestor_and_preserves_real_idle(self):
        a = call('a', prompt=30000, tokens=Tokens(write5=30000))
        b = call('b', parent='a', prompt=90000, read=30000, tokens=Tokens(read=30000, write5=60000))
        c = call('c', parent='a', prompt=31000, read=30000)
        d = call('d', parent='a', ts=400000, prompt=31000, read=0)
        rows = evaluate([a, b, c, d], new=True)
        self.assertIsNone(rows[2]['cause'])
        self.assertEqual(rows[3]['cause'], 'idle')
        self.assertEqual(rows[3]['dropped'], 30000)

    def test_segment_boundary_selects_lost_segment(self):
        a = call('a', prompt=50000, tokens=Tokens(write1=50000))
        b = call('b', parent='a', ts=1, prompt=70000, read=50000, tokens=Tokens(read=50000, write5=20000))
        c = call('c', parent='b', ts=600001, prompt=70000, read=50000)
        d = call('d', parent='b', ts=600001, prompt=70000, read=20000)
        rows = evaluate([a, b, c, d], new=True)
        self.assertEqual((rows[2]['cause'], rows[2]['ttl_ms']), ('idle', 300000))
        self.assertEqual((rows[3]['cause'], rows[3]['ttl_ms']), ('unknown', 3600000))

    def test_request_start_and_priority(self):
        r = Request(start=0, shape='a', betas=['oauth-x'], keep=1, prev_len=1)
        s = Request(start=400000, shape='b', betas=[], keep=0, prev_len=1)
        a = call('a', ts=300000, prompt=30000, tokens=Tokens(write5=30000), request=r)
        b = call('b', ts=400000, prompt=30000, request=s)
        self.assertEqual(evaluate([a, b], new=True)[1]['cause'], 'sign_in')
        s.betas = ['oauth-x']
        self.assertEqual(evaluate([a, b], new=True)[1]['cause'], 'idle')
        s.start = 100000
        self.assertEqual(evaluate([a, b], new=True)[1]['cause'], 'system_or_tools')
        s.shape = 'a'
        self.assertEqual(evaluate([a, b], new=True)[1]['cause'], 'earlier_messages')
        s.keep = 1
        self.assertEqual(evaluate([a, b], new=True)[1]['cause'], 'request_unchanged')

    def test_missing_speed_does_not_invent_mode_change(self):
        a = call('a', prompt=30000)
        b = call('b', speed='standard', prompt=30000)
        self.assertEqual(evaluate([a, b], new=True)[1]['cause'], 'unknown')

    def test_legacy_tracks_last_write_and_response_time(self):
        a = call('a', old=Tokens(write1=50000))
        b = call('b', ts=1, old=Tokens(read=50000, write5=500))
        c = call('c', ts=600001, old=Tokens(read=20000))
        row = evaluate([a, b, c], new=False)[2]
        self.assertEqual((row['cause'], row['ttl_ms'], row['dropped']), ('idle', 300000, 30500))

    def test_request_keep_uses_unanswered_request_of_same_source(self):
        records = [
            {'type': 'api-request', 'id': 'r1', 'querySource': 'main', 'keep': 0, 'tail': [1, 2]},
            {'type': 'api-request', 'id': 'other', 'querySource': 'sdk', 'keep': 0, 'tail': [1] * 99},
            {'type': 'api-request', 'id': 'unanswered', 'querySource': 'main', 'keep': 2, 'tail': [3, 4]},
            {'type': 'api-request', 'id': 'r2', 'querySource': 'main', 'keep': 3, 'tail': [5]},
            {'type': 'assistant', 'requestRef': 'r2', 'message': {'id': 'm', 'model': 'opus', 'usage': {}}},
        ]
        c = extract(enumerate(records, 1), 'fixture')[0]
        self.assertEqual((c.request.keep, c.request.prev_len), (3, 4))

    def test_duplicate_blocks_still_supply_ancestry_and_summary_sets_compact(self):
        def response(uuid, parent, mid):
            return {
                'type': 'assistant',
                'uuid': uuid,
                'parentUuid': parent,
                'message': {'id': mid, 'model': 'opus', 'usage': {'input_tokens': 30000}},
            }

        records = [
            response('a', None, 'one'),
            response('a2', 'a', 'one'),
            {
                'type': 'user',
                'uuid': 'u',
                'parentUuid': 'a2',
                'isCompactSummary': True,
                'message': {'content': 'summary'},
            },
            response('b', 'u', 'two'),
            response('c', 'a2', 'three'),
        ]
        calls = extract(enumerate(records, 1), 'fixture')
        self.assertEqual(len(calls), 3)
        self.assertEqual(calls[2].parent, 'one')
        self.assertTrue(calls[1].compacted)
        self.assertFalse(calls[1].boundary_compacted)

    def test_threshold_fallback_and_dedup(self):
        a = call('a', prompt=10000)
        b = call('b', parent='missing')
        rows = evaluate([a, b, b], True)
        self.assertEqual(len(rows), 2)
        self.assertEqual(rows[1]['cause'], 'unknown')
        a.prompt = 9999
        self.assertIsNone(evaluate([a, b], True)[1]['cause'])

    def test_priority_effort_fast_settings_and_compaction(self):
        a = call('a', prompt=30000, effort='high', speed='standard', request=Request(betas=[]))
        b = call('b', effort='xhigh', speed='fast', request=Request(betas=['new']))
        self.assertEqual(evaluate([a, b], True)[1]['cause'], 'effort')
        b.effort = 'high'
        self.assertEqual(evaluate([a, b], True)[1]['cause'], 'fast_mode')
        b.speed = 'standard'
        self.assertEqual(evaluate([a, b], True)[1]['cause'], 'request_settings')
        b.model = 'sonnet'
        self.assertEqual(evaluate([a, b], True)[1]['cause'], 'model')
        b.compacted = True
        self.assertEqual(evaluate([a, b], True)[1]['cause'], 'compaction')

    def test_no_message_iteration_uses_outer_for_comparison(self):
        u = {'input_tokens': 123, 'iterations': [{'type': 'compaction', 'input_tokens': 456}]}
        self.assertEqual(prompt_tokens(u), (123, 0))
        self.assertEqual(usage_tokens(u).input, 456)

    def test_missing_start_falls_back_for_both_and_negative_gap_is_preserved(self):
        a = call('a', ts=500, prompt=30000, request=Request(start=0))
        b = call('b', ts=100, request=Request())
        self.assertEqual(evaluate([a, b], True)[1]['gap_ms'], -400)


if __name__ == '__main__':
    unittest.main()
