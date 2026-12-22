"""Run with uv run --python 3.14 python -B scripts/codex-usage/test_expected_price.py."""

from decimal import Decimal
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from expected_price import compare, context, estimate, owner_of, reference_rows, summarize
from expected_usage import read_rollout
from test_expected_usage import THREAD, context as turn_context, record, usage, write


class Pricing(unittest.TestCase):
    def test_catalog_resolution(self):
        from expected_price import catalog_rates

        short = dict(input=2, cache_read=1, cache_write=3, output=4)
        long = dict(input=7, cache_read=2, cache_write=5, output=9, above=100)
        both = dict(short, tiers=[long])
        providers = dict(
            openai=dict(
                pi=dict(models={'new': both, 'gpt-6.3-astra': dict(short, input=800)}),
                backup=dict(models={'new': short, 'zero': dict(short, input=0)}),
            )
        )
        rates = catalog_rates(providers)
        t = dict(input=200, cached=100, cache_write=0, output=10)
        self.assertEqual(estimate('openai', 'new', t, rates), (Decimal('0.00099'), 'complete'))
        self.assertNotIn('zero', rates)
        self.assertNotIn('gpt-6.3-astra', rates)
        self.assertEqual(estimate('custom', 'new', t, rates), (None, 'unknown'))

    def test_astra_63_standard_and_long_prompt(self):
        for prompt, total in [(272_000, '0.132'), (273_000, '0.276')]:
            tokens = {'input': prompt, 'cached': 270_000, 'cache_write': 0, 'output': 200, 'reasoning': 80}
            self.assertEqual(estimate('openai', 'gpt-6.3-astra', tokens), (Decimal(total), 'complete'))
            for provider in (None, '', 'third-party'):
                self.assertEqual(estimate(provider, 'gpt-6.3-astra', tokens), (None, 'unknown'))

    def test_hand_calculation_and_retention_gap(self):
        t = {'input': 1000, 'cached': 600, 'cache_write': 100, 'output': 200, 'reasoning': 80}
        self.assertEqual(estimate('openai', 'gpt-6.2-sol', t), (Decimal('0.00266'), 'partial'))
        t['input'] = 272_001
        t['cached'] = 271_701
        t['cache_write'] = 0
        self.assertEqual(estimate('openai', 'gpt-6.2-sol', t), (Decimal('0.0585402'), 'complete'))
        for provider, model in [('third-party', 'gpt-6.2-sol'), ('openai', 'unpublished')]:
            self.assertEqual(estimate(provider, model, t), (None, 'unknown'))

    def test_known_zero_and_missing_cost_stay_distinguishable(self):
        t = {'input': 1000, 'cached': 0, 'cache_write': None, 'output': 0}
        missing = estimate('openai', 'gpt-6.2-sol', t)
        t['cache_write'] = 0
        t['input'] = 0
        zero = estimate('openai', 'gpt-6.2-sol', t)
        self.assertEqual(summarize([missing]), (None, 0, 0, 1))
        self.assertEqual(summarize([missing, zero]), (Decimal(0), 1, 0, 1))

    def test_owner_follows_known_parents_and_stops_before_a_cycle(self):
        parents = {'sub': 'parent', 'parent': 'root'}
        self.assertEqual(owner_of('sub', parents, {'sub', 'parent', 'root'}), 'root')
        self.assertEqual(owner_of('sub', parents, {'sub', 'parent'}), 'parent')
        self.assertEqual(owner_of('sub', {'sub': 'parent', 'parent': 'sub'}, {'sub', 'parent'}), 'parent')

    def test_history_only_threads_and_unexpected_index_rows_are_checked_in_both_directions(self):
        with TemporaryDirectory() as directory:
            home = Path(directory)
            history = home / 'history.jsonl'
            history.write_text(
                '{"session_id":"history-only","text":"prompt","ts":1}\n'
                '{"session_id":"history-only","text":"another prompt","ts":"unknown"}\n'
                '{"session_id":"bad-text","text":null}\n'
                '{"session_id":"","text":"no id"}\n'
                'damaged line\n'
            )
            expected = reference_rows(home)

        empty = (None, 0, 0, 0, None, None, None, None)
        self.assertEqual(expected, {'history-only': empty})
        self.assertEqual(compare(expected, {'history-only': empty})[1], [])
        differences = compare(expected, {'extra-index-row': empty})[1]
        self.assertEqual(
            differences,
            [
                ('extra-index-row', 'unexpected indexed thread', 'absent', 'present'),
                ('history-only', 'missing indexed thread', 'present', 'absent'),
            ],
        )

    def test_last_call_uses_its_direct_window_then_effective_catalog_with_own_peak(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        path = Path(directory.name) / 'rollout.jsonl'
        count = {
            'timestamp': '2026-10-10T00:00:00.000Z',
            'type': 'event_msg',
            'payload': {'type': 'token_count', 'info': {'model_context_window': 475_000}},
        }
        turn = turn_context('t1', 'gpt-6.2-sol')
        old = record('old', usage(1200, 100, 0, 30, 10))
        new = record('new', usage(1000, 100, 0, 20, 10))
        calls = read_rollout(write(path, [turn, old, count, new]), THREAD, None).calls
        self.assertEqual(context(calls, {}), (1000, 1200, None, None))
        self.assertEqual(context(calls, {'gpt-6.2-sol': 258_400}), (1000, 1200, 258_400, 1000 / 258_400))
        calls = read_rollout(write(path, [turn, old, new, count]), THREAD, None).calls
        self.assertEqual(context(calls, {'gpt-6.2-sol': 258_400}), (1000, 1200, 475_000, 1000 / 475_000))


if __name__ == '__main__':
    unittest.main()
