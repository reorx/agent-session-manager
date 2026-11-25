# /// script
# requires-python = ">=3.14"
# ///
"""Audit Codex cache observations from frozen rollouts, independent of the Rust index.

Reference: uv run --no-project --python 3.14 python -B scripts/codex-usage/expected_cache.py
             --codex <frozen home> --out <scratch directory>
Rust: set ASM_CACHE_CODEX_DB to a populated scratch index and ASM_CACHE_CODEX_OUT to a TSV path,
      then run `cargo test --release -p agent-session-core --test codex_usage real_codex_cache -- --ignored`.
Compare the reference's calls.tsv with the Rust TSV. Blank cells mean unavailable.
"""

import argparse
import json
from collections import Counter
from collections.abc import Iterable, Iterator
from compression import zstd
from pathlib import Path
from typing import NamedTuple

from expected_price import history_ids, state_facts
from expected_usage import normal_input, rollout_thread, text, tokens_of, write_tsv

RECORD_TYPES = (b'"session_meta"', b'"turn_context"', b'"compacted"', b'"thread_rolled_back"', b'"token_usage_record"')


class Response(NamedTuple):
    response: str
    turn: str | None
    turn_call: int | None
    model: str | None
    cached: int | None


class CacheRow(NamedTuple):
    thread: str
    turn: str | None
    turn_call: int | None
    seq: int
    response: str
    comparable: int
    dropped: int | None
    compacted: int
    model_changed: int
    rolled_back: int


def read_records(path: Path) -> Iterator[dict]:
    open_file = zstd.open if path.name.endswith('.zst') else open
    with open_file(path, 'rb') as stream:
        for raw in stream:
            if not raw.endswith(b'\n') or not any(kind in raw for kind in RECORD_TYPES):
                continue
            try:
                record = json.loads(raw)
            except (ValueError, UnicodeDecodeError):
                continue
            if isinstance(record, dict):
                yield record


def diagnose(
    records: Iterable[dict],
    thread: str,
    *,
    subagent: bool = False,
    parent: str | None = None,
    known: set[str] | None = None,
) -> list[CacheRow]:
    responses: list[Response] = []
    turn_calls: Counter[str] = Counter()
    seen = set()
    compacted = set()
    switched = set()
    rolled_back = set()
    models = {}
    previous_model = None
    for record in records:
        payload = record.get('payload')
        if not isinstance(payload, dict):
            payload = {}
        turn = text(payload.get('turn_id'))
        match record.get('type'):
            case 'session_meta':
                source = payload.get('source')
                subagent |= isinstance(source, dict) and 'subagent' in source
                subagent |= payload.get('thread_source') == 'subagent'
            case 'compacted':
                compacted.add(len(responses))
            case 'event_msg' if payload.get('type') == 'thread_rolled_back':
                turns = payload.get('num_turns')
                if type(turns) is int and 0 < turns < 2**63:
                    rolled_back.add(len(responses))
            case 'turn_context':
                if model := text(payload.get('model')):
                    if previous_model and previous_model != model:
                        switched.add(len(responses))
                    previous_model = model
                    if turn is not None:
                        models[turn] = model
            case 'token_usage_record':
                response = text(payload.get('response_id'))
                if not response or response in seen or text(payload.get('thread_id')) not in (None, thread):
                    continue
                seen.add(response)
                claim = text(payload.get('session_id'))
                if claim is not None and claim != thread:
                    parent = claim
                tokens = tokens_of(payload.get('usage'))
                read = tokens['cached'] if normal_input(tokens) is not None else None
                responses.append(
                    Response(
                        response,
                        turn,
                        turn_calls[turn] if turn is not None else None,
                        models.get(turn, previous_model),
                        read,
                    )
                )
                if turn is not None:
                    turn_calls[turn] += 1

    subagent |= known is not None and parent in known and parent != thread
    rows = []
    for seq, response in enumerate(responses):
        after_compact = not subagent and seq > 0 and seq in compacted
        after_switch = not subagent and seq > 0 and seq in switched
        after_rollback = not subagent and seq > 0 and seq in rolled_back
        difference = None
        if not subagent and seq > 0 and not (after_compact or after_switch or after_rollback):
            prior = responses[seq - 1]
            if response.model and prior.model == response.model and None not in (prior.cached, response.cached):
                difference = prior.cached - response.cached
        drop = difference if difference is not None and difference >= 10000 else None
        rows.append(
            CacheRow(
                thread,
                response.turn,
                response.turn_call,
                seq,
                response.response,
                int(difference is not None),
                drop,
                int(after_compact),
                int(after_switch),
                int(after_rollback),
            )
        )
    return rows


def audit_home(home: Path) -> Iterator[CacheRow]:
    state, parents = state_facts(home)
    files = {}
    for dirname in ('sessions', 'archived_sessions'):
        for path in sorted((home / dirname).rglob('rollout-*.jsonl*')):
            if path.suffix not in ('.jsonl', '.zst') or not path.is_file():
                continue
            thread = rollout_thread(path)
            if thread and (thread not in files or files[thread].suffix == '.zst'):
                files[thread] = path
    known = set(state) | set(files) | history_ids(home)
    for thread, path in sorted(files.items()):
        yield from diagnose(read_records(path), thread, parent=parents.get(thread), known=known)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--codex', required=True, type=Path)
    parser.add_argument('--out', required=True, type=Path)
    args = parser.parse_args()
    rows = list(audit_home(args.codex))
    args.out.mkdir(parents=True, exist_ok=True)
    write_tsv(args.out / 'calls.tsv', CacheRow._fields, rows)
    summary = {
        'calls': len(rows),
        'comparable': sum(row.comparable for row in rows),
        'drops': sum(row.dropped is not None for row in rows),
        'compacted': sum(row.compacted for row in rows),
        'model_changed': sum(row.model_changed for row in rows),
        'rolled_back': sum(row.rolled_back for row in rows),
    }
    (args.out / 'summary.json').write_text(json.dumps(summary, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(summary))


if __name__ == '__main__':
    main()
