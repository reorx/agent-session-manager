# /// script
# requires-python = ">=3.11"
# dependencies = ["pydantic>=2,<3"]
# ///
"""Independent reference for cache-rebuild detection (kb/plans/2026-11-16-cache-break-accuracy.md).

Re-implements the verdicts of crates/core/src/claude/cache.rs::CacheTracker without sharing code
with it. After changing CacheTracker's verdicts or the projection that feeds it, compare against this.
Reads transcripts, never writes them. Writes only under --out, which is required: point it at the
git-ignored tmp/ (a live run writes ~140 MB of calls.jsonl). Commands below run from the repo root.

Tests (19 behavior contracts; -B keeps __pycache__ out of scripts/):
  uv run --with 'pydantic>=2,<3' python -B scripts/cache-breaks/test_expected_breaks.py

Generate from live transcripts (~/.claude/projects/*/*.jsonl modified in the last --days, default 60):
  uv run scripts/cache-breaks/expected_breaks.py --out tmp/<date>-cache-break-ref
  -> manifest.json (path, size, SHA256 of each byte prefix read), calls.jsonl (frozen per-call facts,
     one session per line), before.tsv (rules before 2026-11-16), after.tsv (current rules),
     changes.tsv, comparison.md, summary.json, evidence.json, break-details.json

Re-read exactly the byte prefixes of a saved manifest; fails if a prefix's SHA256 changed:
  uv run scripts/cache-breaks/expected_breaks.py --manifest <ref>/manifest.json --out <dir>

Replay frozen facts without reading any transcript:
  uv run scripts/cache-breaks/expected_breaks.py --replay <ref>/calls.jsonl --out <dir>

Compare with Rust: the ignored test real_transcripts_cache_breaks (crates/core/tests/conversation.rs)
runs read_conversation on the same SHA256-checked prefixes, requires it to equal a CacheTracker replay
of calls.jsonl, and writes a TSV in after.tsv's format; it should be byte-identical to after.tsv:
  ASM_CACHE_AUDIT_MANIFEST="$PWD/<ref>/manifest.json" ASM_CACHE_AUDIT_FACTS="$PWD/<ref>/calls.jsonl" \\
  ASM_CACHE_AUDIT_OUT="$PWD/<dir>/actual.tsv" ASM_CACHE_AUDIT_SCRATCH="$PWD/<dir>" \\
  cargo test -p agent-session-core --release --test conversation real_transcripts_cache_breaks -- --ignored --nocapture
  cmp <dir>/actual.tsv <ref>/after.tsv
real_indexed_cache_breaks (--test cache_index) takes the same variables and checks the index's stored
results instead. A transcript deleted since the manifest was frozen fails the run; restore an identical
prefix rather than drop the sample (the plan's audit section).

TSV timestamps and intervals are integer Unix milliseconds; blank = unavailable.
The seven requested columns lead each TSV; message_id is appended for exact joins.
"""

import argparse
import csv
import hashlib
import json
import re
from collections import Counter
from datetime import datetime, timedelta, timezone
from pathlib import Path

from pydantic import BaseModel, Field


class Tokens(BaseModel):
    input: int = 0
    read: int = 0
    write5: int = 0
    write1: int = 0
    output: int = 0

    @property
    def prompt(self):
        return self.input + self.read + self.write5 + self.write1


class Request(BaseModel):
    start: int | None = None
    shape: str | None = None
    betas: list[str] | None = None
    keep: int | None = None
    prev_len: int | None = None


class Call(BaseModel):
    session: str
    id: str
    ts: int | None = None
    line: int = 0
    model: str
    effort: str | None = None
    speed: str | None = None
    parent: str | None = None
    compacted: bool = False
    boundary_compacted: bool = False
    request: Request | None = None
    old: Tokens = Field(default_factory=Tokens)
    tokens: Tokens = Field(default_factory=Tokens)
    prompt: int = 0
    read: int = 0
    iterations: bool = False
    # Ordered (record line, compact/turn) events since the previous unique call.
    events: list[tuple[int, str]] | None = None


def timestamp(value):
    return round(datetime.fromisoformat(value.replace('Z', '+00:00')).timestamp() * 1000) if value else None


def one_tokens(u):
    creation = u.get('cache_creation')
    return Tokens(
        input=max(0, u.get('input_tokens') or 0),
        read=u.get('cache_read_input_tokens') or 0,
        write5=(creation.get('ephemeral_5m_input_tokens') or 0)
        if creation is not None
        else (u.get('cache_creation_input_tokens') or 0),
        write1=(creation.get('ephemeral_1h_input_tokens') or 0) if creation is not None else 0,
        output=max(0, u.get('output_tokens') or 0),
    )


def usage_tokens(u):
    parts = [one_tokens(i) for i in u.get('iterations') or [u]]
    return Tokens(**{key: sum(getattr(p, key) for p in parts) for key in Tokens.model_fields})


def prompt_tokens(u):
    messages = [i for i in u.get('iterations') or [] if i.get('type') == 'message']
    tokens = one_tokens(messages[-1] if messages else u)
    return tokens.prompt, tokens.read


def own_input(r):
    if r.get('type') != 'user':
        return False
    content = (r.get('message') or {}).get('content')
    if isinstance(content, str):
        return True
    kinds = {b.get('type') for b in content or []} if isinstance(content, list) else set()
    return 'text' in kinds or bool(kinds & {'image', 'document'}) and 'tool_result' not in kinds


def opens_user_turn(r):
    """Numbered user turns per the documented transcript semantics, without storing text."""
    if r.get('type') != 'user' or r.get('isMeta') or r.get('isCompactSummary') or r.get('interruptedMessageId'):
        return False
    origin = (r.get('origin') or {}).get('kind')
    if origin not in (None, 'human') and not (origin == 'auto-continuation' and r.get('planContent') is not None):
        return False
    content = (r.get('message') or {}).get('content')
    blocks = content if isinstance(content, list) else []
    if any(b.get('type') == 'tool_result' for b in blocks):
        return False
    text = (
        content
        if isinstance(content, str)
        else '\n'.join(b.get('text') or '' for b in blocks if b.get('type') == 'text')
    )
    if text.startswith('[Image: source:') or text.strip().startswith('[Request interrupted by user'):
        return False
    if text.lstrip().startswith(('<local-command-stdout>', '<local-command-stderr>', '<bash-stdout>', '<bash-stderr>')):
        return False
    text = re.sub(r'<(system-reminder|command-message|ide_opened_file|ide_selection)>.*?</\1>\s*', '', text, flags=re.S)
    text = re.sub(
        r'<command-name>(.*?)</command-name>\s*(?:<command-args>(.*?)</command-args>)?',
        lambda m: ' '.join(x.strip() for x in m.groups() if x),
        text,
        flags=re.S,
    )
    return bool(text.strip()) or any(b.get('type') in ('image', 'document') for b in blocks)


def extract(records, session):
    parents, call_of, requests, last_len, calls = {}, {}, {}, {}, {}
    uuids = (set(), set())
    compacted = False
    boundary_compacted = False
    events = []
    for line_no, r in records:
        uuid = r.get('uuid')
        group = uuids[bool(own_input(r))]
        duplicate = uuid is not None and uuid in group
        if uuid:
            group.add(uuid)
        if duplicate or r.get('isSidechain'):
            continue
        if uuid:
            parents[uuid] = r.get('parentUuid')
        if r.get('type') == 'api-request':
            source = r.get('querySource')
            requests[r['id']] = Request(
                start=timestamp(r.get('timestamp')),
                shape=r.get('shapeHash'),
                betas=(r.get('params') or {}).get('betas'),
                keep=r.get('keep'),
                prev_len=last_len.get(source),
            )
            last_len[source] = (r.get('keep') or 0) + len(r.get('tail') or [])
            continue
        if (r.get('type') == 'system' and r.get('subtype') == 'compact_boundary') or r.get('isCompactSummary'):
            compacted = True
            events.append((line_no, 'compact'))
        if opens_user_turn(r):
            events.append((line_no, 'turn'))
        if r.get('type') == 'system' and r.get('subtype') == 'compact_boundary':
            boundary_compacted = True
        m = r.get('message') or {}
        if (
            r.get('type') != 'assistant'
            or not m.get('id')
            or not m.get('model')
            or m['model'] == '<synthetic>'
            or m.get('usage') is None
        ):
            continue
        mid = m['id']
        if uuid:
            call_of[uuid] = mid
        if mid in calls:
            continue
        ancestor = r.get('parentUuid')
        parent = None
        for _ in range(10000):
            if ancestor is None:
                break
            candidate = call_of.get(ancestor)
            if candidate and candidate != mid:
                parent = candidate
                break
            ancestor = parents.get(ancestor)
        u = m['usage']
        prompt, read = prompt_tokens(u)
        calls[mid] = Call(
            session=session,
            id=mid,
            ts=timestamp(r.get('timestamp')),
            line=line_no,
            model=m['model'],
            effort=r.get('effort'),
            speed=u.get('speed'),
            parent=parent,
            compacted=compacted,
            boundary_compacted=boundary_compacted,
            request=requests.get(r.get('requestRef')),
            old=one_tokens(u),
            tokens=usage_tokens(u),
            prompt=prompt,
            read=read,
            iterations=bool(u.get('iterations')),
            events=events,
        )
        compacted = False
        boundary_compacted = False
        events = []
    return list(calls.values())


def gap_between(c, p, new):
    a, b = c.ts, p.ts
    if new and c.request and p.request and c.request.start is not None and p.request.start is not None:
        a, b = c.request.start, p.request.start
    return a - b if a is not None and b is not None else None


def segment_ttl(segments, read):
    return next((ttl for end, ttl in segments if end > read), segments[-1][1] if segments else 300000)


def prefix_after(segments, c):
    result = [(min(end, c.read), ttl) for end, ttl in segments if end <= c.read]
    if c.read and (not result or result[-1][0] < c.read):
        result.append((c.read, segment_ttl(segments, c.read - 1)))
    end = c.read
    for amount, ttl in ((c.tokens.write1, 3600000), (c.tokens.write5, 300000)):
        if amount:
            end += amount
            if result and result[-1][1] == ttl:
                result[-1] = (end, ttl)
            else:
                result.append((end, ttl))
    merged = []
    for end, ttl in result:
        if merged and merged[-1][1] == ttl:
            merged[-1] = (end, ttl)
        else:
            merged.append((end, ttl))
    return merged


def cause_for(c, p, gap, ttl, new):
    if c.compacted:
        return 'compaction'
    if c.model != p.model:
        return 'model'
    if new:
        if c.effort is not None and p.effort is not None and c.effort != p.effort:
            return 'effort'
        if c.speed is not None and p.speed is not None and (c.speed == 'fast') != (p.speed == 'fast'):
            return 'fast_mode'
        if c.request and p.request and c.request.betas is not None and p.request.betas is not None:
            a, b = set(c.request.betas), set(p.request.betas)
            if any(x.startswith('oauth-') for x in a) != any(x.startswith('oauth-') for x in b):
                return 'sign_in'
            if a != b:
                return 'request_settings'
    if gap is not None and gap > ttl:
        return 'idle'
    if new and c.request and p.request:
        if c.request.shape is not None and p.request.shape is not None and c.request.shape != p.request.shape:
            return 'system_or_tools'
        if c.request.keep is not None and c.request.prev_len is not None and c.request.keep < c.request.prev_len:
            return 'earlier_messages'
        return 'request_unchanged'
    return 'unknown'


def evaluate(calls, new, *, clear_on_turn=True):
    states, rows = {}, []
    previous = None
    hour = False
    pending_compact = None
    called_since_compact = False
    for c in calls:
        if c.id in states:
            continue
        if new:
            if c.events is None and c.line:
                raise ValueError('Frozen facts lack turn events; enrich from the original verified manifest first')
            events = c.events if c.events is not None else ([(c.line, 'compact')] if c.compacted else [])
            for line, event in events:
                if event == 'compact':
                    pending_compact = line
                    called_since_compact = False
                elif event == 'turn' and clear_on_turn and called_since_compact:
                    pending_compact = None
        p = states[c.parent][0] if new and c.parent in states else previous
        segments = states[p.id][1] if p else []
        ttl = segment_ttl(segments, c.read) if new else (3600000 if hour else 300000)
        gap = gap_between(c, p, new) if p else None
        dropped = max(0, (p.prompt if new else p.old.prompt) - (c.read if new else c.old.read)) if p else 0
        effective = c.model_copy(update={'compacted': pending_compact is not None}) if new else c
        cause = cause_for(effective, p, gap, ttl, new) if p and dropped >= 10000 else None
        token = c.tokens if new else c.old
        rows.append(
            dict(
                session=c.session,
                reply_ms=c.ts,
                cause=cause,
                dropped=dropped,
                written=token.write1 + token.write5,
                gap_ms=gap,
                ttl_ms=ttl,
                message_id=c.id,
                baseline=p.id if p else None,
                line=c.line,
                has_request=bool(c.request),
                both_requests=bool(c.request and p and p.request),
                segments=segments,
                compact_source_line=pending_compact if new else None,
            )
        )
        states[c.id] = (c, prefix_after(segments, c) if new else [])
        if token.write1 + token.write5:
            hour = token.write1 > 0
        previous = c
        if cause:
            pending_compact = None
        if pending_compact is not None:
            called_since_compact = True
    return rows


def write_tsv(path, rows, fields):
    with path.open('w') as f:
        writer = csv.DictWriter(f, fieldnames=fields, delimiter='\t', extrasaction='ignore', lineterminator='\n')
        writer.writeheader()
        writer.writerows(rows)


def compare(all_calls, out, metadata):
    old, new, rewinds, iterations, mixed = [], [], [], [], []
    for calls in all_calls:
        before, after = evaluate(calls, False), evaluate(calls, True)
        for c, a, b in zip(calls, before, after):
            if a['cause']:
                old.append(a)
            if b['cause']:
                new.append(b)
            detail = dict(session=c.session, message_id=c.id, reply_ms=c.ts, old=a, new=b, call=c.model_dump())
            if a['baseline'] != b['baseline']:
                rewinds.append(detail)
            if c.old != c.tokens:
                iterations.append(detail)
            if (
                c.tokens.write5
                and not c.tokens.write1
                and any(ttl == 3600000 for end, ttl in b['segments'] if end <= c.read)
            ):
                mixed.append(detail)
    fields = ['session', 'reply_ms', 'cause', 'dropped', 'written', 'gap_ms', 'ttl_ms', 'message_id']
    write_tsv(out / 'before.tsv', old, fields)
    write_tsv(out / 'after.tsv', new, fields)
    old_map = {(r['session'], r['message_id']): r for r in old}
    new_map = {(r['session'], r['message_id']): r for r in new}
    changes = []
    for key in sorted(old_map.keys() | new_map.keys()):
        a, b = old_map.get(key), new_map.get(key)
        if a and b and all(a[f] == b[f] for f in fields):
            continue
        changed = [f for f in fields if (a or {}).get(f) != (b or {}).get(f)]
        changes.append(
            dict(
                session=key[0],
                message_id=key[1],
                reply_ms=(b or a)['reply_ms'],
                before=(a or {}).get('cause'),
                after=(b or {}).get('cause'),
                changed=','.join(changed),
                old_dropped=(a or {}).get('dropped'),
                new_dropped=(b or {}).get('dropped'),
                old_gap_ms=(a or {}).get('gap_ms'),
                new_gap_ms=(b or {}).get('gap_ms'),
                old_ttl_ms=(a or {}).get('ttl_ms'),
                new_ttl_ms=(b or {}).get('ttl_ms'),
                old_baseline=(a or {}).get('baseline'),
                new_baseline=(b or {}).get('baseline'),
            )
        )
    write_tsv(out / 'changes.tsv', changes, list(changes[0]) if changes else ['session'])
    counts_before, counts_after = Counter(r['cause'] for r in old), Counter(r['cause'] for r in new)
    stats = dict(
        metadata,
        calls=sum(map(len, all_calls)),
        before=dict(counts_before),
        after=dict(counts_after),
        changes=len(changes),
        reason_changes=sum(c['before'] != c['after'] for c in changes),
        rewinds=len(rewinds),
        iterations_changed=len(iterations),
        mixed_writes=len(mixed),
        new_unknown_with_request=sum(r['cause'] == 'unknown' and r['has_request'] for r in new),
        old_idle_both_requests=sum(r['cause'] == 'idle' and r['both_requests'] for r in old),
        old_idle_with_requests_outcomes=dict(
            Counter(
                new_map.get((r['session'], r['message_id']), {}).get('cause', 'none')
                for r in old
                if r['cause'] == 'idle' and r['both_requests']
            )
        ),
    )
    (out / 'summary.json').write_text(json.dumps(stats, indent=2) + '\n')
    (out / 'evidence.json').write_text(
        json.dumps(dict(rewinds=rewinds, iterations=iterations, mixed=mixed), indent=2) + '\n'
    )
    (out / 'break-details.json').write_text(json.dumps(dict(before=old, after=new), indent=2) + '\n')
    lines = [
        '# 60 天缓存重建前后对照',
        '',
        f'主线调用：{stats["calls"]}；前：{len(old)}；后：{len(new)}。',
        '',
        '| 原因 | 旧 | 新 |',
        '|---|---:|---:|',
    ]
    lines += [
        f'| {cause} | {counts_before[cause]} | {counts_after[cause]} |'
        for cause in sorted(counts_before.keys() | counts_after.keys())
    ]
    lines += [
        '',
        f'原因变化 {stats["reason_changes"]} 处，含间隔/少读/时长等数值变化共 {len(changes)} 处，逐条见 changes.tsv。',
        '',
        '完整输入 facts：calls.jsonl；事实及基准：break-details.json；rewind、iterations、混合 TTL：evidence.json。',
    ]
    (out / 'comparison.md').write_text('\n'.join(lines) + '\n')
    print(json.dumps(stats, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--root', type=Path, default=Path('~/.claude/projects').expanduser())
    parser.add_argument('--days', type=int, default=60)
    parser.add_argument('--as-of', default=None, help='ISO timestamp for mtime cutoff; default now')
    parser.add_argument('--out', type=Path, required=True, help='Output directory; use one under tmp/')
    parser.add_argument('--replay', type=Path)
    parser.add_argument(
        '--manifest', type=Path, help='Read exactly the byte prefixes in a saved manifest; verify SHA256'
    )
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    if args.replay:
        all_calls = [[Call.model_validate(c) for c in json.loads(line)] for line in args.replay.open()]
        metadata = dict(replay=str(args.replay))
    else:
        now = datetime.fromisoformat(args.as_of.replace('Z', '+00:00')) if args.as_of else datetime.now(timezone.utc)
        cutoff = (now - timedelta(days=args.days)).timestamp()
        manifest = [
            dict(path=str(p), size=p.stat().st_size, mtime_ns=p.stat().st_mtime_ns)
            for p in sorted(args.root.glob('*/*.jsonl'))
            if p.stat().st_mtime >= cutoff
        ]
        if args.manifest:
            manifest = json.loads(args.manifest.read_text())
        all_calls = []
        invalid = []
        for index, item in enumerate(manifest):
            path = Path(item['path'])
            records = []
            digest = hashlib.sha256()
            with path.open('rb') as f:
                remaining = item['size']
                for line_no, line in enumerate(iter(lambda: f.readline(remaining) if remaining else b'', b''), 1):
                    remaining -= len(line)
                    digest.update(line)
                    # Blob bodies contain no ancestry or request facts. Skip before JSON decoding.
                    if b'"type":"api-request-blob"' in line[:100]:
                        continue
                    try:
                        r = json.loads(line)
                    except json.JSONDecodeError as exc:
                        invalid.append(dict(path=str(path), line=line_no, error=str(exc)))
                        continue
                    records.append((line_no, r))
            all_calls.append(extract(records, path.stem))
            if 'sha256' in item and item['sha256'] != digest.hexdigest():
                raise ValueError(f'Input byte prefix changed: {path}')
            item['sha256'] = digest.hexdigest()
            if (index + 1) % 300 == 0:
                print(f'read {index + 1}/{len(manifest)} files', flush=True)
        metadata = dict(
            as_of=now.isoformat(),
            days=args.days,
            cutoff=datetime.fromtimestamp(cutoff, timezone.utc).isoformat(),
            files=len(manifest),
            invalid_lines=invalid,
        )
        (args.out / 'manifest.json').write_text(json.dumps(manifest, indent=2) + '\n')
        with (args.out / 'calls.jsonl').open('w') as f:
            for calls in all_calls:
                f.write(json.dumps([c.model_dump() for c in calls], separators=(',', ':')) + '\n')
    compare(all_calls, args.out, metadata)


if __name__ == '__main__':
    main()
