# /// script
# requires-python = ">=3.14"
# ///
"""Compare Codex threads, rollout estimates and context against an isolated ASM index.

Run from the repository root. The Codex home and candidate index are read-only.
  uv run --python 3.14 python -B scripts/codex-usage/expected_price.py \
    --codex <frozen clone> --index <ASM_DB> --out <scratch directory> [--prices model-prices.json]

Outputs threads.tsv (expected and indexed values), differences.tsv, and summary.json.
Uses Decimal and a manually transcribed Standard price table independent of the Rust rates.
"""

import argparse
from collections import Counter, defaultdict
from contextlib import closing
from decimal import Decimal
import json
from math import isclose
from pathlib import Path
import sqlite3

from expected_usage import count, read_home, write_tsv

# USD per million, verified 2026-11-25. Each row comes from its model's official page.
# https://developers.openai.com/api/docs/pricing
# https://developers.openai.com/api/docs/guides/prompt-caching#cache-lifetime
# Short input, cached read, 30m write, 12h write, output, long threshold.
RATES = {
    'gpt-6-astra': ('10', '1', '12.50', '25', '50', 272_000),
    'gpt-6.1-sol': ('2', '0.10', '2.50', '5', '10', 272_000),
    'gpt-6.2-astra': ('8', '0.40', '10', '20', '40', 272_000),
    'gpt-6.3-astra': ('8', '0.40', '10', '20', '40', 272_000),  # Verified 2026-12-21.
    'gpt-6.2-sol': ('2', '0.10', '2.50', '5', '10', 272_000),
    'gpt-6.1-terra': ('1', '0.05', '1.25', '2.50', '5', 272_000),
}
FIELDS = ('usd', 'complete', 'partial', 'unknown', 'ctx_input', 'ctx_peak', 'ctx_window', 'ctx_ratio')


def catalog_rates(providers):
    """Return accepted replacements only, including explicit long-prompt prices."""
    source = providers.get('openai', {})
    combined = {}
    for key in ('backup', 'pi'):
        combined.update((source.get(key) or {}).get('models', {}))
    accepted = {}
    for model, row in combined.items():
        tiers = row.get('tiers', [])
        if len(tiers) > 1 or (tiers and not 0 < tiers[0]['above'] < 2**64):
            continue
        bands = []
        for i, band in enumerate([row, *tiers]):
            values = [band.get(k) for k in ('input', 'cache_read', 'output', 'cache_write')]
            if not all(type(n) in (Decimal, int, float) and 0 < n <= 10_000 for n in values):
                break
            rates = tuple(Decimal(str(n)) for n in values[:3])
            if model in RATES:
                ref = RATES[model]
                scale = (2, 2, Decimal('1.5')) if i else (1, 1, 1)
                old = [Decimal(ref[k]) * s for k, s in zip((0, 1, 4), scale)]
                if any(not b / 10 < n < b * 10 for n, b in zip(rates, old)):
                    break
            bands.append((band.get('above', 0), rates))
        else:
            accepted[model] = bands
    return accepted


def estimate(provider, model, tokens, prices=None):
    rate = RATES.get(model) if provider == 'openai' else None
    prompt = tokens['input']
    bands = (prices or {}).get(model) if provider == 'openai' else None
    if (rate is None and not bands) or prompt is None:
        return None, 'unknown'

    if bands:
        uncached_rate, read_rate, output_rate = bands[int(len(bands) > 1 and prompt > bands[-1][0])][1]
        input_scale = output_scale = Decimal(1)
    else:
        uncached_rate, read_rate, _, _, output_rate, threshold = rate
        input_scale = Decimal(2 if prompt > threshold else 1)
        output_scale = Decimal('1.5' if prompt > threshold else '1')
    cached, written, output = tokens['cached'], tokens['cache_write'], tokens['output']
    valid_read = cached is not None and cached + (written or 0) <= prompt
    valid_split = valid_read and written is not None
    parts = {
        'input': (prompt - cached - written) * Decimal(uncached_rate) * input_scale if valid_split else None,
        'read': cached * Decimal(read_rate) * input_scale if valid_read else None,
        'output': output * Decimal(output_rate) * output_scale if output is not None else None,
    }
    # No per-lifetime write counts in the rollout. Explicit zero is still a known amount.
    complete = valid_split and written == 0 and all(value is not None for value in parts.values())
    dollars = sum(value for value in parts.values() if value is not None) / Decimal(1_000_000)
    if complete:
        return dollars, 'complete'
    return (dollars, 'partial') if dollars else (None, 'unknown')


def summarize(estimates):
    coverage = Counter()
    amounts = []
    for dollars, status in estimates:
        coverage[status] += 1
        if dollars is not None:
            amounts.append(dollars)
    return sum(amounts) if amounts else None, coverage['complete'], coverage['partial'], coverage['unknown']


def context(calls, windows):
    if not calls:
        return None, None, None, None
    latest = calls[-1]
    prompt = latest.tokens['input']
    peak = max((c.tokens['input'] for c in calls if c.tokens['input'] is not None), default=None)
    window = latest.window or windows.get(latest.model)
    ratio = prompt / window if prompt is not None and window else None
    return prompt, peak, window, ratio


def owner_of(thread, parents, known):
    seen = {thread}
    while (parent := parents.get(thread)) in known and parent not in seen:
        seen.add(parent)
        thread = parent
    return thread


def state_facts(home):
    paths = [path for path in home.glob('state_*.sqlite') if path.stem[6:].isdigit()]
    if not paths:
        return {}, {}
    path = max(paths, key=lambda p: int(p.stem[6:]))
    with closing(sqlite3.connect(f'{path.resolve().as_uri()}?mode=ro&immutable=1', uri=True)) as db:
        columns = {row[1] for row in db.execute('PRAGMA table_info(threads)')}
        provider = 'model_provider' if 'model_provider' in columns else 'NULL'
        providers = dict(db.execute(f'SELECT id, {provider} FROM threads'))
        has_edges = db.execute("SELECT 1 FROM sqlite_master WHERE name = 'thread_spawn_edges'").fetchone()
        parents = (
            dict(db.execute('SELECT child_thread_id, parent_thread_id FROM thread_spawn_edges')) if has_edges else {}
        )
    return providers, parents


def catalog(home):
    path = home / 'models_cache.json'
    if not path.is_file():
        return {}
    windows = {}
    for model in json.loads(path.read_text()).get('models', []):
        if not isinstance(model, dict) or not isinstance(model.get('slug'), str):
            continue
        size = count(model.get('context_window'))
        percent = count(model.get('effective_context_window_percent'))
        if size and percent and percent <= 100 and (window := size * percent // 100):
            windows[model['slug']] = window
    return windows


def history_ids(home):
    path = home / 'history.jsonl'
    if not path.is_file():
        return set()
    ids = set()
    with path.open('rb') as file:
        for line in file:
            try:
                row = json.loads(line.decode('utf-8'))
            except (json.JSONDecodeError, UnicodeDecodeError):
                continue
            if not isinstance(row, dict) or not isinstance(row.get('text', ''), str):
                continue
            thread = row.get('session_id')
            if isinstance(thread, str) and thread:
                ids.add(thread)
    return ids


def reference_rows(home, prices=None):
    threads, _ = read_home(home)
    providers, parents = state_facts(home)
    known = set(providers) | set(threads) | history_ids(home)
    windows = catalog(home)
    charges = {}
    for thread_id, thread in threads.items():
        provider = providers.get(thread_id) or thread.model_provider
        charges[thread_id] = [estimate(provider, call.model, call.tokens, prices) for call in thread.calls]
        claim = next((c.session for c in reversed(thread.calls) if c.session and c.session != thread_id), None)
        if claim:
            parents[thread_id] = claim
    counted = defaultdict(list)
    for thread, items in charges.items():
        counted[thread].extend(items)
        owner = owner_of(thread, parents, known)
        if owner != thread:
            counted[owner].extend(items)
    return {
        thread: (*summarize(counted[thread]), *context(threads[thread].calls if thread in threads else [], windows))
        for thread in known
    }


def indexed_rows(path):
    with closing(sqlite3.connect(f'{path.resolve().as_uri()}?mode=ro', uri=True)) as db:
        rows = db.execute("""
            SELECT native_id, cost_usd, codex_usage, context_tokens, context_peak, codex_context_window
            FROM sessions WHERE provider = 'codex'
        """)
        index = {}
        for thread, usd, usage, prompt, peak, window in rows:
            coverage = json.loads(usage)['cost'] if usage else {}
            ratio = prompt / window if prompt is not None and window else None
            index[thread] = (usd, *(coverage.get(k, 0) for k in FIELDS[1:4]), prompt, peak, window, ratio)
    return index


def compare(expected, indexed):
    rows, differences = [], []
    empty = (None, 0, 0, 0, None, None, None, None)
    for thread in sorted(expected.keys() | indexed.keys()):
        want, actual = expected.get(thread, empty), indexed.get(thread, empty)
        rows.append((thread, *want, *actual))
        if thread not in indexed:
            differences.append((thread, 'missing indexed thread', 'present', 'absent'))
        elif thread not in expected:
            differences.append((thread, 'unexpected indexed thread', 'absent', 'present'))
        for label, ref, got in zip(FIELDS, want, actual, strict=True):
            same = (
                isclose(ref, got, rel_tol=1e-12, abs_tol=1e-12)
                if label in ('usd', 'ctx_ratio') and None not in (ref, got)
                else ref == got
            )
            if not same:
                differences.append((thread, label, ref, got))
    return rows, differences


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument('--codex', type=Path, required=True)
    parser.add_argument('--index', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--prices', type=Path)
    args = parser.parse_args()
    data = json.loads(args.prices.read_bytes(), parse_float=Decimal) if args.prices else {}
    prices = catalog_rates(data['providers']) if data.get('version') == 1 else {}
    expected = reference_rows(args.codex, prices)
    indexed = indexed_rows(args.index)
    rows, differences = compare(expected, indexed)
    different = {row[0] for row in differences}
    priced = {thread: row for thread, row in expected.items() if any(row[1:4])}
    summary = {
        'threads_compared': len(rows),
        'threads_with_calls': len(priced),
        'threads_matching': len(rows) - len(different),
        'threads_differing': len(different),
        'threads_with_context_ratio': sum(row[-1] is not None for row in expected.values()),
        'session_row_complete': sum(row[1] for row in priced.values()),
        'session_row_partial': sum(row[2] for row in priced.values()),
        'session_row_unknown': sum(row[3] for row in priced.values()),
    }
    args.out.mkdir(parents=True, exist_ok=True)
    write_tsv(
        args.out / 'threads.tsv',
        ('thread', *(f'{prefix}_{f}' for prefix in ('expected', 'indexed') for f in FIELDS)),
        rows,
    )
    write_tsv(args.out / 'differences.tsv', ('thread', 'field', 'expected', 'indexed'), differences)
    report = json.dumps(summary, indent=2)
    (args.out / 'summary.json').write_text(report + '\n')
    print(report)
    return bool(different)


if __name__ == '__main__':
    raise SystemExit(main())
