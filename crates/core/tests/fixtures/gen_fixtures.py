#!/usr/bin/env python3
# /// script
# requires-python = ">=3.14"
# ///
"""Generate the fake ~/.claude and ~/.codex trees used by the core crate's behavior tests.

Run from anywhere:  uv run crates/core/tests/fixtures/gen_fixtures.py
The output (tests/fixtures/claude/, codex/, codex_minimal/) is committed; regenerate after editing
this file. Record shapes mirror real Claude Code 2.1.2xx transcripts (see
kb/docs/claude-session-data-format.md) and Codex CLI 0.171 (kb/docs/codex-session-data-format.md).
Python 3.14+ for `compression.zstd` (the compressed rollouts).
"""

import json
import shutil
import sqlite3
from datetime import datetime, timezone
from pathlib import Path

OUT = Path(__file__).parent / 'claude'

S1 = '11111111-aaaa-4bbb-8ccc-000000000001'  # alpha, rich session
S2 = '22222222-aaaa-4bbb-8ccc-000000000002'  # alpha, sdk + background
S3 = '33333333-aaaa-4bbb-8ccc-000000000003'  # beta, chinese
S4 = '44444444-aaaa-4bbb-8ccc-000000000004'  # alpha, history only (transcript deleted)
S5 = '55555555-aaaa-4bbb-8ccc-000000000005'  # alpha, no prompt at all
S6 = '66666666-aaaa-4bbb-8ccc-000000000006'  # gamma, project only known from history

ALPHA = '/Users/me/Code/alpha'
BETA = '/Users/me/Code/beta'
GAMMA = '/Users/me/Code/gamma'


def enc(path: str) -> str:
    import re

    return re.sub(r'[^A-Za-z0-9-]', '-', path)


def ms(iso: str) -> int:
    return int(datetime.fromisoformat(iso.replace('Z', '+00:00')).timestamp() * 1000)


_uuid_n = 0


def uid() -> str:
    global _uuid_n
    _uuid_n += 1
    return f'{_uuid_n:08x}-0000-4000-8000-{_uuid_n:012x}'


def env(sid, ts, cwd, branch='main', parent=None, **extra):
    d = {
        'parentUuid': parent,
        'isSidechain': False,
        'userType': 'external',
        'entrypoint': 'cli',
        'cwd': cwd,
        'sessionId': sid,
        'version': '2.1.260',
        'gitBranch': branch,
        'uuid': uid(),
        'timestamp': ts,
    }
    d.update(extra)
    return d


def user(sid, ts, content, cwd=ALPHA, **extra):
    d = env(sid, ts, cwd, **extra)
    d.update({'type': 'user', 'message': {'role': 'user', 'content': content}})
    return d


def api_usage(inp=10, out=20, w5m=0, w1h=0, read=0, speed='standard', breakdown=True):
    """`message.usage` as Claude Code 2.1.2xx writes it. `breakdown=False` drops the 5m / 1h
    split of cache writes, like records written before it existed."""
    u = {
        'input_tokens': inp,
        'cache_creation_input_tokens': w5m + w1h,
        'cache_read_input_tokens': read,
        'output_tokens': out,
        'server_tool_use': {'web_search_requests': 0, 'web_fetch_requests': 0},
        'service_tier': 'standard',
        'cache_creation': {'ephemeral_1h_input_tokens': w1h, 'ephemeral_5m_input_tokens': w5m},
        'inference_geo': 'not_available',
        'iterations': [],
        'speed': speed,
    }
    if not breakdown:
        del u['cache_creation']
    return u


def assistant(sid, ts, blocks, cwd=ALPHA, model='claude-opus-5', branch='main', usage=None, msg=None):
    """One assistant record. Records of one API response (one per content block) pass the same
    `msg` key: they share `message.id`, `requestId` and the usage."""
    d = env(sid, ts, cwd, branch=branch)
    d['requestId'] = f'req_{msg}' if msg else 'req_' + uid()[:8]
    d['message'] = {
        'model': model,
        'id': f'msg_{msg}' if msg else 'msg_' + uid()[:8],
        'type': 'message',
        'role': 'assistant',
        'content': blocks,
        'stop_reason': 'end_turn',
        'usage': usage or api_usage(),
    }
    # Real files put `message` before the top-level `type`, so byte prefilters must not rely on
    # the first "type" key being the record type.
    d['type'] = 'assistant'
    return d


def tool_result(sid, ts, tool_use_id, content, cwd=ALPHA):
    d = user(sid, ts, [{'tool_use_id': tool_use_id, 'type': 'tool_result', 'content': content}], cwd=cwd)
    d['toolUseResult'] = {'stdout': content if isinstance(content, str) else '', 'stderr': ''}
    return d


def dumps(o) -> str:
    return json.dumps(o, ensure_ascii=False, separators=(',', ':'))


def write_jsonl(path: Path, records):
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, 'w', encoding='utf-8') as fp:
        for r in records:
            fp.write(r if isinstance(r, str) else dumps(r))
            fp.write('\n')


def session_1():
    sid = S1
    tu_bash1, tu_read, tu_bash2 = 'toolu_01bash1', 'toolu_01read1', 'toolu_01bash2'
    return [
        {
            'type': 'file-history-snapshot',
            'messageId': uid(),
            'snapshot': {'messageId': uid(), 'trackedFileBackups': {}, 'timestamp': '2026-09-01T08:00:00.000Z'},
            'isSnapshotUpdate': False,
        },
        {'type': 'mode', 'mode': 'normal', 'sessionId': sid},
        {'type': 'permission-mode', 'permissionMode': 'default', 'sessionId': sid},
        user(
            sid,
            '2026-09-01T08:00:00.000Z',
            [
                {
                    'type': 'text',
                    'text': '<local-command-caveat>Caveat: The messages below were generated by the user while running local commands.</local-command-caveat>',
                }
            ],
            isMeta=True,
        ),
        user(
            sid,
            '2026-09-01T08:00:01.000Z',
            '<command-message>init is running…</command-message>\n<command-name>/init</command-name>\n<command-args>--force</command-args>',
            promptId=uid(),
            permissionMode='default',
            origin={'kind': 'human'},
            promptSource='typed',
        ),
        # response A: one API call written as three records (thinking, text, tool_use)
        assistant(
            sid,
            '2026-09-01T08:00:05.000Z',
            [{'type': 'thinking', 'thinking': '', 'signature': 'sig'}],
            msg='s1A',
            usage=api_usage(3, 400, w1h=2000, read=10000),
        ),
        assistant(
            sid,
            '2026-09-01T08:00:06.000Z',
            [{'type': 'text', 'text': "I'll set things up."}],
            msg='s1A',
            usage=api_usage(3, 400, w1h=2000, read=10000),
        ),
        assistant(
            sid,
            '2026-09-01T08:00:07.000Z',
            [
                {
                    'type': 'tool_use',
                    'id': tu_bash1,
                    'name': 'Bash',
                    'input': {'command': "ls -la\nfind . -name '*.rs'", 'description': 'List files'},
                }
            ],
            msg='s1A',
            usage=api_usage(3, 400, w1h=2000, read=10000),
        ),
        tool_result(sid, '2026-09-01T08:00:08.000Z', tu_bash1, 'total 0\nsrc\nCargo.toml'),
        assistant(
            sid,
            '2026-09-01T08:00:10.000Z',
            [
                {
                    'type': 'tool_use',
                    'id': tu_read,
                    'name': 'Read',
                    'input': {'file_path': '/Users/me/Code/alpha/Cargo.toml', 'limit': 40},
                },
                {'type': 'text', 'text': 'Here is the plan: refactor the parser.'},
            ],
            usage=api_usage(2, 300, w1h=500, read=12000),
        ),
        tool_result(sid, '2026-09-01T08:00:11.000Z', tu_read, [{'type': 'text', 'text': '[package]\nname = "alpha"'}]),
        {'type': 'permission-mode', 'permissionMode': 'bypassPermissions', 'sessionId': sid},
        user(
            sid,
            '2026-09-01T09:30:00.000Z',
            [
                {
                    'type': 'text',
                    'text': '<system-reminder>\nremember to be nice\n</system-reminder>\nPlease refactor the parser to handle nested arrays',
                }
            ],
            promptId=uid(),
            permissionMode='bypassPermissions',
            origin={'kind': 'human'},
            promptSource='typed',
        ),
        {
            'parentUuid': uid(),
            'isSidechain': False,
            'attachment': {
                'type': 'file',
                'filename': '/Users/me/Code/alpha/README.md',
                'content': {
                    'type': 'text',
                    'file': {
                        'filePath': '/Users/me/Code/alpha/README.md',
                        'content': '# alpha\n\nparser parser parser (attachments are never searched)\n',
                    },
                },
            },
            'type': 'attachment',
            'uuid': uid(),
            'timestamp': '2026-09-01T09:30:00.100Z',
            'sessionId': sid,
        },
        user(
            sid,
            '2026-09-01T10:00:00.000Z',
            [{'type': 'image', 'source': {'type': 'base64', 'media_type': 'image/png', 'data': 'iVBORw0KGgo='}}],
        ),
        user(sid, '2026-09-01T10:00:00.010Z', '[Image: source: clipboard]'),
        user(
            sid,
            '2026-09-01T10:00:00.020Z',
            'What is in this screenshot?',
            promptId=uid(),
            origin={'kind': 'human'},
            promptSource='typed',
        ),
        assistant(
            sid,
            '2026-09-01T10:00:05.000Z',
            [
                {'type': 'thinking', 'thinking': 'The screenshot shows a terminal window.', 'signature': 'sig'},
                {'type': 'text', 'text': 'It shows a terminal running cargo test.'},
            ],
            usage=api_usage(1, 200, w5m=100, read=13000, breakdown=False),
        ),
        assistant(
            sid,
            '2026-09-01T10:00:06.000Z',
            [
                {
                    'type': 'tool_use',
                    'id': tu_bash2,
                    'name': 'Bash',
                    'input': {
                        'command': 'cargo test -p alpha 2>&1 | tail -5',
                        'description': 'Run the tests',
                        'timeout': 120000,
                    },
                }
            ],
            # the context peaks here; a compaction shrinks it before the last reply
            usage=api_usage(1, 100, read=40000, speed='fast'),
        ),
        tool_result(sid, '2026-09-01T10:00:09.000Z', tu_bash2, 'running 3 tests\ntest result: ok. 3 passed'),
        dict(
            user(sid, '2026-09-01T10:01:00.000Z', 'Explore the repo and report back', agentId='a1b2c3'),
            isSidechain=True,
        ),
        {
            'parentUuid': uid(),
            'isSidechain': False,
            'type': 'system',
            'subtype': 'turn_duration',
            'durationMs': 1234,
            'timestamp': '2026-09-01T10:01:30.000Z',
            'uuid': uid(),
            'sessionId': sid,
            'entrypoint': 'cli',
            'cwd': ALPHA,
            'version': '2.1.260',
            'gitBranch': 'main',
        },
        '{this line is not valid json',
        {
            'type': 'file-history-delta',
            'messageId': uid(),
            'snapshotMessageId': uid(),
            'trackingPath': '/Users/me/Code/alpha/src/parse.rs',
            'backup': {'backupFileName': None, 'version': 1},
            'timestamp': '2026-09-01T10:02:00.000Z',
        },
        {
            'type': 'queue-operation',
            'operation': 'enqueue',
            'timestamp': '2026-09-01T10:02:10.000Z',
            'sessionId': sid,
            'content': 'queued prompt text',
        },
        assistant(
            sid,
            '2026-09-02T11:00:00.000Z',
            [
                {'type': 'thinking', 'thinking': '', 'signature': 'sig'},
                {'type': 'text', 'text': 'Done. The parser now handles nested arrays; 14 tests pass.'},
            ],
            branch='feat/parser',
            usage=api_usage(5, 50, w1h=300, read=14000),
        ),
        {'type': 'last-prompt', 'lastPrompt': 'What is in this screenshot?', 'leafUuid': uid(), 'sessionId': sid},
        {
            'type': 'cost-state',
            'sessionId': sid,
            'totalCostUSD': 1.2345,
            'totalAPIDuration': 1000,
            'totalToolDuration': 200,
            'totalLinesAdded': 12,
            'totalLinesRemoved': 3,
            'totalDuration': 3600000,
            'startTime': ms('2026-09-01T08:00:00.000Z'),
            'modelUsage': {'claude-opus-5': {'inputTokens': 15, 'outputTokens': 70, 'costUSD': 1.2345}},
        },
        {'type': 'ai-title', 'aiTitle': 'parser-nested-arrays', 'sessionId': sid},
        {'type': 'custom-title', 'customTitle': 'Parser refactor', 'sessionId': sid},
        {'type': 'agent-name', 'agentName': 'Parser refactor', 'sessionId': sid},
        {
            'type': 'pr-link',
            'sessionId': sid,
            'prNumber': 7,
            'prUrl': 'https://github.com/me/alpha/pull/7',
            'prRepository': 'me/alpha',
            'timestamp': '2026-09-02T11:05:00.000Z',
        },
        {'type': 'atis-latch', 'atis': 'v1.opaque', 'sessionId': sid},
    ]


def session_1_subagent():
    return [
        dict(
            user(S1, '2026-09-01T10:01:00.500Z', 'Explore the repo and report back', agentId='a1b2c3'), isSidechain=True
        ),
        dict(
            assistant(
                S1,
                '2026-09-01T10:01:05.000Z',
                [{'type': 'text', 'text': 'The repo has a parser crate (subagent reply).'}],
                model='claude-sonnet-5',
                usage=api_usage(50, 500, w5m=1000),
            ),
            isSidechain=True,
        ),
    ]


def session_2():
    sid = S2
    return [
        user(
            sid,
            '2026-09-05T12:00:00.000Z',
            [{'type': 'text', 'text': 'Say hello in exactly three words.'}],
            entrypoint='sdk-cli',
            sessionKind='bg',
            promptSource='sdk',
            promptId=uid(),
        ),
        assistant(
            sid,
            '2026-09-05T12:00:02.000Z',
            [{'type': 'text', 'text': 'Hello there friend.'}],
            model='claude-haiku-4-5-20251001',
        ),
        # written by Claude Code itself (interrupts, errors): no API call, never priced
        assistant(sid, '2026-09-05T12:00:03.000Z', [], model='<synthetic>', usage=api_usage(0, 0)),
        {'type': 'last-prompt', 'lastPrompt': 'Say hello in exactly three words.', 'leafUuid': uid(), 'sessionId': sid},
    ]


def session_3():
    sid = S3
    tu = 'toolu_03grep1'
    return [
        user(
            sid,
            '2026-09-10T02:00:00.000Z',
            '帮我重构一下解析器，处理嵌套数组',
            cwd=BETA,
            branch='master',
            promptId=uid(),
            origin={'kind': 'human'},
            promptSource='typed',
        ),
        assistant(
            sid,
            '2026-09-10T02:00:03.000Z',
            [
                # a thinking block that kept its text (most keep only the signature); "核对" is
                # only here, so text search must not find it
                {'type': 'thinking', 'thinking': '先核对现有实现，再动手修改。', 'signature': 'sig'},
                {'type': 'text', 'text': '好的，我先看看现有的解析器实现。'},
                {
                    'type': 'tool_use',
                    'id': tu,
                    'name': 'Grep',
                    'input': {'pattern': 'fn parse', 'path': 'src', '-n': True},
                },
            ],
            cwd=BETA,
            branch='master',
        ),
        tool_result(sid, '2026-09-10T02:00:04.000Z', tu, 'src/parse.rs:12:fn parse_line', cwd=BETA),
        # user-side text the user did not type: neither opens a turn (both still count as prompts
        # for the reference script, which only looks at isMeta / isSidechain)
        user(
            sid,
            '2026-09-10T02:10:00.000Z',
            '后台任务已结束：全部检查通过',
            cwd=BETA,
            branch='master',
            origin={'kind': 'task-notification'},
            promptSource='system',
        ),
        dict(
            env(sid, '2026-09-10T02:19:59.000Z', BETA, branch='master'),
            type='system',
            subtype='compact_boundary',
            content='Conversation compacted',
            compactMetadata={'trigger': 'manual', 'preTokens': 1000},
        ),
        user(
            sid,
            '2026-09-10T02:20:00.000Z',
            '本会话延续自之前的对话，摘要：用户请求整理数据结构。',
            cwd=BETA,
            branch='master',
            isCompactSummary=True,
            isVisibleInTranscriptOnly=True,
        ),
        assistant(
            sid,
            '2026-09-10T02:30:00.000Z',
            [{'type': 'text', 'text': '解析器已经重构完成，嵌套数组现在可以正确处理。'}],
            cwd=BETA,
            branch='master',
        ),
        user(
            sid,
            '2026-09-10T03:00:00.000Z',
            '谢谢',
            cwd=BETA,
            branch='master',
            promptId=uid(),
            origin={'kind': 'human'},
            promptSource='typed',
        ),
        {'type': 'ai-title', 'aiTitle': 'parser-refactor', 'sessionId': sid},
    ]


def session_5():
    sid = S5
    return [
        {'type': 'mode', 'mode': 'normal', 'sessionId': sid},
        {'type': 'permission-mode', 'permissionMode': 'plan', 'sessionId': sid},
    ]


def history_rows():
    t = ms
    return [
        # beta, before history recorded session ids: two anonymous groups split on a >2h gap
        {
            'display': 'design a plagiarism checker',
            'pastedContents': {},
            'timestamp': t('2025-06-01T00:00:00Z'),
            'project': BETA,
        },
        {
            'display': 'use chroma as the vector db',
            'pastedContents': {},
            'timestamp': t('2025-06-01T00:30:00Z'),
            'project': BETA,
        },
        {'display': '/clear', 'pastedContents': {}, 'timestamp': t('2025-06-01T05:30:00Z'), 'project': BETA},
        {'display': 'now add a CLI', 'pastedContents': {}, 'timestamp': t('2025-06-01T05:31:00Z'), 'project': BETA},
        # alpha S4: transcript deleted, recovered from history with pasted text
        {
            'display': '/model opus',
            'pastedContents': {},
            'timestamp': t('2026-08-20T01:00:00Z'),
            'project': ALPHA,
            'sessionId': S4,
        },
        {
            'display': 'Fix the flaky test\n\n[Pasted text #1 +3 lines]',
            'pastedContents': {'1': {'id': 1, 'type': 'text', 'content': 'line1\nline2\nline3'}},
            'timestamp': t('2026-08-20T01:01:00Z'),
            'project': ALPHA,
            'sessionId': S4,
        },
        {
            'display': '[Pasted text #2 +2 lines] and explain',
            'pastedContents': {'2': {'id': 2, 'type': 'text', 'contentHash': 'deadbeef01234567'}},
            'timestamp': t('2026-08-20T02:00:00Z'),
            'project': ALPHA,
            'sessionId': S4,
        },
        {
            'display': '[Pasted text #3 +9 lines]',
            'pastedContents': {'3': {'id': 3, 'type': 'text', 'contentHash': '0000missinghash0'}},
            'timestamp': t('2026-08-20T02:30:00Z'),
            'project': ALPHA,
            'sessionId': S4,
        },
        # alpha S1: transcript exists, history is ignored for it
        {
            'display': '/init --force',
            'pastedContents': {},
            'timestamp': t('2026-09-01T08:00:01Z'),
            'project': ALPHA,
            'sessionId': S1,
        },
        {
            'display': 'Please refactor the parser to handle nested arrays',
            'pastedContents': {},
            'timestamp': t('2026-09-01T09:30:00Z'),
            'project': ALPHA,
            'sessionId': S1,
        },
        {
            'display': 'What is in this screenshot?',
            'pastedContents': {},
            'timestamp': t('2026-09-01T10:00:00Z'),
            'project': ALPHA,
            'sessionId': S1,
        },
        # gamma: project directory never existed / already removed
        {
            'display': 'hello gamma',
            'pastedContents': {},
            'timestamp': t('2026-09-12T00:00:00Z'),
            'project': GAMMA,
            'sessionId': S6,
        },
        # junk that must be ignored
        {'display': 'no project field', 'timestamp': t('2026-09-12T00:01:00Z')},
        'not json at all',
    ]


def model_catalog():
    out = OUT.parent / 'model-catalog'
    out.mkdir(exist_ok=True)

    def model(id, window):
        return {
            'id': id,
            'runtime': {'max_input_tokens': window},
            'thinking': {'enabled': True},
            'capabilities': ['vision'],
        }

    files = {
        '00000000-0000-4000-8000-000000000001-test-cc.json': {
            'version': 2,
            'fetchedAt': 1793664000000,
            'staleAt': 1793667600000,
            'catalog': {
                'surface': 'cc',
                'config': {
                    'id': 'cc',
                    'models': [
                        model('claude-opus-5-5', 1000000),
                        model('claude-opus-5', 1000000),
                        model('claude-haiku-4-5-20251001', 200000),
                        model('claude-opus-6', 1000000),
                    ],
                },
            },
        },
        'published-00000000000000000000000000000000.json': {
            'version': 2,
            'fetchedAt': 1793577600000,
            'documentBytes': 'placeholder',
            'document': {
                'surfaces': {
                    'cc': {
                        'model_selector_config': [{'id': 'cc', 'models': [model('claude-opus-4-1-20250805', 200000)]}]
                    },
                    'chat': {'model_selector_config': [{'models': [model('claude-opus-4-5-20251101', 500000)]}]},
                }
            },
        },
        'published-floor.json': {'version': 1, 'sources': {}},
    }
    for name, value in files.items():
        (out / name).write_text(json.dumps(value, indent=2) + '\n')


def main():
    model_catalog()
    if OUT.exists():
        shutil.rmtree(OUT)
    projects = OUT / 'projects'
    alpha, beta = projects / enc(ALPHA), projects / enc(BETA)
    write_jsonl(alpha / f'{S1}.jsonl', session_1())
    write_jsonl(alpha / S1 / 'subagents' / 'agent-a1b2c3.jsonl', session_1_subagent())
    (alpha / S1 / 'subagents' / 'agent-a1b2c3.meta.json').write_text(
        dumps({'agentType': 'Explore', 'description': 'Explore the repo', 'toolUseId': 'toolu_x', 'spawnDepth': 1})
    )
    write_jsonl(alpha / f'{S2}.jsonl', session_2())
    write_jsonl(alpha / f'{S5}.jsonl', session_5())
    write_jsonl(beta / f'{S3}.jsonl', session_3())
    (alpha / 'memory').mkdir()
    (alpha / 'memory' / 'MEMORY.md').write_text('- not a transcript\n')
    (alpha / 'notes.txt').write_text('not a transcript either\n')
    write_jsonl(OUT / 'history.jsonl', history_rows())
    (OUT / 'paste-cache').mkdir()
    (OUT / 'paste-cache' / 'deadbeef01234567.txt').write_text('cached paste')
    print(f'wrote {OUT}')


# Kept outside the discovery tree so existing index/parity fixtures stay unchanged.
reader_rows = [
    {'type': 'user', 'message': {'content': '<system-reminder>noise</system-reminder>修复问题'}},
    {
        'type': 'assistant',
        'message': {
            'content': [
                {'type': 'thinking', 'thinking': 'private'},
                {'type': 'text', 'text': '我先检查'},
                {'type': 'tool_use', 'name': 'Read', 'id': 'r1'},
            ]
        },
    },
    {
        'type': 'user',
        'message': {
            'content': [{'type': 'tool_result', 'content': 'huge output'}, {'type': 'text', 'text': 'tool noise'}]
        },
    },
    {
        'type': 'assistant',
        'uuid': 'tool-1',
        'message': {
            'content': [
                {'type': 'tool_use', 'name': 'Bash', 'id': 'b1'},
                {'type': 'tool_use', 'name': 'Bash', 'id': 'b2'},
            ]
        },
    },
    {
        'type': 'assistant',
        'uuid': 'tool-1',
        'message': {
            'content': [
                {'type': 'tool_use', 'name': 'Bash', 'id': 'b1'},
                {'type': 'tool_use', 'name': 'Bash', 'id': 'b2'},
            ]
        },
    },
    {'type': 'user', 'isMeta': True, 'message': {'content': 'injected skill'}},
    {'type': 'user', 'origin': {'kind': 'task-notification'}, 'message': {'content': 'background result'}},
    {'type': 'user', 'isCompactSummary': True, 'message': {'content': 'compacted context'}},
    {'type': 'assistant', 'message': {'id': 'final1', 'content': [{'type': 'text', 'text': '完成。'}]}},
    {
        'type': 'assistant',
        'message': {
            'id': 'final1',
            'content': [{'type': 'text', 'text': '```rust\nlet x = 1;\n```'}],
            'stop_reason': 'end_turn',
        },
    },
    {'type': 'system', 'subtype': 'turn_duration'},
    {'type': 'user', 'message': {'content': '继续'}},
    {
        'type': 'assistant',
        'message': {'content': [{'type': 'text', 'text': '正在修改'}, {'type': 'tool_use', 'name': 'Edit'}]},
    },
    'broken json',
    {'type': 'user', 'message': {'content': '[Request interrupted by user]'}},
    {'type': 'user', 'message': {'content': [{'type': 'image', 'source': {'data': 'base64-noise'}}]}},
    {'type': 'assistant', 'message': {'content': [{'type': 'text', 'text': '这是一张图片。'}]}},
]


# Conversation-specific records do not change the discovery/index fixtures.
def conversation_rows():
    def u(text, **kw):
        return dict(type='user', message={'content': text}, **kw)

    def a(blocks, mid=None, **kw):
        return dict(type='assistant', message={'id': mid, 'content': blocks}, **kw)

    def text(t):
        return {'type': 'text', 'text': t}

    call = {
        'type': 'tool_use',
        'id': 'bash',
        'name': 'Bash',
        'input': {'timeout': 1000, 'command': 'echo needle', 'description': 'inspect'},
    }
    return [
        a([text('startup')]),
        u([text('first needle'), {'type': 'image', 'source': {'data': 'YWJj'}}], uuid='prompt'),
        u('duplicate', uuid='prompt'),
        u('injected', isMeta=True),
        a(
            [
                {'type': 'thinking', 'thinking': '', 'signature': 'sig'},
                {'type': 'thinking', 'thinking': 'think needle'},
                text('working'),
                call,
            ],
            'work',
        ),
        u([{'type': 'tool_result', 'tool_use_id': 'bash', 'content': 'line\n' * 900 + 'needle', 'is_error': True}]),
        a([{'type': 'tool_use', 'id': 'read', 'name': 'Read', 'input': {'file_path': '/tmp/a'}}]),
        u([{'type': 'tool_result', 'tool_use_id': 'read', 'content': [text('array result')]}]),
        u([{'type': 'tool_result', 'tool_use_id': 'missing', 'content': 'orphan'}]),
        a([text('reply needle')], 'final'),
        a([text('second block')], 'final'),
        {'type': 'system', 'subtype': 'turn_duration', 'durationMs': 100},
        {'type': 'system', 'subtype': 'turn_duration', 'durationMs': 200},
        u('second'),
        u('[Request interrupted by user]\n', interruptedMessageId='x'),
        u('task needle', origin={'kind': 'task-notification'}),
        a([text('API Error: unavailable')], isApiErrorMessage=True),
        {'type': 'system', 'subtype': 'compact_boundary'},
        u('summary needle', isCompactSummary=True),
        'broken json',
    ]


# Which user records open a turn, kept outside the discovery tree like the two files above. The
# detail panel, the TXT export and the indexer's prompt rows must agree on every case here.
def turn_rule_rows():
    def rec(kind, uuid, minute, content, sec=0, **kw):
        d = {
            'type': kind,
            'uuid': uuid,
            'timestamp': f'2026-11-15T10:{minute:02d}:{sec:02d}.000Z',
            'isSidechain': False,
        }
        d.update(kw)
        d['message'] = {'role': kind, 'content': content}
        if kind == 'assistant':
            calls = any(b['type'] == 'tool_use' for b in content)
            d['message'].update(id=f'msg_{uuid}', stop_reason='tool_use' if calls else 'end_turn')
        return d

    def reply(uuid, minute, text, sec=0):
        return rec('assistant', uuid, minute, [{'type': 'text', 'text': text}], sec=sec)

    def text(t):
        return {'type': 'text', 'text': t}

    plan = '# 整理索引的计划\n\n## 步骤\n\n1. 先写行为测试\n2. 再改解析器'
    return [
        # what Claude Code writes after a plan is accepted and the context cleared: turn 1
        # (brief decision 24); it is the only automatic record that opens a turn
        rec(
            'user',
            'u-plan',
            0,
            f'Implement the following plan:\n\n{plan}',
            origin={'kind': 'auto-continuation'},
            planContent=plan,
            queueSkipAttachments=True,
        ),
        reply('a-plan', 0, '按计划开始', sec=30),
        rec('user', 'u-first', 1, '第一个问题'),
        reply('a-first', 2, '第一个回答'),
        rec('assistant', 'a-call', 3, [{'type': 'tool_use', 'id': 'toolu_rule1', 'name': 'Bash', 'input': {}}]),
        # a tool result and a typed prompt sharing a uuid: only records of the same group collide
        rec('user', 'u-shared', 4, [{'tool_use_id': 'toolu_rule1', 'type': 'tool_result', 'content': 'ok'}]),
        rec('user', 'u-shared', 5, '工具结果之后的同 uuid 提问'),
        reply('a-shared', 6, '收到'),
        # a sidechain record of a main file is dropped, but its uuid is taken
        rec('user', 'u-side', 7, '旁支里的文字', isSidechain=True),
        rec('user', 'u-side', 8, '旁支之后的同 uuid 提问'),
        # a record written twice opens one turn
        rec('user', 'u-twice', 9, '重复写入的提问'),
        rec('user', 'u-twice', 10, '重复写入的提问'),
        reply('a-twice', 11, '只回答一次'),
        # an image injected by the harness takes its uuid too, though it has no text
        rec('user', 'u-meta-image', 12, [{'type': 'image', 'source': {'data': 'YWJj'}}], isMeta=True),
        rec('user', 'u-meta-image', 13, '图片之后的同 uuid 提问'),
        # a slash command opens a turn, its output does not (brief decision 25)
        rec(
            'user',
            'u-command',
            14,
            '<command-name>/model</command-name>\n            <command-message>model</command-message>\n'
            '            <command-args>default</command-args>',
            promptId='p-command',
        ),
        rec(
            'user',
            'u-command-out',
            15,
            '<local-command-stdout>Set model to Opus 4.7</local-command-stdout>',
            promptId='p-command',
        ),
        # neither does the output of a `!` shell command
        rec('user', 'u-bash', 16, '<bash-input>node generate_pdf.mjs</bash-input>', promptId='p-bash'),
        rec(
            'user',
            'u-bash-out',
            17,
            '<bash-stdout></bash-stdout><bash-stderr>Error: Cannot find module\n</bash-stderr>',
            promptId='p-bash',
        ),
        # the other automatic continuation, written when a usage limit resets, opens none
        rec(
            'user',
            'u-limit',
            17,
            'Your claude.ai usage limit has reset. Continue the task you were working on when the limit was '
            'reached; do not repeat work that is already complete.',
            sec=30,
            isMeta=True,
            origin={'kind': 'auto-continuation'},
            promptSource='system',
            turnOrigin='auto_continuation',
        ),
        rec('user', 'u-last', 18, [text('最后一个问题'), {'type': 'image', 'source': {'data': 'YWJj'}}]),
        reply('a-last', 19, '正在处理'),
        rec('user', 'u-stop', 20, '[Request interrupted by user]', interruptedMessageId='a-last'),
    ]


# Kept outside discovery fixtures so existing session/count assertions stay independent.
def iteration_rows():
    message = {
        'type': 'message',
        'input_tokens': 2,
        'output_tokens': 223,
        'cache_creation_input_tokens': 100,
        'cache_read_input_tokens': 364422,
        'cache_creation': {'ephemeral_5m_input_tokens': 20, 'ephemeral_1h_input_tokens': 80},
    }
    zero = {
        key: 0 for key in ('input_tokens', 'output_tokens', 'cache_creation_input_tokens', 'cache_read_input_tokens')
    }
    # Real broken responses still have nonzero outer cache_creation detail.
    zero.update(cache_creation=message['cache_creation'], iterations=[message])
    compaction = {
        'type': 'compaction',
        'input_tokens': 180000,
        'output_tokens': 3500,
        'cache_creation_input_tokens': 1000,
        'cache_read_input_tokens': 10000,
    }
    last = {
        'type': 'message',
        'input_tokens': 23000,
        'output_tokens': 1000,
        'cache_creation_input_tokens': 500,
        'cache_read_input_tokens': 2000,
        'cache_creation': {'ephemeral_5m_input_tokens': 200, 'ephemeral_1h_input_tokens': 300},
    }
    compact_usage = dict(last, iterations=[compaction, last], server_tool_use={'web_search_requests': 2})
    for i, usage in enumerate([zero, compact_usage]):
        yield {
            'type': 'assistant',
            'uuid': f'iteration-{i}',
            'timestamp': '2026-11-16T10:00:00Z',
            'message': {
                'id': f'iteration-{i}',
                'model': 'claude-sonnet-5',
                'role': 'assistant',
                'content': [{'type': 'text', 'text': 'done'}],
                'usage': usage,
            },
        }


def cache_store_rows():
    yield {'type': 'user', 'uuid': 'prompt', 'message': {'content': 'Check cache facts'}}
    for i in range(3):
        yield {
            'type': 'api-request',
            'id': f'request-{i}',
            'querySource': 'repl_main_thread',
            'shapeHash': 'shape',
            'keep': i,
            'tail': ['hash'],
            'params': {'betas': []},
        }
        yield {
            'type': 'assistant',
            'uuid': f'block-{i}',
            'parentUuid': 'prompt' if i == 0 else f'block-{i - 1}',
            'requestRef': f'request-{i}',
            'timestamp': f'2026-11-17T10:00:0{i}Z',
            'message': {
                'id': f'message-{i}',
                'model': 'claude-sonnet-5',
                'content': [],
                'usage': {'cache_creation_input_tokens': 50000, 'output_tokens': 10},
            },
        }


# ---------------------------------------------------------------------------------------------
# Codex: a fake ~/.codex (CODEX_HOME) with the state and history databases, plain / compressed /
# archived rollouts, history.jsonl and session_index.jsonl. Shapes follow Codex CLI 0.171
# (structure export in tmp/2026-11-23-codex-integration/cdx-p1-probe/structure/).
#
# `rollout_path` values start with CODEX_HOME_MARK; the tests replace it with the sandbox root
# (tests/common/mod.rs, codex_sandbox). C_STALE keeps a path outside it on purpose.

CODEX_OUT = Path(__file__).parent / 'codex'
CODEX_MIN_OUT = Path(__file__).parent / 'codex_minimal'
CODEX_HOME_MARK = '/CODEX_HOME'

WORK_ALPHA = '/Users/me/Work/alpha'  # same last component as ALPHA, another project
DELTA = '/Users/me/Code/delta'  # only Codex sessions
QUOTED = "/Users/me/My Code/O'Brien"


def cid(n: int) -> str:
    return f'019a{n:04x}-c0de-7000-8000-{n:012x}'


C_CLI = cid(1)  # alpha, named, two prompts, parent of two subagents
C_VSCODE = cid(2)  # alpha, source vscode but codex-tui: a terminal session; compressed; name only in session_index
C_ARCH = cid(3)  # beta, archived plain
C_ARCHZ = cid(4)  # /Users/me/Work/alpha, archived compressed: rollout_path ends with .zst
C_EXEC = cid(5)  # codex exec
C_SUB = cid(6)  # subagent of C_CLI (structured source, thread_source subagent)
C_FORK = cid(7)  # fork of C_CLI
C_ORPHAN = cid(8)  # fork of GONE, whose record is gone: cannot be resumed
C_SUBFORK = cid(9)  # subagent of C_CLI and fork of C_FORK at once, compressed
C_APP = cid(10)  # app-server client, thread_source empty
C_PROBE = cid(11)  # another app-server client
C_ODD = cid(12)  # source and originator nobody knows; not in the history database
C_NOFILE = cid(13)  # its rollout is nowhere
C_STALE = cid(14)  # rollout_path points to another machine's home; the file is found by its uuid
C_UNZIPPED = cid(15)  # rollout_path ends with .zst, the file was decompressed since
C_QUOTE = cid(16)  # cwd with a space and a single quote
C_NOCWD = cid(17)  # no working directory recorded
C_TWIN = S1  # same native id as Claude's S1
H_GONE = cid(20)  # only in history.jsonl: never seen in the state database
GONE = cid(99)  # nowhere at all


def unix_s(iso: str) -> int:
    return ms(iso) // 1000


def codex_threads():
    """One dict per thread of the state database, with what its rollout and the side files hold."""
    base = dict(
        source='cli',
        originator='codex-tui',
        thread_source='user',
        model='gpt-5.5',
        effort='medium',
        version='0.171.0',
        branch='main',
        form='plain',
        where='sessions',
        path='exact',
        name=None,
        first='',
        archived=0,
        fork_of=None,
        parent=None,
        nickname=None,
        role=None,
        agent_path=None,
        history_db=True,
        tokens=1000,
        cwd=ALPHA,
    )
    threads = [
        dict(
            id=C_CLI,
            created='2026-09-20T10:00:00Z',
            recency='2026-09-20T11:00:00Z',
            updated='2026-09-20T11:05:00Z',
            name='Fix the parser',
            first='fix the parser in alpha\nand add tests',
            effort='high',
            tokens=12345,
        ),
        dict(
            id=C_VSCODE,
            source='vscode',
            created='2026-09-19T09:00:00Z',
            recency='2026-09-19T09:30:00Z',
            updated='2026-09-19T09:30:00Z',
            first='review the vscode flow',
            form='zst',
        ),
        dict(
            id=C_ARCH,
            cwd=BETA,
            created='2026-09-18T08:00:00Z',
            recency='2026-09-18T08:20:00Z',
            updated='2026-09-21T12:00:00Z',
            first='archived plain work',
            archived=1,
            where='archived',
        ),
        dict(
            id=C_ARCHZ,
            cwd=WORK_ALPHA,
            created='2026-09-17T08:00:00Z',
            recency='2026-09-17T08:10:00Z',
            updated='2026-09-21T12:00:01Z',
            first='archived compressed work',
            archived=1,
            where='archived',
            form='zst',
            path='zst',
        ),
        dict(
            id=C_EXEC,
            source='exec',
            originator='codex_exec',
            created='2026-09-20T12:00:00Z',
            recency='2026-09-20T12:01:00Z',
            updated='2026-09-20T12:01:00Z',
            first='summarize the changelog',
        ),
        dict(
            id=C_SUB,
            thread_source='subagent',
            parent=C_CLI,
            nickname='Sagan',
            agent_path='/root/data',
            created='2026-09-20T10:10:00Z',
            recency='2026-09-20T10:20:00Z',
            updated='2026-09-20T10:20:00Z',
        ),
        dict(
            id=C_FORK,
            fork_of=C_CLI,
            created='2026-09-20T13:00:00Z',
            recency='2026-09-20T13:30:00Z',
            updated='2026-09-20T13:30:00Z',
            first='try the other approach',
        ),
        dict(
            id=C_ORPHAN,
            fork_of=GONE,
            created='2026-09-20T14:00:00Z',
            recency='2026-09-20T14:30:00Z',
            updated='2026-09-20T14:30:00Z',
            first='fork of a deleted thread',
        ),
        dict(
            id=C_SUBFORK,
            thread_source='subagent',
            parent=C_CLI,
            fork_of=C_FORK,
            nickname='Jason',
            agent_path='/root/support',
            form='zst',
            created='2026-09-20T13:10:00Z',
            recency='2026-09-20T13:20:00Z',
            updated='2026-09-20T13:20:00Z',
        ),
        dict(
            id=C_APP,
            source='vscode',
            originator='vibench_dispatcher',
            thread_source=None,
            cwd=DELTA,
            created='2026-09-16T08:00:00Z',
            recency='2026-09-16T08:30:00Z',
            updated='2026-09-16T08:30:00Z',
            first='dispatched task',
        ),
        dict(
            id=C_PROBE,
            originator='probe',
            cwd=DELTA,
            created='2026-09-16T09:00:00Z',
            recency='2026-09-16T09:05:00Z',
            updated='2026-09-16T09:05:00Z',
            first='probe task',
        ),
        dict(
            id=C_ODD,
            source='mystery',
            originator=None,
            thread_source=None,
            cwd=DELTA,
            created='2026-09-16T10:00:00Z',
            recency='2026-09-16T10:05:00Z',
            updated='2026-09-16T10:05:00Z',
            first='odd thread',
            history_db=False,
        ),
        dict(
            id=C_NOFILE,
            form=None,
            created='2026-09-15T08:00:00Z',
            recency='2026-09-15T08:05:00Z',
            updated='2026-09-15T08:05:00Z',
            first='thread without a record',
        ),
        dict(
            id=C_STALE,
            path='stale',
            created='2026-09-14T08:00:00Z',
            recency='2026-09-14T08:05:00Z',
            updated='2026-09-14T08:05:00Z',
            first='moved from another machine',
        ),
        dict(
            id=C_UNZIPPED,
            cwd=BETA,
            path='zst',
            created='2026-09-13T08:00:00Z',
            recency='2026-09-13T08:05:00Z',
            updated='2026-09-22T08:00:00Z',
            first='decompressed by a resume',
        ),
        dict(
            id=C_QUOTE,
            cwd=QUOTED,
            created='2026-09-12T08:00:00Z',
            recency='2026-09-12T08:05:00Z',
            updated='2026-09-12T08:05:00Z',
            first='quoted directory',
        ),
        dict(
            id=C_NOCWD,
            cwd='',
            created='2026-09-11T08:00:00Z',
            recency='2026-09-11T08:05:00Z',
            updated='2026-09-11T08:05:00Z',
            first='no working directory',
        ),
        dict(
            id=C_TWIN,
            created='2026-09-10T08:00:00Z',
            recency='2026-09-10T08:05:00Z',
            updated='2026-09-10T08:05:00Z',
            first='codex twin of a claude session',
        ),
    ]
    return [{**base, **t} for t in threads]


def rollout_name(t) -> str:
    return f'rollout-{t["created"][:19].replace(":", "-")}-{t["id"]}.jsonl'


def rollout_rel(t) -> str:
    """Where the file is, relative to CODEX_HOME (without .zst)."""
    if t['where'] == 'archived':
        return f'archived_sessions/{rollout_name(t)}'
    y, m, d = t['created'][:10].split('-')
    return f'sessions/{y}/{m}/{d}/{rollout_name(t)}'


def rollout_path(t) -> str:
    rel = rollout_rel(t)
    if t['path'] == 'stale':
        return f'/old-home/.codex/{rel}'
    if t['path'] == 'zst':
        return f'{CODEX_HOME_MARK}/{rel}.zst'
    return f'{CODEX_HOME_MARK}/{rel}'


def subagent_source(t) -> dict:
    return {
        'subagent': {
            'thread_spawn': {
                'parent_thread_id': t['parent'],
                'depth': 1,
                'agent_path': t['agent_path'],
                'agent_nickname': t['nickname'],
                'agent_role': None,
            }
        }
    }


def raw_source(t) -> str:
    return dumps(subagent_source(t)) if t['parent'] else t['source']


def rollout_records(t):
    payload = {
        'id': t['id'],
        'session_id': t['parent'] or t['id'],
        'timestamp': t['created'],
        'cwd': t['cwd'],
        'originator': t['originator'] or '',
        'cli_version': t['version'],
        'source': subagent_source(t) if t['parent'] else t['source'],
        'model_provider': 'openai',
        'base_instructions': {'text': 'You are Codex.'},
        'git': {'branch': t['branch'], 'commit_hash': 'abc123', 'repository_url': 'git@example.com:me/repo.git'},
        'history_mode': 'paginated',
    }
    if t['thread_source']:
        payload['thread_source'] = t['thread_source']
    if t['parent']:
        payload['parent_thread_id'] = t['parent']
        payload['agent_nickname'] = t['nickname']
        payload['agent_path'] = t['agent_path']
    if t['fork_of']:
        payload['forked_from_id'] = t['fork_of']
        # a subagent spawned with a copy of its parent's context has no base (fork_base None)
        if t.get('fork_base', 2) is not None:
            base = t.get('fork_base', 2)
            payload['forked_from_ordinal_exclusive'] = base
            payload['history_base'] = {'thread_id': t['fork_of'], 'end_ordinal_exclusive': base, 'end_byte_offset': 900}
    yield {'timestamp': t['created'], 'type': 'session_meta', 'payload': payload, 'ordinal': 0}
    yield {
        'timestamp': t['created'],
        'type': 'turn_context',
        'payload': {'cwd': t['cwd'], 'model': t['model'], 'effort': t['effort']},
        'ordinal': 1,
    }
    yield {
        'timestamp': t['created'],
        'type': 'event_msg',
        'payload': {'type': 'user_message', 'message': t['first'] or 'subagent task'},
        'ordinal': 2,
    }
    yield {
        'timestamp': t['recency'],
        'type': 'response_item',
        'payload': {'type': 'message', 'role': 'assistant', 'content': [{'type': 'output_text', 'text': 'done'}]},
        'ordinal': 3,
    }


def write_rollout(root: Path, t):
    if t['form'] is None:
        return
    path = root / rollout_rel(t)
    write_jsonl(path, rollout_records(t))
    if t['form'] == 'zst':
        from compression import zstd

        data = path.read_bytes()
        path.unlink()
        path.with_name(path.name + '.zst').write_bytes(zstd.compress(data, level=3))


# The threads table as Codex 0.171 creates it (columns added by its migrations at the end).
STATE_THREADS = """CREATE TABLE threads (
    id TEXT PRIMARY KEY,
    rollout_path TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    source TEXT NOT NULL,
    model_provider TEXT NOT NULL,
    cwd TEXT NOT NULL,
    title TEXT NOT NULL,
    sandbox_policy TEXT NOT NULL,
    approval_mode TEXT NOT NULL,
    tokens_used INTEGER NOT NULL DEFAULT 0,
    has_user_event INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    archived_at INTEGER,
    git_sha TEXT,
    git_branch TEXT,
    git_origin_url TEXT
, cli_version TEXT NOT NULL DEFAULT '', first_user_message TEXT NOT NULL DEFAULT '', agent_nickname TEXT, agent_role TEXT, memory_mode TEXT NOT NULL DEFAULT 'enabled', model TEXT, reasoning_effort TEXT, agent_path TEXT, created_at_ms INTEGER, updated_at_ms INTEGER, thread_source TEXT, preview TEXT NOT NULL DEFAULT '', recency_at INTEGER NOT NULL DEFAULT 0, recency_at_ms INTEGER NOT NULL DEFAULT 0, history_mode TEXT NOT NULL DEFAULT 'legacy', name TEXT, is_pinned INTEGER NOT NULL DEFAULT 0, thread_section_id TEXT, section_position INTEGER, section_entered_at_ms INTEGER, project_id TEXT, originator TEXT, daybreak_enabled BOOLEAN, creator_user_id TEXT, creator_account_id TEXT, attached_thread_parent_id TEXT)"""

STATE_EDGES = """CREATE TABLE thread_spawn_edges (
    parent_thread_id TEXT NOT NULL,
    child_thread_id TEXT NOT NULL PRIMARY KEY,
    status TEXT NOT NULL
)"""

SQLX = """CREATE TABLE _sqlx_migrations (
    version BIGINT PRIMARY KEY,
    description TEXT NOT NULL,
    installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    success BOOLEAN NOT NULL,
    checksum BLOB NOT NULL,
    execution_time BIGINT NOT NULL
)"""

HISTORY_TABLES = [
    """CREATE TABLE thread_history_projection_state (
    thread_id TEXT PRIMARY KEY,
    next_rollout_byte_offset INTEGER NOT NULL,
    next_rollout_ordinal INTEGER NOT NULL
)""",
    """CREATE TABLE thread_turns (
    thread_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    rollout_ordinal INTEGER NOT NULL,
    status TEXT NOT NULL,
    error_json TEXT,
    started_at INTEGER,
    completed_at INTEGER,
    duration_ms INTEGER,
    first_user_item_id TEXT,
    final_agent_item_id TEXT, rollout_byte_offset INTEGER, rollout_end_ordinal INTEGER, rollout_end_byte_offset INTEGER, root_turn_id TEXT,
    PRIMARY KEY (thread_id, turn_id)
)""",
    """CREATE TABLE thread_items (
    thread_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    item_id TEXT NOT NULL,
    rollout_ordinal INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    item_json TEXT NOT NULL, item_type TEXT NOT NULL DEFAULT '', updated_at_ordinal INTEGER NOT NULL DEFAULT 0, started_at_ms INTEGER, completed_at_ms INTEGER,
    PRIMARY KEY (thread_id, turn_id, item_id)
)""",
]


def new_db(path: Path, statements) -> sqlite3.Connection:
    path.parent.mkdir(parents=True, exist_ok=True)
    conn = sqlite3.connect(path)
    for s in statements:
        conn.execute(s)
    return conn


def write_state_db(root: Path, threads):
    conn = new_db(root / 'state_5.sqlite', [SQLX, STATE_THREADS, STATE_EDGES])
    for t in threads:
        created, updated, recency = ms(t['created']), ms(t['updated']), ms(t['recency'])
        title = t['first']
        conn.execute(
            """INSERT INTO threads (id, rollout_path, created_at, updated_at, source, model_provider, cwd, title,
                sandbox_policy, approval_mode, tokens_used, has_user_event, archived, archived_at, git_sha, git_branch,
                git_origin_url, cli_version, first_user_message, agent_nickname, agent_role, model, reasoning_effort,
                agent_path, created_at_ms, updated_at_ms, thread_source, preview, recency_at, recency_at_ms,
                history_mode, name, originator)
               VALUES (?, ?, ?, ?, ?, 'openai', ?, ?, '<omitted>', '<omitted>', ?, 0, ?, ?, 'abc123', ?,
                'git@example.com:me/repo.git', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'paginated', ?, ?)""",
            (
                t['id'],
                rollout_path(t),
                created // 1000,
                updated // 1000,
                raw_source(t),
                t['cwd'],
                title,
                t['tokens'],
                t['archived'],
                updated // 1000 if t['archived'] else None,
                t['branch'],
                t['version'],
                t['first'],
                t['nickname'],
                t['role'],
                t['model'],
                t['effort'],
                t['agent_path'],
                created,
                updated,
                t['thread_source'],
                t['first'],
                recency // 1000,
                recency,
                t['name'],
                t['originator'],
            ),
        )
        if t['parent']:
            conn.execute('INSERT INTO thread_spawn_edges VALUES (?, ?, ?)', (t['parent'], t['id'], 'open'))
    conn.commit()
    conn.close()


def write_history_db(root: Path, threads):
    """One turn with the thread's first prompt at ordinal 2 (a fork's base is 2, so it has no
    prefix of its parent); C_CLI has a second turn with the prompt history.jsonl has too."""
    conn = new_db(root / 'thread_history_1.sqlite', [SQLX] + HISTORY_TABLES)
    for t in (t for t in threads if t['history_db']):
        created = ms(t['created'])
        prompts = [t['first']] + (['now run the tests'] if t['id'] == C_CLI else [])
        for n, text in enumerate(prompts):
            turn, item, ordinal = f'turn-{n + 1}', f'item-{n + 1}', 2 + 3 * n
            conn.execute(
                'INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status, started_at, completed_at, rollout_end_ordinal) '
                "VALUES (?, ?, ?, 'completed', ?, ?, ?)",
                (t['id'], turn, ordinal, created // 1000 + n, ms(t['recency']) // 1000, ordinal + 1),
            )
            body = {
                'type': 'userMessage',
                'id': item,
                'clientId': None,
                'content': [{'type': 'text', 'text': text, 'text_elements': []}],
            }
            conn.execute(
                'INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, updated_at_ordinal) '
                "VALUES (?, ?, ?, ?, ?, ?, 'userMessage', ?)",
                (t['id'], turn, item, ordinal, created + n * 1000, dumps(body), ordinal),
            )
        conn.execute('INSERT INTO thread_history_projection_state VALUES (?, 900, ?)', (t['id'], 2 + 3 * len(prompts)))
    conn.commit()
    conn.close()


# ---------------------------------------------------------------------------------------------
# Codex conversations (P2, conversation-search.md): a home of its own, `codex_history`, whose
# history database holds the turns and items the reader, the index and the export read. Item
# shapes follow the structure export (thread_items.json): the 13 types seen, and one nobody knows.

CODEX_HIST_OUT = Path(__file__).parent / 'codex_history'

R_MAIN = cid(0x41)  # every item type, every turn status, two prompts in one turn, an automatic turn
R_FORK = cid(0x42)  # fork of R_MAIN after its second turn
R_FORK2 = cid(0x43)  # fork of R_FORK after its own turn: a fork of a fork
R_ORPHAN = cid(0x44)  # fork of R_GONE, which the history database does not have
R_LOOP_A = cid(0x45)  # fork of R_LOOP_B, which is a fork of R_LOOP_A
R_LOOP_B = cid(0x46)
R_SPAWN = cid(0x47)  # subagent of R_MAIN spawned with a copy of its context: forked, no base
R_NOHIST = cid(0x48)  # in the state database only
R_LIVE = cid(0x49)  # its last turn is still running (the incremental tests add to it)
R_GONE = cid(0x98)

HIST_T0 = '2026-10-01T09:00:00Z'


class Conv:
    """Turns and items of one thread, in rollout order: every call takes the next ordinal."""

    def __init__(self, thread: str, start: int = 1):
        self.thread = thread
        self.ordinal = start
        self.turns = []
        self.items = []
        self.turn_id = None

    def next(self) -> int:
        o = self.ordinal
        self.ordinal += 1
        return o

    def turn(self, turn_id: str, status='completed', error=None, final=None):
        self.turn_id = turn_id
        self.turns.append(
            dict(
                turn_id=turn_id,
                ordinal=self.next(),
                status=status,
                error=error,
                final=final,
                first_user=None,
                end=None,
                ms=ms(HIST_T0) + len(self.turns) * 60_000,
            )
        )
        return self

    def end(self):
        self.turns[-1]['end'] = self.next()

    def item(self, kind: str, item_id: str, body=None, raw=None, turn=None, started_ms=None):
        o = self.next()
        turn_id = turn or self.turn_id
        json_text = raw if raw is not None else dumps({'type': kind, 'id': item_id, **(body or {})})
        at = ms(HIST_T0) + o * 1000
        self.items.append(
            dict(
                turn_id=turn_id, item_id=item_id, ordinal=o, kind=kind, json=json_text, at=at, started=started_ms or at
            )
        )
        for t in self.turns:
            if t['turn_id'] == turn_id and kind == 'userMessage' and t['first_user'] is None:
                t['first_user'] = item_id
        return o

    def user(self, item_id, text, extra=()):
        content = [{'type': 'text', 'text': text, 'text_elements': []}] if text is not None else []
        return self.item('userMessage', item_id, {'clientId': None, 'content': content + list(extra)})

    def agent(self, item_id, text, phase='final_answer'):
        return self.item(
            'agentMessage',
            item_id,
            {'text': text, 'phase': phase, 'memoryCitation': None, 'delivery': None, 'questions': None},
        )

    def reasoning(self, item_id, *summary):
        return self.item('reasoning', item_id, {'summary': list(summary), 'content': []})

    def command(
        self,
        item_id,
        inner,
        output,
        exit_code=0,
        status='completed',
        cwd='/Users/me/Code/alpha',
        raw=None,
        started_ms=None,
        turn=None,
    ):
        body = {
            'pluginId': None,
            'scriptPath': None,
            'command': f"/bin/zsh -lc '{inner}'",
            'cwd': cwd,
            'processId': '4242',
            'source': 'unifiedExecStartup',
            'status': status,
            'commandActions': [{'type': 'unknown', 'command': inner}],
            'aggregatedOutput': output,
            'exitCode': exit_code,
            'durationMs': 12,
        }
        return self.item('commandExecution', item_id, body, raw=raw, started_ms=started_ms, turn=turn)


def main_conversation() -> Conv:
    """R_MAIN. Numbered turns 1–8 open at U1–U8; T3 and T6b have no prompt (automatic cards), T4
    is compacted in the middle. Each status Codex records is here."""
    c = Conv(R_MAIN)
    alpha = '/Users/me/Code/alpha'
    # T1: a prompt with a skill and an image, thinking, progress, tools, a final answer
    c.turn('t1')
    c.user(
        'u1',
        'Fix the 解析器 bug in parser.rs',
        [
            {'type': 'skill', 'name': 'herdr', 'path': '/skills/herdr/SKILL.md'},
            {'type': 'localImage', 'detail': None, 'path': '/tmp/shot-1.png'},
        ],
    )
    c.reasoning('r1', 'Looking at parser.rs for the bug')
    c.reasoning('r1-empty')
    c.agent('a1-progress', "I'll read the parser first.", phase='commentary')
    c.command('cmd-rg', 'rg -n "fn parse" src', 'src/parser.rs:10:fn parse()')
    # two calls run at once; the second finished first, so its item comes first
    t_a = ms(HIST_T0) + 7_000
    c.command('cmd-b', 'cat b.txt', 'contents of b', started_ms=t_a + 500)
    c.command('cmd-a', 'cat a.txt', 'contents of a', started_ms=t_a)
    c.item(
        'fileChange',
        'fc-1',
        {
            'changes': [
                {
                    'path': f'{alpha}/src/parser.rs',
                    'kind': {'type': 'update', 'move_path': None},
                    'diff': '@@ -1 +1 @@\n-old\n+new\n',
                },
                {'path': f'{alpha}/src/new.rs', 'kind': {'type': 'add'}, 'diff': '+fn new() {}\n'},
            ],
            'status': 'completed',
        },
    )
    c.item(
        'fileChange',
        'fc-failed',
        {'changes': [{'path': f'{alpha}/src/old.rs', 'kind': {'type': 'delete'}, 'diff': ''}], 'status': 'failed'},
    )
    c.command('cmd-rm', 'rm src/gone.rs', '', exit_code=0)
    c.agent('a1', 'Fixed the 解析器 bug: "quoted" and \\back\\slash')
    c.turns[-1]['final'] = 'a1'
    c.end()
    # T2: the same sentence typed twice, the second while the turn was running; MCP and web tools
    c.turn('t2', final='a2')
    c.user('u2', 'run the tests')
    c.command('cmd-test', 'cargo test', 'test parser ... FAILED\nerror: 1 test failed', exit_code=101, status='failed')
    c.user('u3', 'run the tests')
    c.item(
        'mcpToolCall',
        'mcp-1',
        {
            'server': 'github',
            'tool': 'search_issues',
            'status': 'completed',
            'arguments': {'query': 'parser bug', 'limit': 5},
            'appContext': None,
            'mcpAppUi': None,
            'pluginId': None,
            'readOnlyHint': True,
            'result': {
                'content': [{'type': 'text', 'text': 'issue #7: parser bug'}],
                'structuredContent': None,
                '_meta': None,
            },
            'error': None,
            'durationMs': 40,
        },
    )
    c.item(
        'webSearch',
        'web-1',
        {
            'query': 'rust parser crates',
            'action': {'type': 'search', 'query': 'rust parser crates', 'queries': None},
            'results': [
                {
                    'type': 'text_result',
                    'ref_id': 'turn0search0',
                    'title': 'nom',
                    'url': 'https://crates.io/crates/nom',
                    'domain': 'crates.io',
                    'snippet': 'parser combinators',
                }
            ],
        },
    )
    c.agent('a2', 'Tests pass now.')
    c.end()
    # T3: no prompt, the agent went on by itself (an automatic card): it spawned a helper
    c.turn('t3', final='a3')
    c.item(
        'collabAgentToolCall',
        'collab-1',
        {
            'tool': 'spawn_agent',
            'status': 'completed',
            'senderThreadId': R_MAIN,
            'receiverThreadIds': [R_SPAWN],
            'prompt': 'check the docs',
            'model': None,
            'reasoningEffort': None,
            'agentsStates': {},
        },
    )
    c.item(
        'subAgentActivity',
        'sub-1',
        {
            'model': None,
            'reasoningEffort': None,
            'kind': 'started',
            'agentThreadId': R_SPAWN,
            'agentPath': '/root/docs',
        },
    )
    c.agent('a3', 'Spawned a helper.')
    c.end()
    # T4: compacted in the middle; a plan, an image, a sleep, a type nobody knows, a damaged item
    c.turn('t4', final='a4')
    c.user('u4', 'summarize everything')
    c.item('contextCompaction', 'compact-1')
    c.agent('a4-progress', 'Continuing after the compaction', phase='commentary')
    c.item('plan', 'plan-1', {'text': '# Plan\n1. read\n2. write'})
    c.item('imageView', 'img-1', {'path': '/tmp/shot-2.png'})
    c.item('sleep', 'sleep-1', {'durationMs': 2500})
    c.item('futureThing', 'future-1', {'note': 'a text nobody knows', 'nested': {'deep': 'deeper text'}, 'size': 3})
    # a number no JSON reader holds: only that field is lost
    c.item(
        'commandExecution',
        'cmd-wide',
        raw='{"type":"commandExecution","id":"cmd-wide","command":"/bin/zsh -lc \'echo wide\'","cwd":"/Users/me/Code/alpha","status":"completed","aggregatedOutput":"wide","exitCode":1e400}',
    )
    c.item('reasoning', 'broken-1', raw='{not json')
    c.agent('a4', 'Summary done.')
    c.end()
    # T5: interrupted; a command of it finished after T6 began (its item comes later)
    c.turn('t5', status='interrupted')
    c.user('u5', 'start a long job')
    c.end()
    # T6: failed with Codex's error
    c.turn(
        't6',
        status='failed',
        error={
            'message': 'You have hit your usage limit.',
            'codexErrorInfo': 'usageLimitExceeded',
            'additionalDetails': None,
        },
    )
    c.user('u6', 'try again')
    c.command('cmd-late', 'sleep 100', 'slept', turn='t5')
    c.end()
    # T6b: interrupted before anything was recorded
    c.turn('t6b', status='interrupted')
    c.end()
    # T7: completed, but its final message is missing from the database
    c.turn('t7', final='a7-missing')
    c.user('u7', 'last question')
    c.agent('a7-progress', 'Let me check', phase='commentary')
    c.end()
    # T8: still running
    c.turn('t8', status='inProgress')
    c.user('u8', 'still running')
    c.reasoning('r8', 'Thinking about the next step')
    return c


def fork_conversation(thread: str, start: int, prompt_id: str, prompt: str, answer: str) -> Conv:
    c = Conv(thread, start=start)
    c.turn(f'{prompt_id}-turn', final=f'{prompt_id}-a')
    c.user(prompt_id, prompt)
    c.agent(f'{prompt_id}-a', answer)
    c.end()
    return c


def history_threads():
    main = main_conversation()
    t2_end = next(t['end'] for t in main.turns if t['turn_id'] == 't2')
    fork = fork_conversation(R_FORK, t2_end + 1, 'f1', 'fork: try another approach', 'Fork answer.')
    fork2 = fork_conversation(R_FORK2, fork.ordinal, 'g1', 'fork of the fork', 'Second fork answer.')
    orphan = fork_conversation(R_ORPHAN, 11, 'o1', 'orphan question', 'Orphan answer.')
    loop_b = fork_conversation(R_LOOP_B, 5, 'lb', 'loop b prompt', 'Loop b answer.')
    loop_a = fork_conversation(R_LOOP_A, 21, 'la', 'loop a prompt', 'Loop a answer.')
    spawn = Conv(R_SPAWN, start=41)
    spawn.turn('s-turn', final='s-a')
    spawn.agent('s-a', 'Docs checked.')
    spawn.end()
    live = Conv(R_LIVE)
    live.turn('l1', final='l1-a')
    live.user('l1-u', 'live prompt one')
    live.agent('l1-a', 'live answer one')
    live.end()
    live.turn('l2', status='inProgress')
    live.user('l2-u', 'live prompt two')
    live.agent('l2-progress', 'working on two', phase='commentary')
    convs = {c.thread: c for c in [main, fork, fork2, orphan, loop_a, loop_b, spawn, live]}
    base = dict(
        source='cli',
        originator='codex-tui',
        thread_source='user',
        model='gpt-5.5',
        effort='medium',
        version='0.171.0',
        branch='main',
        form='plain',
        where='sessions',
        path='exact',
        name=None,
        archived=0,
        fork_of=None,
        fork_base=None,
        parent=None,
        nickname=None,
        role=None,
        agent_path=None,
        history_db=True,
        tokens=100,
        cwd='/Users/me/Code/alpha',
        created='2026-10-01T09:00:00Z',
        recency='2026-10-01T10:00:00Z',
        updated='2026-10-01T10:00:00Z',
    )
    threads = [
        dict(id=R_MAIN, first='Fix the 解析器 bug in parser.rs'),
        dict(id=R_FORK, first='fork: try another approach', fork_of=R_MAIN, fork_base=t2_end + 1),
        dict(id=R_FORK2, first='fork of the fork', fork_of=R_FORK, fork_base=fork.ordinal),
        dict(id=R_ORPHAN, first='orphan question', fork_of=R_GONE, fork_base=10),
        dict(id=R_LOOP_A, first='loop a prompt', fork_of=R_LOOP_B, fork_base=20),
        dict(id=R_LOOP_B, first='loop b prompt', fork_of=R_LOOP_A, fork_base=20),
        dict(
            id=R_SPAWN,
            first='',
            thread_source='subagent',
            parent=R_MAIN,
            nickname='Hubble',
            agent_path='/root/docs',
            fork_of=R_MAIN,
            fork_base=None,
        ),
        dict(id=R_NOHIST, first='only in the state database', history_db=False),
        dict(id=R_LIVE, first='live prompt one'),
    ]
    threads = [{**base, **t} for t in threads]
    return threads, convs


def write_conversations(root: Path, convs):
    conn = new_db(root / 'thread_history_1.sqlite', [SQLX] + HISTORY_TABLES)
    for c in convs.values():
        for t in c.turns:
            err = dumps({**t['error'], 'misalignment': None}) if t['error'] else None
            conn.execute(
                'INSERT INTO thread_turns (thread_id, turn_id, rollout_ordinal, status, error_json, started_at, completed_at, duration_ms, '
                'first_user_item_id, final_agent_item_id, rollout_end_ordinal, root_turn_id) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)',
                (
                    c.thread,
                    t['turn_id'],
                    t['ordinal'],
                    t['status'],
                    err,
                    t['ms'] // 1000,
                    None if t['status'] == 'inProgress' else t['ms'] // 1000 + 30,
                    None if t['status'] == 'inProgress' else 30_000,
                    t['first_user'],
                    t['final'],
                    t['end'],
                    t['turn_id'],
                ),
            )
        for i in c.items:
            conn.execute(
                'INSERT INTO thread_items (thread_id, turn_id, item_id, rollout_ordinal, created_at_ms, item_json, item_type, '
                'updated_at_ordinal, started_at_ms, completed_at_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)',
                (
                    c.thread,
                    i['turn_id'],
                    i['item_id'],
                    i['ordinal'],
                    i['at'],
                    i['json'],
                    i['kind'],
                    i['ordinal'],
                    i['started'],
                    i['at'],
                ),
            )
        conn.execute(
            'INSERT INTO thread_history_projection_state VALUES (?, ?, ?)', (c.thread, 1000 * c.ordinal, c.ordinal)
        )
    conn.commit()
    conn.close()


def codex_history_main():
    if CODEX_HIST_OUT.exists():
        shutil.rmtree(CODEX_HIST_OUT)
    threads, convs = history_threads()
    for t in threads:
        write_rollout(CODEX_HIST_OUT, t)
    write_state_db(CODEX_HIST_OUT, threads)
    write_conversations(CODEX_HIST_OUT, convs)
    write_jsonl(
        CODEX_HIST_OUT / 'history.jsonl',
        [
            {'session_id': R_NOHIST, 'ts': unix_s('2026-10-01T09:00:00Z'), 'text': 'only in the state database'},
            {'session_id': R_NOHIST, 'ts': unix_s('2026-10-01T09:05:00Z'), 'text': 'a prompt history.jsonl has'},
        ],
    )
    write_jsonl(CODEX_HIST_OUT / 'session_index.jsonl', [])
    print(f'wrote {CODEX_HIST_OUT}')


def codex_history_rows():
    """history.jsonl: what was typed, by thread; `ts` is in seconds."""
    rows = [
        (H_GONE, '2026-09-05T08:00:00Z', 'a prompt of a deleted thread'),
        (H_GONE, '2026-09-05T08:10:00Z', 'its second prompt'),
        (C_TWIN, '2026-09-10T08:00:00Z', 'codex twin of a claude session'),
        (C_QUOTE, '2026-09-12T08:00:00Z', 'quoted directory'),
        (C_VSCODE, '2026-09-19T09:00:00Z', 'review the vscode flow'),
        (C_CLI, '2026-09-20T10:00:00Z', 'fix the parser in alpha\nand add tests'),
        (C_CLI, '2026-09-20T10:30:00Z', 'now run the tests'),
    ]
    for sid, iso, text in rows:
        yield {'session_id': sid, 'ts': unix_s(iso), 'text': text}
    yield 'not json'


def codex_session_index_rows():
    """session_index.jsonl appends a line per rename: the last one counts."""
    yield {'id': C_CLI, 'thread_name': 'parser work', 'updated_at': '2026-09-20T10:05:00.000000Z'}
    yield {'id': C_VSCODE, 'thread_name': 'Index only name', 'updated_at': '2026-09-19T09:10:00.000000Z'}
    yield {'id': C_CLI, 'thread_name': 'Fix the parser', 'updated_at': '2026-09-20T10:40:00.000000Z'}


def codex_main():
    if CODEX_OUT.exists():
        shutil.rmtree(CODEX_OUT)
    threads = codex_threads()
    for t in threads:
        write_rollout(CODEX_OUT, t)
    write_state_db(CODEX_OUT, threads)
    write_history_db(CODEX_OUT, threads)
    write_jsonl(CODEX_OUT / 'history.jsonl', codex_history_rows())
    write_jsonl(CODEX_OUT / 'session_index.jsonl', codex_session_index_rows())
    # the backup directory `codex migrate-nfs-db` leaves (Codex puts a copy of the database in it;
    # here only its marker): never read, the databases are the top-level files only
    backup = CODEX_OUT / 'state_5.sqlite_wal_migration_backup'
    backup.mkdir()
    (backup / 'migration-v1').write_text('')
    # an unrelated database beside the real ones
    new_db(CODEX_OUT / 'logs_2.sqlite', ['CREATE TABLE logs (id INTEGER PRIMARY KEY, ts INTEGER)']).close()
    print(f'wrote {CODEX_OUT}')

    # An older layout: only the columns of the first threads table, no history database, no side files.
    if CODEX_MIN_OUT.exists():
        shutil.rmtree(CODEX_MIN_OUT)
    old = [
        {
            **threads[0],
            'id': cid(31),
            'created': '2026-09-08T08:00:00Z',
            'updated': '2026-09-08T09:00:00Z',
            'recency': '2026-09-08T09:00:00Z',
            'first': 'old schema thread',
            'source': 'cli',
            'name': None,
        },
        {
            **threads[0],
            'id': cid(32),
            'created': '2026-09-07T08:00:00Z',
            'updated': '2026-09-07T09:00:00Z',
            'recency': '2026-09-07T09:00:00Z',
            'first': 'old schema exec',
            'source': 'exec',
            'name': None,
        },
    ]
    conn = new_db(CODEX_MIN_OUT / 'state_5.sqlite', [STATE_THREADS.split('\n, cli_version')[0] + '\n)'])
    for t in old:
        write_rollout(CODEX_MIN_OUT, t)
        conn.execute(
            """INSERT INTO threads (id, rollout_path, created_at, updated_at, source, model_provider, cwd, title,
                sandbox_policy, approval_mode, archived) VALUES (?, ?, ?, ?, ?, 'openai', ?, ?, '<omitted>', '<omitted>', 0)""",
            (t['id'], rollout_path(t), unix_s(t['created']), unix_s(t['updated']), t['source'], t['cwd'], t['first']),
        )
    conn.commit()
    conn.close()
    print(f'wrote {CODEX_MIN_OUT}')


# ---------------------------------------------------------------------------------------------
# Codex usage (P3, usage-cache.md): a home of its own, `codex_usage`, whose rollouts carry the
# per-response `token_usage_record`s, the `token_count` events after them, `turn_context` and
# `task_started` (shapes from a frozen rollout's structure, values made up and hand-checkable).
# Tests: crates/core/tests/codex_usage.rs.

CODEX_USAGE_OUT = Path(__file__).parent / 'codex_usage'

U_MAIN = cid(0x61)  # hand vectors, twin calls, 04:00, model changes in a turn, missing / contradictory parts
U_STATE = cid(0x62)  # a call before any turn_context: the state database's model
U_UNKNOWN = cid(0x63)  # no turn_context, no model in the state database: model not known
U_PARENT = cid(0x64)  # parent of U_CHILD
U_CHILD = cid(0x65)  # subagent of U_PARENT, compressed: its records' session_id is the parent
U_WAITS = cid(0x66)  # subagent of U_LATE, which the state database does not have yet
U_LATE = cid(0x67)  # a rollout only: the tests add it to the state database
U_EDGELESS = cid(0x68)  # a subagent of U_PARENT that says so nowhere yet: no edge, its records name itself
U_FORK = cid(0x69)  # fork of U_MAIN: its cumulative counts start from U_MAIN's
U_FORK2 = cid(0x6A)  # another fork of U_MAIN whose first call has U_FORK's very tokens
U_SCALAR = cid(0x6B)  # a rollout without per-response records: the client's total only
U_NOFILE = cid(0x6C)  # no rollout at all: the client's total only

USAGE_KEYS = (
    'input_tokens',
    'cached_input_tokens',
    'cache_write_input_tokens',
    'output_tokens',
    'reasoning_output_tokens',
    'total_tokens',
)


def tokens(inp, cached, write, out, reasoning, drop=()):
    """One response's usage as Codex writes it; `drop` leaves fields out (an older client)."""
    u = dict(zip(USAGE_KEYS, (inp, cached, write, out, reasoning, inp + out)))
    for key in drop:
        del u[key]
    return u


def add_tokens(a, b):
    return {k: a.get(k, 0) + b.get(k, 0) for k in USAGE_KEYS}


class UsageRollout:
    """The records of one rollout, in order; `call` writes a token_usage_record and the token_count
    after it, with the running turn and thread totals Codex keeps (a fork's start from `inherited`)."""

    def __init__(self, t, inherited=None):
        self.t = t
        self.records = []
        self.ordinal = 0
        self.thread_total = dict(inherited or tokens(0, 0, 0, 0, 0))
        self.turn_totals = {}
        meta = next(rollout_records(t))
        self.add(t['created'], 'session_meta', meta['payload'])

    def add(self, ts, kind, payload):
        self.records.append({'timestamp': ts, 'ordinal': self.ordinal, 'type': kind, 'payload': payload})
        self.ordinal += 1

    def task_started(self, ts, turn, window):
        self.add(
            ts,
            'event_msg',
            {'type': 'task_started', 'turn_id': turn, 'root_turn_id': turn, 'model_context_window': window},
        )

    def context(self, ts, turn, model):
        self.add(
            ts,
            'turn_context',
            {'turn_id': turn, 'root_turn_id': turn, 'cwd': self.t['cwd'], 'model': model, 'effort': 'high'},
        )

    def call(self, ts, turn, response, usage, window=258400, session=None):
        self.thread_total = add_tokens(self.thread_total, usage)
        self.turn_totals[turn] = add_tokens(self.turn_totals.get(turn, {}), usage)
        payload = {
            'thread_id': self.t['id'],
            'turn_id': turn,
            'session_id': session or self.t['parent'] or self.t['id'],
            'root_turn_id': turn,
            'response_id': response,
            'usage': usage,
            'turn_token_usage': self.turn_totals[turn],
            'thread_token_usage': self.thread_total,
        }
        self.add(ts, 'token_usage_record', payload)
        # an item completing between the record and its count, as Codex writes it
        self.add(ts, 'event_msg', {'type': 'item_completed', 'turn_id': turn})
        info = {
            'total_token_usage': self.thread_total,
            'last_token_usage': usage,
            'last_usage_includes_reasoning': True,
            'model_context_window': window,
        }
        self.add(ts, 'event_msg', {'type': 'token_count', 'info': info, 'rate_limits': {'limit_id': 'codex'}})

    def write(self, root: Path, extra_lines=()):
        path = root / rollout_rel(self.t)
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open('w', encoding='utf-8') as fp:
            for r in self.records:
                fp.write(dumps(r) + '\n')
            for line in extra_lines:
                fp.write(line + '\n')
        if self.t['form'] == 'zst':
            from compression import zstd

            data = path.read_bytes()
            path.unlink()
            path.with_name(path.name + '.zst').write_bytes(zstd.compress(data, level=3))


def at(day, hms):
    return f'2026-10-{day}T{hms}.000Z'


def usage_threads():
    base = dict(
        source='cli',
        originator='codex-tui',
        thread_source='user',
        model='gpt-6.2-sol',
        effort='high',
        version='0.171.0',
        branch='main',
        form='plain',
        where='sessions',
        path='exact',
        name=None,
        archived=0,
        fork_of=None,
        fork_base=None,
        parent=None,
        nickname=None,
        role=None,
        agent_path=None,
        history_db=False,
        tokens=1000,
        cwd=DELTA,
    )
    threads = [
        dict(id=U_MAIN, first='usage main', created=at(10, '03:50:00'), updated=at(10, '05:10:00')),
        dict(id=U_STATE, first='model from the state database', model='gpt-6.2-astra', created=at(10, '06:00:00')),
        dict(id=U_UNKNOWN, first='model nowhere', model=None, created=at(10, '07:00:00')),
        # in the history database too, so that it can be saved as a favorite
        dict(id=U_PARENT, first='parent work', created=at(11, '08:55:00'), updated=at(11, '10:10:00'), history_db=True),
        dict(
            id=U_CHILD,
            first='',
            thread_source='subagent',
            parent=U_PARENT,
            nickname='Kepler',
            agent_path='/root/kepler',
            form='zst',
            created=at(11, '09:05:00'),
        ),
        dict(
            id=U_WAITS,
            first='',
            thread_source='subagent',
            parent=U_LATE,
            nickname='Halley',
            agent_path='/root/halley',
            created=at(12, '07:55:00'),
        ),
        dict(id=U_LATE, first='a parent seen late', created=at(12, '07:45:00')),
        dict(id=U_EDGELESS, first='edgeless helper', created=at(11, '09:15:00')),
        dict(id=U_FORK, first='fork one', fork_of=U_MAIN, fork_base=40, created=at(13, '09:00:00')),
        dict(id=U_FORK2, first='fork two', fork_of=U_MAIN, fork_base=40, created=at(13, '09:30:00')),
        dict(id=U_SCALAR, first='an older client', tokens=4321, created=at(14, '09:00:00')),
        dict(id=U_NOFILE, first='no record left', tokens=999, form=None, created=at(14, '10:00:00')),
    ]
    threads = [{**base, **t} for t in threads]
    for t in threads:
        t.setdefault('updated', t['created'])
        t['recency'] = t['updated']
    return threads


def usage_rollouts(threads):
    """The rollouts, by thread; the expected values are in codex_usage.rs."""
    by = {t['id']: t for t in threads}
    out = {}

    m = UsageRollout(by[U_MAIN])
    m.task_started(at(10, '03:50:01'), 't1', 258400)
    m.context(at(10, '03:50:02'), 't1', 'gpt-6.2-sol')
    # the plan's example: normal input 300, hit 60 %, output 200 with 80 of reasoning
    m.call(at(10, '03:59:00'), 't1', 'resp_m1', tokens(1000, 600, 100, 200, 80))
    # the very same tokens, another response: a call of its own
    m.call(at(10, '03:59:59'), 't1', 'resp_m2', tokens(1000, 600, 100, 200, 80))
    m.task_started(at(10, '04:00:00'), 't2', 258400)
    m.context(at(10, '04:00:00'), 't2', 'gpt-6.2-sol')
    m.call(at(10, '04:00:01'), 't2', 'resp_m3', tokens(2000, 1500, 0, 300, 0))
    m.context(at(10, '04:05:00'), 't2', 'gpt-6.1-sol')  # the model changes within the turn
    m.call(at(10, '04:10:00'), 't2', 'resp_m4', tokens(2500, 2000, 0, 100, 40))
    # before its turn's turn_context: the previous one's model
    m.call(at(10, '05:00:00'), 't3', 'resp_m5', tokens(3000, 0, 0, 50, 0))
    m.task_started(at(10, '05:00:30'), 't3', 475000)
    m.context(at(10, '05:00:31'), 't3', 'gpt-6-astra')
    m.call(at(10, '05:01:00'), 't3', 'resp_m6', tokens(3100, 2900, 0, 60, 10), window=475000)
    # a rate-limit notice: a token_count without info
    m.add(at(10, '05:01:30'), 'event_msg', {'type': 'token_count', 'info': None, 'rate_limits': {'limit_id': 'codex'}})
    # an older client's fields: no cache write, no reasoning; the cache read an explicit 0
    m.call(
        at(10, '05:02:00'),
        't3',
        'resp_m7',
        tokens(500, 0, 0, 20, 0, drop=('cache_write_input_tokens', 'reasoning_output_tokens')),
        window=475000,
    )
    # parts that contradict each other: kept as written, not split
    m.call(at(10, '05:03:00'), 't3', 'resp_m8', tokens(100, 90, 20, 10, 30), window=475000)
    replay = dumps(m.records[3])  # resp_m1's record written again
    out[U_MAIN] = (m, ['not json', replay])

    s = UsageRollout(by[U_STATE])
    s.call(at(10, '06:01:00'), 't1', 'resp_s1', tokens(400, 100, 0, 40, 0))
    s.context(at(10, '06:02:00'), 't1', 'gpt-6.1-terra')
    s.call(at(10, '06:03:00'), 't1', 'resp_s2', tokens(500, 400, 0, 50, 0))
    out[U_STATE] = (s, [])

    u = UsageRollout(by[U_UNKNOWN])
    u.call(at(10, '07:01:00'), 't1', 'resp_u1', tokens(700, 0, 0, 70, 0))
    out[U_UNKNOWN] = (u, [])

    p = UsageRollout(by[U_PARENT])
    p.context(at(11, '08:55:01'), 'pt1', 'gpt-6.2-sol')
    p.call(at(11, '09:00:00'), 'pt1', 'resp_p1', tokens(1000, 0, 0, 100, 0))
    p.call(at(11, '09:30:00'), 'pt1', 'resp_p2', tokens(1200, 1000, 0, 120, 0))
    out[U_PARENT] = (p, [])

    c = UsageRollout(by[U_CHILD])
    c.context(at(11, '09:05:01'), 'ct1', 'gpt-6-astra')
    c.call(at(11, '09:10:00'), 'ct1', 'resp_c1', tokens(800, 0, 0, 80, 0))
    c.call(at(11, '10:05:00'), 'ct1', 'resp_c2', tokens(900, 700, 0, 90, 0))
    out[U_CHILD] = (c, [])

    w = UsageRollout(by[U_WAITS])
    w.context(at(12, '07:55:01'), 'wt1', 'gpt-6-astra')
    w.call(at(12, '08:00:00'), 'wt1', 'resp_w1', tokens(600, 0, 0, 60, 0))
    out[U_WAITS] = (w, [])

    late = UsageRollout(by[U_LATE])
    late.context(at(12, '07:45:01'), 'lt1', 'gpt-6.2-sol')
    late.call(at(12, '07:50:00'), 'lt1', 'resp_l1', tokens(300, 0, 0, 30, 0))
    out[U_LATE] = (late, [])

    e = UsageRollout(by[U_EDGELESS])
    e.context(at(11, '09:15:01'), 'et1', 'gpt-6-astra')
    e.call(at(11, '09:20:00'), 'et1', 'resp_e1', tokens(200, 0, 0, 20, 0))
    out[U_EDGELESS] = (e, [])

    # forks: the thread totals go on from the parent's, the usage is the fork's own
    for t, first, when in ((U_FORK, 'resp_f1', '09:01:00'), (U_FORK2, 'resp_g1', '09:31:00')):
        f = UsageRollout(by[t], inherited=m.thread_total)
        f.context(at(13, '09:00:01'), 'ft1', 'gpt-6.2-sol')
        f.call(at(13, when), 'ft1', first, tokens(4000, 3500, 0, 100, 0))
        out[t] = (f, [])
    out[U_FORK][0].call(at(13, '09:05:00'), 'ft1', 'resp_f2', tokens(4200, 4000, 0, 50, 0))

    old = UsageRollout(by[U_SCALAR])
    old.context(at(14, '09:00:01'), 'ot1', 'gpt-6.2-sol')
    old.add(
        at(14, '09:01:00'),
        'response_item',
        {'type': 'message', 'role': 'assistant', 'content': [{'type': 'output_text', 'text': 'done'}]},
    )
    out[U_SCALAR] = (old, [])
    return out


def codex_usage_main():
    if CODEX_USAGE_OUT.exists():
        shutil.rmtree(CODEX_USAGE_OUT)
    threads = usage_threads()
    for rollout, extra in usage_rollouts(threads).values():
        rollout.write(CODEX_USAGE_OUT, extra)
    # U_LATE is not in the state database yet; U_EDGELESS has no edge (its parent is nowhere)
    write_state_db(CODEX_USAGE_OUT, [t for t in threads if t['id'] != U_LATE])
    write_history_db(CODEX_USAGE_OUT, threads)
    write_jsonl(CODEX_USAGE_OUT / 'history.jsonl', [])
    write_jsonl(CODEX_USAGE_OUT / 'session_index.jsonl', [])
    print(f'wrote {CODEX_USAGE_OUT}')


def codex_cache_fixture():
    main = next(t for t in usage_threads() if t['id'] == U_MAIN)
    rollout = UsageRollout(main)
    ts = at(10, '09:00:00')
    model = 'gpt-6.2-sol'
    rollout.context(ts, 't1', model)
    rollout.call(ts, 't1', 'start', tokens(50000, 40000, 0, 1, 0))
    rollout.call(ts, 't1', 'below-threshold', tokens(50000, 30001, 0, 1, 0))
    rollout.context(ts, 't2', model)
    rollout.call(ts, 't2', 'drop', tokens(50000, 20001, 0, 1, 0))
    rollout.context(ts, 't2', 'gpt-6-astra')
    rollout.call(ts, 't2', 'switch', tokens(50000, 1000, 0, 1, 0))
    rollout.call(ts, 't2', 'gain', tokens(50000, 40000, 0, 1, 0))
    rollout.add(ts, 'compacted', {'message': 'summary', 'replacement_history': None})
    rollout.call(ts, 't2', 'compact', tokens(50000, 20000, 0, 1, 0))
    rollout.call(ts, 't2', 'missing-write', tokens(50000, 1000, 0, 1, 0, drop=('cache_write_input_tokens',)))
    rollout.call(ts, 't2', 'after-missing', tokens(50000, 0, 0, 1, 0))
    rollout.call(ts, 't2', 'new-high', tokens(50000, 40000, 0, 1, 0))
    rollout.call(ts, 't2', 'contradictory', tokens(50000, 4000, 49000, 1, 0))
    rollout.call(ts, 't2', 'after-contradiction', tokens(50000, 0, 0, 1, 0))
    rollout.call(ts, 't2', 'another-high', tokens(50000, 40000, 0, 1, 0))
    rollout.context(ts, 't2', model)
    rollout.context(ts, 't2', 'gpt-6-astra')
    rollout.call(ts, 't2', 'switched-back', tokens(50000, 1000, 0, 1, 0))
    write_jsonl(CODEX_USAGE_OUT.parent / 'codex_cache.jsonl', rollout.records)


AGY_OUT = Path(__file__).parent / 'agy'
AGY_MINIMAL_OUT = Path(__file__).parent / 'agy_minimal'


def pb_varint(n: int) -> bytes:
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return bytes(out)


def pb_field_varint(field: int, val: int) -> bytes:
    return pb_varint((field << 3) | 0) + pb_varint(val)


def pb_field_bytes(field: int, payload: bytes) -> bytes:
    return pb_varint((field << 3) | 2) + pb_varint(len(payload)) + payload


def pb_field_str(field: int, text: str) -> bytes:
    return pb_field_bytes(field, text.encode('utf-8'))


def pb_raw_summary(
    *,
    created_sec: int | None = None,
    created_nano: int = 0,
    workspaces: list[tuple[str, str | None]] = (),
    parent_id: str | None = None,
    agent_name: str | None = None,
    agent_role: str | None = None,
) -> bytes:
    parts = [pb_field_varint(5, 1)]
    if created_sec is not None:
        ts = pb_field_varint(1, created_sec)
        if created_nano:
            ts += pb_field_varint(2, created_nano)
        parts.append(pb_field_bytes(7, ts))
    for uri, branch in workspaces:
        ws = pb_field_str(1, uri)
        if branch:
            ws += pb_field_str(4, branch)
        parts.append(pb_field_bytes(9, ws))
    inner = bytearray()
    if parent_id:
        inner += pb_field_str(5, parent_id)
    if agent_role:
        sub = b''
        if agent_name:
            sub += pb_field_str(1, agent_name)
        sub += pb_field_str(2, agent_role)
        inner += pb_field_bytes(8, sub)
    if inner:
        parts.append(pb_field_bytes(17, bytes(inner)))
    return b''.join(parts)


def aid(n: int) -> str:
    return f'a100{n:04x}-a999-4000-8000-{n:012x}'


AGY_SUMMARY_SCHEMA = """
        CREATE TABLE conversation_summaries (
            conversation_id TEXT PRIMARY KEY,
            title TEXT NOT NULL DEFAULT "",
            preview TEXT NOT NULL DEFAULT "",
            step_count INTEGER NOT NULL DEFAULT 0,
            last_modified_time datetime NOT NULL,
            workspace_uris TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT "",
            source TEXT NOT NULL DEFAULT "",
            project_id TEXT NOT NULL DEFAULT "",
            agent_name TEXT NOT NULL DEFAULT "",
            parent_conversation_id TEXT NOT NULL DEFAULT "",
            nesting_depth INTEGER NOT NULL DEFAULT 0,
            battle_id TEXT NOT NULL DEFAULT "",
            winning_conversation_id TEXT NOT NULL DEFAULT "",
            not_fully_idle numeric NOT NULL DEFAULT false,
            killed numeric NOT NULL DEFAULT false,
            last_user_input_time datetime NOT NULL,
            last_user_input_step_index INTEGER NOT NULL DEFAULT -1,
            app_data_dir TEXT NOT NULL DEFAULT "",
            raw_summary BLOB,
            group_id TEXT NOT NULL DEFAULT ""
        );
        CREATE TABLE conversation_parents (
            conversation_id TEXT NOT NULL PRIMARY KEY,
            parent_id TEXT NOT NULL
        );
        PRAGMA user_version = 3;
        """


def open_agy_summaries(path: Path) -> sqlite3.Connection:
    """agy's `conversation_summaries.db` as agy 1.x lays it out, empty."""
    conn = sqlite3.connect(path)
    conn.executescript(AGY_SUMMARY_SCHEMA)
    return conn


def insert_agy_summary(conn: sqlite3.Connection, r: dict):
    conn.execute(
        """INSERT INTO conversation_summaries
           (conversation_id, title, preview, step_count, last_modified_time, workspace_uris,
            status, source, project_id, agent_name, parent_conversation_id, nesting_depth,
            not_fully_idle, killed, last_user_input_time, last_user_input_step_index,
            app_data_dir, raw_summary, group_id)
           VALUES (?, ?, ?, ?, ?, ?, ?, '', ?, ?, ?, ?, ?, ?, ?, 0, 'antigravity-cli', ?, ?)""",
        (
            r['id'],
            r['title'],
            r['preview'],
            r['step_count'],
            r['last_modified_time'],
            r['workspace_uris'],
            r['status'],
            r['project_id'],
            r['agent_name'],
            r['parent_conversation_id'],
            r['nesting_depth'],
            r['not_fully_idle'],
            r['killed'],
            r['last_user_input_time'],
            r['raw_summary'],
            r['group_id'],
        ),
    )


AGY_CONV_OUT = Path(__file__).parent / 'agy_conv'

AGY_SYSTEM_PREFACE = (
    'The following is a <SYSTEM_MESSAGE> not actually sent by the user. It is provided by the '
    'system as important information to pay attention to.\n\n'
)


def agy_system(text: str) -> str:
    return f'{AGY_SYSTEM_PREFACE}<SYSTEM_MESSAGE>\n{text}\n</SYSTEM_MESSAGE>'


def agy_request(
    text: str,
    metadata: str | None = 'The current local time is: 2026-11-20T10:00:00+00:00.',
    settings: str | None = None,
) -> str:
    out = f'<USER_REQUEST>\n{text}\n</USER_REQUEST>'
    if metadata is not None:
        out += f'\n<ADDITIONAL_METADATA>\n{metadata}\n</ADDITIONAL_METADATA>'
    if settings is not None:
        out += f'\n<USER_SETTINGS_CHANGE>\n{settings}\n</USER_SETTINGS_CHANGE>'
    return out


def agy_conv_rich_lines(media_uri: str) -> list:
    """Every record form of a `transcript_full.jsonl` (agy 1.x, `conversation-search.md` §1):
    four turns (one only wrappers), system messages before the first input, mid-turn and between
    turns, parallel calls, failed / background (a command and an edit) / media results, an API error the turn goes on
    after and one it ends on, a record of an unknown type, a result no call waits for, a field
    of another type, a broken line, a call left without its result at the end."""
    at = lambda s: f'2026-11-20T10:{s // 60:02d}:{s % 60:02d}Z'
    pro, flash = 'gemini-3-pro', 'gemini-3-flash'
    parse_rs = f'{ALPHA}/src/parse.rs'
    return [
        {
            'step_index': 0,
            'source': 'SYSTEM',
            'type': 'SYSTEM_MESSAGE',
            'status': 'DONE',
            'created_at': at(0),
            'content': agy_system('Session started in /Users/me/Code/alpha'),
        },
        {
            'step_index': 1,
            'source': 'USER_EXPLICIT',
            'type': 'USER_INPUT',
            'status': 'DONE',
            'created_at': at(1),
            'content': agy_request('Fix the parser\nplease', settings='The user changed the model to gemini-3-pro.'),
        },
        {
            'step_index': 2,
            'source': 'MODEL',
            'type': 'PLANNER_RESPONSE',
            'status': 'DONE',
            'created_at': at(2),
            'model': pro,
            'thinking': 'Need to look at the parser first',
            'content': 'Let me read the parser.',
            'input_tokens': 1200,
            'cache_read_tokens': 300,
            'output_tokens': 80,
            'tool_calls': [
                {'name': 'read_file', 'args': {'Path': parse_rs, 'StartLine': 1, 'EndLine': 40}},
                {
                    'name': 'run_command',
                    'args': {
                        'CommandLine': 'cargo test parse',
                        'toolSummary': 'Run parser tests',
                        'WaitMsBeforeAsync': 500,
                    },
                },
            ],
        },
        {
            'step_index': 3,
            'source': 'SYSTEM',
            'type': 'GENERIC',
            'status': 'DONE',
            'created_at': at(3),
            'content': f'Created At: {at(3)}\nCompleted At: {at(3)}\nfn parse() {{}}',
        },
        {
            'step_index': 4,
            'source': 'SYSTEM',
            'type': 'SYSTEM_MESSAGE',
            'status': 'DONE',
            'created_at': at(4),
            'content': agy_system('Reminder: keep edits small.'),
        },
        {
            'step_index': 5,
            'source': 'SYSTEM',
            'type': 'GENERIC',
            'status': 'ERROR',
            'created_at': at(5),
            'content': '',
            'error': 'exit status 101',
        },
        {
            'step_index': 6,
            'source': 'MODEL',
            'type': 'PLANNER_RESPONSE',
            'status': 'DONE',
            'created_at': at(6),
            'model': pro,
            'tool_calls': [
                {
                    'name': 'edit_file',
                    'args': {'Path': parse_rs, 'Target': 'fn parse()', 'Replacement': 'fn parse(input: &str)'},
                }
            ],
        },
        {
            'step_index': 7,
            'source': 'SYSTEM',
            'type': 'GENERIC',
            'status': 'ERROR',
            'created_at': at(7),
            'content': 'target not found',
            'error': 'edit failed: target not found',
        },
        {
            'step_index': 8,
            'source': 'MODEL',
            'type': 'PLANNER_RESPONSE',
            'status': 'DONE',
            'created_at': at(8),
            'model': pro,
            'tool_calls': [
                {
                    'name': 'write_file',
                    'args': {'Path': f'{ALPHA}/src/parse_new.rs', 'Content': 'fn parse() {}', 'Overwrite': True},
                }
            ],
        },
        # created_at of another type: that field unknown, the record kept
        {
            'step_index': 9,
            'source': 'SYSTEM',
            'type': 'GENERIC',
            'status': 'DONE',
            'created_at': 12345,
            'content': 'Wrote file',
        },
        {
            'step_index': 10,
            'source': 'MODEL',
            'type': 'PLANNER_RESPONSE',
            'status': 'DONE',
            'created_at': at(10),
            'model': pro,
            'content': 'Fixed: the parser now handles empty input.',
        },
        {
            'step_index': 11,
            'source': 'SYSTEM',
            'type': 'SYSTEM_MESSAGE',
            'status': 'DONE',
            'created_at': at(11),
            'content': agy_system('Background task finished: cargo build'),
        },
        {
            'step_index': 12,
            'source': 'USER_EXPLICIT',
            'type': 'USER_INPUT',
            'status': 'DONE',
            'created_at': at(20),
            'content': agy_request('Now add tests for <b>empty</b> input', metadata='<SKILL>\nname: testing\n</SKILL>'),
        },
        {
            'step_index': 13,
            'source': 'MODEL',
            'type': 'PLANNER_RESPONSE',
            'status': 'DONE',
            'created_at': at(21),
            'model': pro,
            'content': 'Building first.',
            'tool_calls': [
                {
                    'name': 'run_command',
                    'args': {'CommandLine': 'cargo build --release', 'toolSummary': 'Build in background'},
                },
                # an edit still running in the background: no file touched yet
                {
                    'name': 'edit_file',
                    'args': {
                        'Path': f'{ALPHA}/Cargo.toml',
                        'Target': '[features]',
                        'Replacement': '[features]\nfast = []',
                    },
                },
            ],
        },
        {
            'step_index': 14,
            'source': 'SYSTEM',
            'type': 'GENERIC',
            'status': 'RUNNING',
            'created_at': at(22),
            'content': 'Tool is running as a background task',
        },
        {
            'step_index': 15,
            'source': 'SYSTEM',
            'type': 'GENERIC',
            'status': 'RUNNING',
            'created_at': at(22),
            'content': 'Tool is running as a background task',
        },
        {
            'step_index': 16,
            'source': 'SYSTEM',
            'type': 'ERROR_MESSAGE',
            'status': 'DONE',
            'created_at': at(23),
            'error': 'API error (attempt 1): 503 overloaded',
        },
        {
            'step_index': 17,
            'source': 'MODEL',
            'type': 'PLANNER_RESPONSE',
            'status': 'DONE',
            'created_at': at(24),
            'model': pro,
            'tool_calls': [
                {
                    'name': 'edit_file',
                    'args': {
                        'Path': f'{ALPHA}/tests/parse.rs',
                        'Target': '// tests',
                        'Replacement': '#[test] fn empty() {}',
                    },
                }
            ],
        },
        {
            'step_index': 18,
            'source': 'SYSTEM',
            'type': 'GENERIC',
            'status': 'DONE',
            'created_at': at(25),
            'content': 'Edited',
            'media': [{'mime_type': 'image/png', 'uri': media_uri}],
        },
        {
            'step_index': 19,
            'source': 'SYSTEM',
            'type': 'CHECKPOINT',
            'status': 'DONE',
            'created_at': at(26),
            'content': 'Checkpoint saved',
        },
        {
            'step_index': 20,
            'source': 'SYSTEM',
            'type': 'GENERIC',
            'status': 'DONE',
            'created_at': at(27),
            'content': 'orphan output',
        },
        {
            'step_index': 21,
            'source': 'MODEL',
            'type': 'PLANNER_RESPONSE',
            'status': 'DONE',
            'created_at': at(28),
            'model': pro,
            'thinking': 'Tests pass now',
            'content': 'Tests added.',
        },
        'not json {',
        {
            'step_index': 22,
            'source': 'USER_EXPLICIT',
            'type': 'USER_INPUT',
            'status': 'DONE',
            'created_at': at(40),
            'content': 'Ship it',
        },
        {
            'step_index': 23,
            'source': 'MODEL',
            'type': 'PLANNER_RESPONSE',
            'status': 'DONE',
            'created_at': at(41),
            'model': flash,
            'tool_calls': [
                {'name': 'mcp_weather_get_weather', 'args': {'city': 'Paris', 'toolSummary': 'Check weather'}},
                {'name': 'search_web', 'args': {'query': 'agy release notes'}},
            ],
        },
        {
            'step_index': 24,
            'source': 'SYSTEM',
            'type': 'GENERIC',
            'status': 'DONE',
            'created_at': at(42),
            'content': 'Sunny',
        },
        {
            'step_index': 25,
            'source': 'SYSTEM',
            'type': 'ERROR_MESSAGE',
            'status': 'DONE',
            'created_at': at(43),
            'error': 'API error (attempt 3): quota exceeded',
        },
        {
            'step_index': 26,
            'source': 'USER_EXPLICIT',
            'type': 'USER_INPUT',
            'status': 'DONE',
            'created_at': at(50),
            'content': agy_request('', metadata='The current local time is: 2026-11-20T10:00:50+00:00.'),
        },
        {
            'step_index': 27,
            'source': 'MODEL',
            'type': 'PLANNER_RESPONSE',
            'status': 'DONE',
            'created_at': at(51),
            'model': flash,
            'tool_calls': [{'name': 'run_command', 'args': {'CommandLine': 'git status'}}],
        },
    ]


def agy_conv_main():
    """`agy_conv/`: an agy root whose conversations' logs carry every record form P2 reads
    (`tests/agy_conversation.rs`)."""
    if AGY_CONV_OUT.exists():
        shutil.rmtree(AGY_CONV_OUT)
    for sub in ('annotations', 'brain', 'conversations'):
        (AGY_CONV_OUT / sub).mkdir(parents=True)
    c_rich, c_sub, c_partial, c_empty, c_gone, c_hist, c_nolog, c_cjk, c_retry = (aid(n) for n in range(0x31, 0x3A))

    def row(id_, preview, created, **kw):
        sec = int(datetime.fromisoformat(created.replace('Z', '+00:00')).timestamp())
        r = {
            'id': id_,
            'title': '',
            'preview': preview,
            'step_count': 2,
            'last_modified_time': created.replace('T', ' ').replace('Z', '.000000+00:00'),
            'last_user_input_time': created.replace('T', ' ').replace('Z', '.000000+00:00'),
            'workspace_uris': json.dumps([f'file://{ALPHA}']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(created_sec=sec, workspaces=[(f'file://{ALPHA}', 'master')]),
        }
        r.update(kw)
        return r

    rows = [
        # agy's summary of it, not what the user typed: the log's input is the first prompt
        row(c_rich, 'Parser work (auto title)', '2026-11-20T10:00:00Z', step_count=28),
        row(c_sub, '', '2026-11-20T10:00:05Z', agent_name='self', parent_conversation_id=c_rich, nesting_depth=1),
        row(c_partial, 'Partial log', '2026-11-21T09:00:00Z', status='CASCADE_RUN_STATUS_RUNNING', not_fully_idle=1),
        row(c_empty, 'Typed before the log', '2026-11-21T09:30:00Z', step_count=0),
        row(c_gone, 'Will be deleted', '2026-11-19T08:00:00Z'),
        row(c_nolog, 'Early prompt', '2026-11-18T08:00:00Z'),
        row(c_cjk, '解析器重构', '2026-11-22T08:00:00Z', step_count=5),
        row(c_retry, 'Reply with exactly: pong', '2026-11-17T08:00:00Z', step_count=3),
    ]
    conn = open_agy_summaries(AGY_CONV_OUT / 'conversation_summaries.db')
    for r in rows:
        insert_agy_summary(conn, r)
        (AGY_CONV_OUT / 'conversations' / f'{r["id"]}.db').write_bytes(b'placeholder')
    conn.execute('INSERT INTO conversation_parents VALUES (?, ?)', (c_sub, c_rich))
    conn.commit()
    conn.close()

    def log(id_, lines, tail: str | None = None):
        path = AGY_CONV_OUT / 'brain' / id_ / '.system_generated' / 'logs' / 'transcript_full.jsonl'
        write_jsonl(path, lines)
        if tail is not None:
            with path.open('a', encoding='utf-8') as fp:
                fp.write(tail)
        return path

    # a path of the agy root it was written in, as agy writes it (the file is not needed)
    media = f'file:///Users/me/.gemini/antigravity-cli/brain/{c_rich}/.system_generated/logs/media/step_18_media_0.png'
    log(c_rich, agy_conv_rich_lines(media))
    log(
        c_sub,
        [
            {
                'step_index': 0,
                'source': 'SYSTEM',
                'type': 'SYSTEM_MESSAGE',
                'status': 'DONE',
                'created_at': '2026-11-20T10:00:05Z',
                'content': agy_system('You are a subagent. Run the shell command for your parent.'),
            },
            {
                'step_index': 1,
                'source': 'SYSTEM',
                'type': 'SYSTEM_MESSAGE',
                'status': 'DONE',
                'created_at': '2026-11-20T10:00:06Z',
                'content': agy_system('Reminder: report back when done.'),
            },
        ],
    )
    log(
        c_partial,
        [
            {
                'step_index': 0,
                'source': 'USER_EXPLICIT',
                'type': 'USER_INPUT',
                'status': 'DONE',
                'created_at': '2026-11-21T09:00:00Z',
                'content': agy_request('Start the job'),
            },
            {
                'step_index': 1,
                'source': 'MODEL',
                'type': 'PLANNER_RESPONSE',
                'status': 'DONE',
                'created_at': '2026-11-21T09:00:01Z',
                'model': 'gemini-3-pro',
                'content': 'Working on it',
                'tool_calls': [{'name': 'run_command', 'args': {'CommandLine': 'make job'}}],
            },
            {
                'step_index': 2,
                'source': 'SYSTEM',
                'type': 'GENERIC',
                'status': 'DONE',
                'created_at': '2026-11-21T09:00:02Z',
                'content': 'job done',
            },
        ],
        tail='{"step_index":3,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","content":"<USER_REQUEST>\\nhalf',
    )
    log(c_empty, [])
    # what the user said in Claude's S3 too (`history_main`), and the word Codex's main thread has
    # (`history_threads`): a search finds each source's own (agy-p2-search); CJK for the trigram and
    # the two-character `LIKE` paths; two calls of one tool
    log(
        c_cjk,
        [
            {
                'step_index': 0,
                'source': 'USER_EXPLICIT',
                'type': 'USER_INPUT',
                'status': 'DONE',
                'created_at': '2026-11-22T08:00:00Z',
                'content': agy_request('帮我重构一下解析器，处理嵌套数组。谢谢'),
            },
            {
                'step_index': 1,
                'source': 'MODEL',
                'type': 'PLANNER_RESPONSE',
                'status': 'DONE',
                'created_at': '2026-11-22T08:00:01Z',
                'model': 'gemini-3-pro',
                'thinking': '先看解析器的入口',
                'content': '好的，我先看看现有的解析器实现。',
                'tool_calls': [
                    {'name': 'run_command', 'args': {'CommandLine': 'rg 解析器 src', 'toolSummary': '查找解析器'}},
                    {'name': 'run_command', 'args': {'CommandLine': 'rg 嵌套数组 src'}},
                ],
            },
            {
                'step_index': 2,
                'source': 'SYSTEM',
                'type': 'GENERIC',
                'status': 'DONE',
                'created_at': '2026-11-22T08:00:02Z',
                'content': 'src/parse.rs:1: // 解析器入口',
            },
            {
                'step_index': 3,
                'source': 'SYSTEM',
                'type': 'GENERIC',
                'status': 'DONE',
                'created_at': '2026-11-22T08:00:03Z',
                'content': 'no matches',
            },
            {
                'step_index': 4,
                'source': 'MODEL',
                'type': 'PLANNER_RESPONSE',
                'status': 'DONE',
                'created_at': '2026-11-22T08:00:04Z',
                'model': 'gemini-3-pro',
                'content': '解析器已经重构完成，嵌套数组现在可以正确处理。',
            },
        ],
    )
    # an API error, then a retry whose reply is text alone (no thinking, no call): the reply ends
    # the card, the error is a step of it (the frozen copy's `0f6c4843`, agy-p2-search-r2)
    log(
        c_retry,
        [
            {
                'step_index': 0,
                'source': 'USER_EXPLICIT',
                'type': 'USER_INPUT',
                'status': 'DONE',
                'created_at': '2026-11-17T08:00:00Z',
                'content': agy_request('Reply with exactly: pong'),
            },
            {
                'step_index': 1,
                'source': 'SYSTEM',
                'type': 'ERROR_MESSAGE',
                'status': 'DONE',
                'error': 'API error (attempt 1): request failed: EOF',
                'created_at': '2026-11-17T08:00:01Z',
            },
            {
                'step_index': 2,
                'source': 'MODEL',
                'type': 'PLANNER_RESPONSE',
                'status': 'DONE',
                'created_at': '2026-11-17T08:00:05Z',
                'model': 'gemini-3-flash',
                'input_tokens': 2041,
                'cache_read_tokens': 10774,
                'output_tokens': 1,
                'content': 'pong',
            },
        ],
    )
    log(
        c_gone,
        [
            {
                'step_index': 0,
                'source': 'USER_EXPLICIT',
                'type': 'USER_INPUT',
                'status': 'DONE',
                'created_at': '2026-11-19T08:00:00Z',
                'content': agy_request('Remember this'),
            },
            {
                'step_index': 1,
                'source': 'MODEL',
                'type': 'PLANNER_RESPONSE',
                'status': 'DONE',
                'created_at': '2026-11-19T08:00:01Z',
                'model': 'gemini-3-pro',
                'content': 'Noted',
            },
        ],
    )

    write_jsonl(
        AGY_CONV_OUT / 'history.jsonl',
        [
            # agy writes a conversation's first prompt without its id
            {'display': 'Fix the parser\nplease', 'timestamp': ms('2026-11-20T10:00:01Z'), 'workspace': ALPHA},
            {
                'display': 'Now add tests for <b>empty</b> input',
                'timestamp': ms('2026-11-20T10:00:20Z'),
                'workspace': ALPHA,
                'conversationId': c_rich,
            },
            {
                'display': 'Ship it',
                'timestamp': ms('2026-11-20T10:00:40Z'),
                'workspace': ALPHA,
                'conversationId': c_rich,
            },
            {
                'display': 'Follow-up of the early one',
                'timestamp': ms('2026-11-18T08:05:00Z'),
                'workspace': ALPHA,
                'conversationId': c_nolog,
            },
            {
                'display': 'Only history knows 1',
                'timestamp': ms('2026-11-10T09:00:00Z'),
                'workspace': ALPHA,
                'conversationId': c_hist,
            },
            {
                'display': 'Only history knows 2',
                'timestamp': 'not-a-timestamp',
                'workspace': ALPHA,
                'conversationId': c_hist,
            },
        ],
    )
    print(f'wrote {AGY_CONV_OUT}')


def agy_main():
    if AGY_OUT.exists():
        shutil.rmtree(AGY_OUT)
    AGY_OUT.mkdir(parents=True)
    (AGY_OUT / 'annotations').mkdir()
    (AGY_OUT / 'brain').mkdir()
    (AGY_OUT / 'conversations').mkdir()

    a_plain = aid(1)
    a_running = aid(2)
    a_agent = aid(3)
    a_sub = aid(4)
    a_empty = aid(5)
    a_nolog = aid(6)
    a_noconv = aid(7)
    a_quoted = aid(8)
    a_multiws = aid(9)
    a_nocwd = aid(10)
    a_twin = S1
    a_hist_only = aid(0x20)

    ts_sec = lambda iso: int(datetime.fromisoformat(iso.replace('Z', '+00:00')).timestamp())

    rows = [
        {
            'id': a_plain,
            'title': 'Fix the agy parser',
            'preview': 'Fix the parser bug\nwith details',
            'step_count': 6,
            'last_modified_time': '2026-11-20 10:05:30.123456+00:00',
            'last_user_input_time': '2026-11-20 10:04:00.000000+00:00',
            'workspace_uris': json.dumps([f'file://{ALPHA}']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(
                created_sec=ts_sec('2026-11-20T10:00:00Z'),
                created_nano=250_000_000,
                workspaces=[(f'file://{ALPHA}', 'feat/agy-p1')],
            ),
            'conv_db': True,
            'transcript': 'full',
            'annotation': 'title:"Fix the agy parser"',
        },
        {
            'id': a_running,
            'title': '',
            'preview': 'Run the build',
            'step_count': 3,
            'last_modified_time': '2026-11-21 08:02:10.50000+00:00',
            'last_user_input_time': '2026-11-21 08:01:00.000000+00:00',
            'workspace_uris': json.dumps([f'file://{ALPHA}']),
            'status': 'CASCADE_RUN_STATUS_RUNNING',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 1,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(
                created_sec=ts_sec('2026-11-21T08:00:00Z'),
                workspaces=[(f'file://{ALPHA}', 'master')],
            ),
            'conv_db': True,
            'transcript': 'full',
            'annotation': r'title:"Running \"quoted\" task"',
        },
        {
            'id': a_agent,
            'title': '',
            'preview': 'Check MCP tools\nsecond line',
            'step_count': 4,
            'last_modified_time': '2026-11-19 09:10:00.000000+00:00',
            'last_user_input_time': '2026-11-19 09:05:00.000000+00:00',
            'workspace_uris': json.dumps([f'file://{BETA}']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': 'mcponly',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': 'grp-1',
            'raw_summary': pb_raw_summary(
                created_sec=ts_sec('2026-11-19T09:00:00Z'),
                workspaces=[(f'file://{BETA}', 'main')],
            ),
            'conv_db': True,
            'transcript': 'short',
            'annotation': None,
        },
        {
            'id': a_sub,
            'title': '',
            'preview': '',
            'step_count': 5,
            'last_modified_time': '2026-11-20 10:03:00.000000+00:00',
            'last_user_input_time': '2026-11-20 10:02:00.000000+00:00',
            'workspace_uris': json.dumps([f'file://{ALPHA}']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': 'self',
            'project_id': 'default-cli-project',
            'parent_conversation_id': a_plain,
            'nesting_depth': 1,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(
                created_sec=ts_sec('2026-11-20T10:02:00Z'),
                workspaces=[(f'file://{ALPHA}', 'feat/agy-p1')],
                parent_id=a_plain,
                agent_name='self',
                agent_role='Shell Command Runner',
            ),
            'conv_db': True,
            'transcript': 'full',
            'annotation': None,
        },
        {
            'id': a_empty,
            'title': '',
            'preview': '',
            'step_count': 0,
            'last_modified_time': '0001-01-01 00:00:00+00:00',
            'last_user_input_time': '0001-01-01 00:00:00+00:00',
            'workspace_uris': json.dumps([f'file://{ALPHA}']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(
                created_sec=ts_sec('2026-11-18T05:00:00Z'),
                workspaces=[(f'file://{ALPHA}', 'master')],
            ),
            'conv_db': True,
            'transcript': None,
            'annotation': None,
        },
        {
            'id': a_nolog,
            'title': 'Early greeting',
            'preview': 'Early greeting',
            'step_count': 2,
            'last_modified_time': '2026-11-04 01:31:27.640109+00:00',
            'last_user_input_time': '2026-11-04 01:31:23.434545+00:00',
            'workspace_uris': json.dumps(['file:///Users/me/Work/alpha']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(
                created_sec=ts_sec('2026-11-04T01:31:20Z'),
                workspaces=[('file:///Users/me/Work/alpha', 'main')],
            ),
            'conv_db': True,
            'transcript': None,
            'annotation': 'title:"Early greeting"',
        },
        {
            'id': a_noconv,
            'title': 'Ghost conversation',
            'preview': 'Missing conv db',
            'step_count': 2,
            'last_modified_time': '2026-11-17 12:00:00.000000+00:00',
            'last_user_input_time': '2026-11-17 11:59:00.000000+00:00',
            'workspace_uris': json.dumps(['file:///Users/me/Code/agy-only']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(
                created_sec=ts_sec('2026-11-17T11:58:00Z'),
                workspaces=[('file:///Users/me/Code/agy-only', None)],
            ),
            'conv_db': False,
            'transcript': 'full',
            'annotation': None,
        },
        {
            'id': a_quoted,
            'title': 'Quoted path session',
            'preview': 'Work in quoted path',
            'step_count': 2,
            'last_modified_time': '2026-11-16 15:00:00.000000+00:00',
            'last_user_input_time': '2026-11-16 14:59:00.000000+00:00',
            'workspace_uris': json.dumps(['file:///Users/me/My%20Code/O%27Brien']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(
                created_sec=ts_sec('2026-11-16T14:55:00Z'),
                workspaces=[('file:///Users/me/My%20Code/O%27Brien', 'fix/quote')],
            ),
            'conv_db': True,
            'transcript': 'full',
            'annotation': None,
        },
        {
            'id': a_multiws,
            'title': 'Multi workspace session',
            'preview': 'Compare two repos',
            'step_count': 2,
            'last_modified_time': '2026-11-22 12:05:00.000000+00:00',
            'last_user_input_time': '2026-11-22 12:04:00.000000+00:00',
            'workspace_uris': json.dumps([f'file://{ALPHA}', f'file://{BETA}']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(
                created_sec=ts_sec('2026-11-22T12:00:00Z'),
                workspaces=[(f'file://{ALPHA}', 'master'), (f'file://{BETA}', 'dev')],
            ),
            'conv_db': True,
            'transcript': 'full',
            'annotation': None,
        },
        {
            'id': a_nocwd,
            'title': 'No workspace session',
            'preview': 'Prompt without workspace',
            'step_count': 2,
            'last_modified_time': '2026-11-15 08:00:00.000000+00:00',
            'last_user_input_time': '2026-11-15 07:59:00.000000+00:00',
            'workspace_uris': '[]',
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': b'\xff\xff\xff\x07',  # malformed protobuf: degrades cleanly
            'conv_db': True,
            'transcript': 'full',
            'annotation': None,
        },
        {
            'id': a_twin,
            'title': 'agy twin of a claude session',
            'preview': 'Hello from agy twin',
            'step_count': 2,
            'last_modified_time': '2026-11-20 11:00:00.000000+00:00',
            'last_user_input_time': '2026-11-20 10:59:00.000000+00:00',
            'workspace_uris': json.dumps([f'file://{ALPHA}']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(
                created_sec=ts_sec('2026-11-20T10:58:00Z'),
                workspaces=[(f'file://{ALPHA}', 'master')],
            ),
            'conv_db': True,
            'transcript': 'full',
            'annotation': None,
        },
    ]

    conn = open_agy_summaries(AGY_OUT / 'conversation_summaries.db')
    for r in rows:
        insert_agy_summary(conn, r)
        if r['conv_db']:
            (AGY_OUT / 'conversations' / f'{r["id"]}.db').write_bytes(b'placeholder')
        brain_dir = AGY_OUT / 'brain' / r['id']
        brain_dir.mkdir(parents=True, exist_ok=True)
        if r['transcript']:
            logs_dir = brain_dir / '.system_generated' / 'logs'
            logs_dir.mkdir(parents=True, exist_ok=True)
            name = 'transcript_full.jsonl' if r['transcript'] == 'full' else 'transcript.jsonl'
            if r['id'] == a_plain:
                lines = [
                    {'type': 'USER_INPUT', 'step_index': 0, 'content': r['preview']},
                    {
                        'type': 'PLANNER_RESPONSE',
                        'step_index': 1,
                        'content': 'Mentioning USER_INPUT inside assistant text must not count',
                    },
                    {'type': 'USER_INPUT', 'step_index': 2, 'content': 'Now add tests'},
                    {'type': 'GENERIC', 'step_index': 3, 'content': 'tool call'},
                    {'type': 'USER_INPUT', 'step_index': 4, 'content': 'Ship it'},
                    'malformed json line with USER_INPUT',
                ]
            else:
                lines = [
                    {'type': 'USER_INPUT', 'step_index': 0, 'content': r['preview'] or 'hello'},
                    {'type': 'PLANNER_RESPONSE', 'step_index': 1, 'content': 'Done'},
                ]
            write_jsonl(logs_dir / name, lines)
        if r['annotation']:
            (AGY_OUT / 'annotations' / f'{r["id"]}.pbtxt').write_text(r['annotation'], encoding='utf-8')
    conn.commit()
    conn.close()

    write_jsonl(
        AGY_OUT / 'history.jsonl',
        [
            # slash command: must be ignored
            {'display': '/usage', 'timestamp': ms('2026-11-20T10:01:00Z'), 'workspace': ALPHA, 'type': 'slash_command'},
            # slash command WITH conversationId: must also be ignored
            {
                'display': '/model',
                'timestamp': ms('2026-11-20T10:01:30Z'),
                'workspace': ALPHA,
                'conversationId': a_plain,
                'type': 'slash_command',
            },
            # first prompt (no conversationId): must not create a row
            {'display': 'Fix the parser bug', 'timestamp': ms('2026-11-20T10:00:00Z'), 'workspace': ALPHA},
            # follow-up prompts for a_plain
            {
                'display': 'Now add tests',
                'timestamp': ms('2026-11-20T10:03:00Z'),
                'workspace': ALPHA,
                'conversationId': a_plain,
            },
            {
                'display': 'Ship it',
                'timestamp': ms('2026-11-20T10:04:00Z'),
                'workspace': ALPHA,
                'conversationId': a_plain,
            },
            # history-only conversation (no workspace -> unknown project)
            {
                'display': 'Lost conversation prompt 1',
                'timestamp': ms('2026-11-10T09:00:00Z'),
                'conversationId': a_hist_only,
            },
            {'display': 'Lost conversation prompt 2', 'timestamp': 'not-a-timestamp', 'conversationId': a_hist_only},
        ],
    )
    print(f'wrote {AGY_OUT}')

    # Minimal layout: fewer columns, no conversation_parents table
    if AGY_MINIMAL_OUT.exists():
        shutil.rmtree(AGY_MINIMAL_OUT)
    AGY_MINIMAL_OUT.mkdir(parents=True)
    mconn = sqlite3.connect(AGY_MINIMAL_OUT / 'conversation_summaries.db')
    mconn.executescript(
        """
        CREATE TABLE conversation_summaries (
            conversation_id TEXT PRIMARY KEY,
            preview TEXT NOT NULL DEFAULT "",
            last_modified_time datetime NOT NULL
        );
        """
    )
    mconn.execute(
        'INSERT INTO conversation_summaries VALUES (?, ?, ?)',
        (a_plain, 'Minimal table row', '2026-11-20 10:05:30.000000+00:00'),
    )
    mconn.commit()
    mconn.close()
    print(f'wrote {AGY_MINIMAL_OUT}')


AGY_USAGE_OUT = Path(__file__).parent / 'agy_usage'


def agy_planner(step, created, model, tokens, *, content=None, tools=()):
    """A `PLANNER_RESPONSE` of the usage fixture. `model`: a name, None for `"model": null`, or
    `...` (Ellipsis) for no `model` key; `tokens`: (input, cache_read, output), any of them None
    for a field left out, or None for none of the three."""
    r = {'step_index': step, 'source': 'MODEL', 'type': 'PLANNER_RESPONSE', 'status': 'DONE', 'created_at': created}
    if model is not ...:
        r['model'] = model
    if content is not None:
        r['content'] = content
    if tools:
        r['tool_calls'] = [{'name': name, 'args': args} for name, args in tools]
    if tokens is not None:
        for key, n in zip(('input_tokens', 'cache_read_tokens', 'output_tokens'), tokens):
            if n is not None:
                r[key] = n
    if step is None:
        del r['step_index']
    return r


def agy_input(step, created, text):
    return {
        'step_index': step,
        'source': 'USER_EXPLICIT',
        'type': 'USER_INPUT',
        'status': 'DONE',
        'created_at': created,
        'content': agy_request(text),
    }


def agy_result(step, created, text):
    return {
        'step_index': step,
        'source': 'SYSTEM',
        'type': 'GENERIC',
        'status': 'DONE',
        'created_at': created,
        'content': text,
    }


def agy_usage_main():
    """`agy_usage/`: an agy root whose `PLANNER_RESPONSE`s carry usage to work out by hand
    (`tests/agy_usage.rs`, P3 agy-p3-ingest): uncached input and cache reads mixed, calls either
    side of 04:00 UTC, Claude models as agy names them, `"model": null` and no `model` key, a
    response without a step and one without usage, a parent with a child (its summary's
    `parent_conversation_id`) and a grandchild (`conversation_parents`), a conversation whose parent
    agy does not have, and two that name each other (one through `raw_summary`)."""
    if AGY_USAGE_OUT.exists():
        shutil.rmtree(AGY_USAGE_OUT)
    for sub in ('annotations', 'brain', 'conversations'):
        (AGY_USAGE_OUT / sub).mkdir(parents=True)
    u_main, u_parent, u_child, u_grand, u_orphan, u_cycle_a, u_cycle_b = (aid(n) for n in range(0x51, 0x58))
    u_missing_parent = aid(0x5F)

    def row(id_, preview, created, **kw):
        sec = int(datetime.fromisoformat(created.replace('Z', '+00:00')).timestamp())
        raw_parent = kw.pop('raw_parent', None)
        r = {
            'id': id_,
            'title': '',
            'preview': preview,
            'step_count': 4,
            'last_modified_time': created.replace('T', ' ').replace('Z', '.000000+00:00'),
            'last_user_input_time': created.replace('T', ' ').replace('Z', '.000000+00:00'),
            'workspace_uris': json.dumps([f'file://{ALPHA}']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(
                created_sec=sec, workspaces=[(f'file://{ALPHA}', 'master')], parent_id=raw_parent
            ),
        }
        r.update(kw)
        return r

    rows = [
        row(u_main, 'Mixed usage', '2026-11-20T03:40:00Z'),
        row(u_parent, 'Parent', '2026-11-21T09:00:00Z'),
        row(u_child, '', '2026-11-21T09:00:30Z', agent_name='self', parent_conversation_id=u_parent, nesting_depth=1),
        row(u_grand, '', '2026-11-21T09:02:30Z', agent_name='self', nesting_depth=2),
        row(u_orphan, 'Orphan', '2026-11-22T10:00:00Z', parent_conversation_id=u_missing_parent, nesting_depth=1),
        row(u_cycle_a, 'Cycle A', '2026-11-22T11:00:00Z', parent_conversation_id=u_cycle_b),
        row(u_cycle_b, 'Cycle B', '2026-11-22T11:04:00Z', raw_parent=u_cycle_a),
    ]
    conn = open_agy_summaries(AGY_USAGE_OUT / 'conversation_summaries.db')
    for r in rows:
        insert_agy_summary(conn, r)
        (AGY_USAGE_OUT / 'conversations' / f'{r["id"]}.db').write_bytes(b'placeholder')
    conn.execute('INSERT INTO conversation_parents VALUES (?, ?)', (u_grand, u_child))
    conn.commit()
    conn.close()

    def log(id_, lines):
        write_jsonl(AGY_USAGE_OUT / 'brain' / id_ / '.system_generated' / 'logs' / 'transcript_full.jsonl', lines)

    neon, flash = 'gemini-4-neon-high', 'gemini-3.8-flash-low'
    run = [('run_command', {'CommandLine': 'ls', 'Cwd': ALPHA})]
    # u_main, hand-worked: before 04:00 UTC (usage day 2026-11-19) steps 1 and 3; after it
    # (2026-11-20) steps 5, 7, 9, 11. Step 8 has no usage, the response between 9 and 10 no step:
    # neither counts.
    log(
        u_main,
        [
            agy_input(0, '2026-11-20T03:40:00Z', 'List the files'),
            agy_planner(1, '2026-11-20T03:41:00Z', neon, (1000, 0, 100), tools=run),
            agy_result(2, '2026-11-20T03:41:05Z', 'a.txt'),
            agy_planner(3, '2026-11-20T03:59:30Z', neon, (200, 1500, 50), content='One file: a.txt'),
            agy_input(4, '2026-11-20T04:10:00Z', 'Read it'),
            agy_planner(5, '2026-11-20T04:10:30Z', 'claude-opus-5-5-high', (300, 1700, 80), tools=run),
            agy_result(6, '2026-11-20T04:10:35Z', 'hello'),
            agy_planner(7, '2026-11-20T04:20:00Z', None, (50, 2000, 20), content='It says hello'),
            agy_planner(8, '2026-11-20T04:30:00Z', neon, None, content='No usage on this one'),
            agy_planner(9, '2026-11-20T05:00:00Z', ..., (70, 0, 7), content='Model not named'),
            agy_planner(None, '2026-11-20T05:10:00Z', neon, (999, 999, 999), content='No step'),
            agy_input(10, '2026-11-20T05:30:00Z', 'Thanks'),
            agy_planner(11, '2026-11-20T05:31:00Z', flash, (400, None, 40), content='You are welcome'),
        ],
    )
    # the parent's calls, then the child's and the grandchild's (which count under the parent);
    # step 3's prompt is past pricing::LONG_PROMPT
    log(
        u_parent,
        [
            agy_input(0, '2026-11-21T09:00:00Z', 'Split the work'),
            agy_planner(
                1, '2026-11-21T09:00:10Z', neon, (1000, 0, 100), tools=[('invoke_subagent', {'Task': 'count'})]
            ),
            agy_result(2, '2026-11-21T09:04:00Z', 'counted'),
            agy_planner(3, '2026-11-21T09:05:00Z', neon, (100, 120_000, 60), content='Done'),
        ],
    )
    log(
        u_child,
        [
            {
                'step_index': 0,
                'source': 'SYSTEM',
                'type': 'SYSTEM_MESSAGE',
                'status': 'DONE',
                'created_at': '2026-11-21T09:00:30Z',
                'content': agy_system('You are a subagent. Count the files.'),
            },
            agy_planner(1, '2026-11-21T09:01:00Z', flash, (500, 0, 50), tools=[('invoke_subagent', {'Task': 'list'})]),
            agy_result(2, '2026-11-21T09:02:50Z', 'listed'),
            agy_planner(3, '2026-11-21T09:03:00Z', flash, (50, 600, 30), content='3 files'),
        ],
    )
    log(
        u_grand,
        [
            {
                'step_index': 0,
                'source': 'SYSTEM',
                'type': 'SYSTEM_MESSAGE',
                'status': 'DONE',
                'created_at': '2026-11-21T09:02:30Z',
                'content': agy_system('You are a subagent. List the files.'),
            },
            agy_planner(1, '2026-11-21T09:02:40Z', 'claude-sonnet-5-5-low', (300, 0, 30), content='a b c'),
        ],
    )
    log(
        u_orphan,
        [
            agy_input(0, '2026-11-22T10:00:00Z', 'Alone'),
            agy_planner(1, '2026-11-22T10:00:10Z', neon, (600, 0, 60), content='ok'),
        ],
    )
    log(
        u_cycle_a,
        [
            agy_input(0, '2026-11-22T11:00:00Z', 'A'),
            agy_planner(1, '2026-11-22T11:00:10Z', neon, (100, 0, 10), content='a'),
        ],
    )
    log(
        u_cycle_b,
        [
            agy_input(0, '2026-11-22T11:04:00Z', 'B'),
            agy_planner(1, '2026-11-22T11:05:00Z', neon, (200, 0, 20), content='b'),
        ],
    )
    print(f'wrote {AGY_USAGE_OUT}')


AGY_PRICING_OUT = Path(__file__).parent / 'agy_pricing'


def agy_pricing_main():
    """`agy_pricing/`: an agy root whose calls are priced and their context worked out by hand
    (`tests/agy_pricing.rs`, P3 agy-p3-price), at the Standard rates of
    `kb/refs/gemini-api-pricing.md` and `kb/refs/claude-api-pricing.md`, USD per million tokens
    (input / cache read / output): Neon 3 / 0.15 / 15; Carbon and Argon 4 / 0.20 / 20 and 3.8 Flash
    1.50 / 0.15 / 7.50 (the doubled prices, whatever the call's date: decision 26); Hydrogen
    1.50 / 0.075 / 7.50; 3.5 Flash-Lite 0.30 / 0.03 / 2.50; Opus 5.5 4 / 0.20 / 20; Sonnet 5.5
    2 / 0.10 / 10; Haiku 5.5 0.10 / 0.01 / 0.50, five times that for a prompt over 100,000.
    Windows: Neon 512,000 and 3.8 Flash 256,000 (agy's own, decisions 24 and 29), GPT-OSS 120B
    131,072 (no price), Claude 5.5 1M; 3.5 Flash-Lite has a price and no known window."""
    if AGY_PRICING_OUT.exists():
        shutil.rmtree(AGY_PRICING_OUT)
    for sub in ('annotations', 'brain', 'conversations'):
        (AGY_PRICING_OUT / sub).mkdir(parents=True)
    p_mixed, p_claude, p_new, p_oss, p_lite, p_neon = (aid(n) for n in range(0x61, 0x67))

    def row(id_, preview, created):
        sec = int(datetime.fromisoformat(created.replace('Z', '+00:00')).timestamp())
        stamp = created.replace('T', ' ').replace('Z', '.000000+00:00')
        return {
            'id': id_,
            'title': '',
            'preview': preview,
            'step_count': 4,
            'last_modified_time': stamp,
            'last_user_input_time': stamp,
            'workspace_uris': json.dumps([f'file://{ALPHA}']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(created_sec=sec, workspaces=[(f'file://{ALPHA}', 'master')]),
        }

    rows = [
        row(p_mixed, 'Priced and unpriced', '2026-11-24T10:00:00Z'),
        row(p_claude, 'Claude in agy', '2026-11-24T11:00:00Z'),
        row(p_new, 'New prices', '2026-11-25T09:00:00Z'),
        row(p_oss, 'GPT-OSS only', '2026-11-25T10:00:00Z'),
        row(p_lite, 'Flash-Lite', '2026-11-25T11:00:00Z'),
        row(p_neon, 'Neon window', '2026-11-25T12:00:00Z'),
    ]
    conn = open_agy_summaries(AGY_PRICING_OUT / 'conversation_summaries.db')
    for r in rows:
        insert_agy_summary(conn, r)
        (AGY_PRICING_OUT / 'conversations' / f'{r["id"]}.db').write_bytes(b'placeholder')
    conn.commit()
    conn.close()

    def log(id_, start, calls):
        """A prompt, then `calls` ((model, tokens), ...) at odd steps a minute apart."""
        at = datetime.fromisoformat(start.replace('Z', '+00:00'))
        lines = [agy_input(0, start, 'Go')]
        for n, (model, tokens) in enumerate(calls):
            created = (at.replace(minute=n + 1)).strftime('%Y-%m-%dT%H:%M:%SZ')
            lines.append(agy_planner(2 * n + 1, created, model, tokens, content=f'call {n + 1}'))
        write_jsonl(AGY_PRICING_OUT / 'brain' / id_ / '.system_generated' / 'logs' / 'transcript_full.jsonl', lines)

    # priced and unpriced in one row: Neon-high 10,000 × 3 + 90,000 × 0.15 + 2,000 × 15 = $0.0735;
    # Neon-low (a 200,000 prompt: Gemini has no long-prompt tier) 4,000 × 3 + 196,000 × 0.15 +
    # 1,000 × 15 = $0.0564; GPT-OSS, the orchestrator and `"model": null` have no price. The row:
    # $0.1299, 2 calls priced, 3 not. The last call has no model: no Ctx (500 tokens known).
    log(
        p_mixed,
        '2026-11-24T10:00:00Z',
        [
            ('gemini-4-neon-high', (10_000, 90_000, 2_000)),
            ('gpt-oss-120b-medium', (2_000, 0, 500)),
            ('gemini-pro-orchestrator', (1_000, 0, 100)),
            ('gemini-4-neon-low', (4_000, 196_000, 1_000)),
            (None, (500, 0, 50)),
        ],
    )
    # Claude as agy names it: Opus-high 1,000 × 4 + 9,000 × 0.20 + 500 × 20 = $0.0158; Haiku-low
    # with a 101,000 prompt at its long tier 1,000 × 0.50 + 100,000 × 0.05 + 1,000 × 2.50 = $0.008;
    # with a 100,000 one at its standard rates 1,000 × 0.10 + 99,000 × 0.01 + 1,000 × 0.50 =
    # $0.00159; Sonnet-medium 2,000 × 2 + 1,000 × 10 = $0.014. The row: $0.03939; Ctx 2,000 / 1M.
    log(
        p_claude,
        '2026-11-24T11:00:00Z',
        [
            ('claude-opus-5-5-high', (1_000, 9_000, 500)),
            ('claude-haiku-5-5-low', (1_000, 100_000, 1_000)),
            ('claude-haiku-5-5-low', (1_000, 99_000, 1_000)),
            ('claude-sonnet-5-5-medium', (2_000, 0, 1_000)),
        ],
    )
    # the new prices on calls made before they start: Carbon and Argon 10,000 × 4 + 100,000 × 0.20 +
    # 1,000 × 20 = $0.08 each (old prices: $0.04); Hydrogen 10,000 × 1.50 + 100,000 × 0.075 +
    # 1,000 × 7.50 = $0.03; Hydrogen-tiered and -sonar have no price; 3.8 Flash 10,000 × 1.50 +
    # 100,000 × 0.15 + 1,000 × 7.50 = $0.0375 (old: $0.01875). The row: $0.2275; Ctx
    # 110,000 / 256,000.
    log(
        p_new,
        '2026-11-25T09:00:00Z',
        [
            ('gemini-4-carbon-medium', (10_000, 100_000, 1_000)),
            ('gemini-4-argon-high', (10_000, 100_000, 1_000)),
            ('gemini-4-hydrogen-xhigh', (10_000, 100_000, 1_000)),
            ('gemini-4-hydrogen-tiered-high', (1_000, 0, 100)),
            ('gemini-4-hydrogen-sonar', (1_000, 0, 100)),
            ('gemini-3.8-flash-high', (10_000, 100_000, 1_000)),
        ],
    )
    # a window without a price: no cost, Ctx 65,536 / 131,072 = 0.5
    log(p_oss, '2026-11-25T10:00:00Z', [('gpt-oss-120b-medium', (65_536, 0, 10))])
    # a price without a known window: 10,000 × 0.30 + 1,000 × 2.50 = $0.0055, no Ctx
    log(p_lite, '2026-11-25T11:00:00Z', [('gemini-3.5-flash-lite', (10_000, 0, 1_000))])
    # Neon's window: 6,000 × 3 + 250,000 × 0.15 + 3,000 × 15 = $0.1005; Ctx 256,000 / 512,000 = 0.5
    log(p_neon, '2026-11-25T12:00:00Z', [('gemini-4-neon-medium', (6_000, 250_000, 3_000))])
    print(f'wrote {AGY_PRICING_OUT}')


AGY_CACHE_OUT = Path(__file__).parent / 'agy_cache'


def agy_cache_main():
    """`agy_cache/`: an agy root whose cache read drops are worked out by hand (`tests/agy_cache.rs`
    and the app's agy turn cards, P3 agy-p3-cache): in step order, adjacent calls of a main
    conversation are compared, a drop is the call before reading 10,000 or more tokens from the
    cache than this one, its cause `model_switch` when both models are known and their base names
    (`pricing::agy_base_model`) differ, else unknown. A subagent (a parent, an orphan's too, or
    `nesting_depth > 0`) is not diagnosed (decision 25): 0x73 has only a parent (one agy does not
    have), 0x74 only `nesting_depth = 1`, 0x72 both; a response without usage is no call
    (decision 30)."""
    if AGY_CACHE_OUT.exists():
        shutil.rmtree(AGY_CACHE_OUT)
    for sub in ('annotations', 'brain', 'conversations'):
        (AGY_CACHE_OUT / sub).mkdir(parents=True)
    c_main, c_child, c_orphan, c_deep, c_steady, c_single, c_nocall = (aid(n) for n in range(0x71, 0x78))
    c_missing_parent = aid(0x7F)

    def row(id_, preview, created, **kw):
        sec = int(datetime.fromisoformat(created.replace('Z', '+00:00')).timestamp())
        stamp = created.replace('T', ' ').replace('Z', '.000000+00:00')
        r = {
            'id': id_,
            'title': '',
            'preview': preview,
            'step_count': 4,
            'last_modified_time': stamp,
            'last_user_input_time': stamp,
            'workspace_uris': json.dumps([f'file://{ALPHA}']),
            'status': 'CASCADE_RUN_STATUS_IDLE',
            'agent_name': '',
            'project_id': 'default-cli-project',
            'parent_conversation_id': '',
            'nesting_depth': 0,
            'not_fully_idle': 0,
            'killed': 0,
            'group_id': '',
            'raw_summary': pb_raw_summary(created_sec=sec, workspaces=[(f'file://{ALPHA}', 'master')]),
        }
        r.update(kw)
        return r

    rows = [
        row(c_main, 'Cache drops', '2026-11-23T09:00:00Z'),
        row(c_child, '', '2026-11-23T09:20:00Z', agent_name='self', parent_conversation_id=c_main, nesting_depth=1),
        # decision 25's conditions apart: the orphan only names a parent agy does not have, the nested
        # one names none (each alone keeps it from being compared); the child has both
        row(c_orphan, 'Orphan', '2026-11-23T10:00:00Z', parent_conversation_id=c_missing_parent),
        row(c_deep, 'Nested', '2026-11-23T10:30:00Z', nesting_depth=1),
        row(c_steady, 'Steady', '2026-11-24T09:00:00Z'),
        row(c_single, 'Single call', '2026-11-24T10:00:00Z'),
        row(c_nocall, 'No call', '2026-11-24T11:00:00Z'),
    ]
    conn = open_agy_summaries(AGY_CACHE_OUT / 'conversation_summaries.db')
    for r in rows:
        insert_agy_summary(conn, r)
        (AGY_CACHE_OUT / 'conversations' / f'{r["id"]}.db').write_bytes(b'placeholder')
    conn.commit()
    conn.close()

    def log(id_, lines):
        write_jsonl(AGY_CACHE_OUT / 'brain' / id_ / '.system_generated' / 'logs' / 'transcript_full.jsonl', lines)

    def system(step, created, text):
        return {
            'step_index': step,
            'source': 'SYSTEM',
            'type': 'SYSTEM_MESSAGE',
            'status': 'DONE',
            'created_at': created,
            'content': agy_system(text),
        }

    neon, neon_low, flash = 'gemini-4-neon-high', 'gemini-4-neon-low', 'gemini-3.8-flash-low'
    run = [('run_command', {'CommandLine': 'ls', 'Cwd': ALPHA})]
    # c_main, card by card (uncached input, cache read, output), 11 calls, 10 compared pairs:
    # TURN 1  step 1 (1,000, 0), step 3 (500, 30,000): read 30k of 31.5k, 95.2%; no drop (a gain)
    # TURN 2  step 5 (2,000, 50,000); step 7 (3,000, 40,000): 10,000 fewer, a drop (the threshold
    #         itself), cause unknown; step 9 (1,000, 30,001): 9,999 fewer, none; step 11 has no
    #         usage, no call (as 0 it would be a 30,001 drop); step 13 neon-low (999, 29,000):
    #         1,001 fewer than step 9, and another effort of the same model is no model change.
    #         Read 149,001 of 156,000, 95.5%
    # TURN 3  step 15 flash (20,000, 0): 29,000 fewer, a drop, and the model changed (neon-low to
    #         flash-low): cause model_switch. 0 of 20k, 0.0%
    # TURN 4  step 17 neon (25,000, 0): the model changed back, no drop (0 to 0); step 18 neon
    #         (1,000, 26,000); step 20 `"model": null` (500, 1,000): 25,000 fewer, a drop, cause
    #         unknown (a model not known is no model change). Read 27,000 of 53,500, 50.5%
    # AUTO    (a system message between turns) step 22 neon (2,000, 0): turn 4 by its USER_INPUTs,
    #         on the automatic card; after an unknown model, no change. 0 of 2k, 0.0%
    log(
        c_main,
        [
            agy_input(0, '2026-11-23T09:00:00Z', 'Look around'),
            agy_planner(1, '2026-11-23T09:00:10Z', neon, (1_000, 0, 100), tools=run),
            agy_result(2, '2026-11-23T09:00:15Z', 'a.txt'),
            agy_planner(3, '2026-11-23T09:00:30Z', neon, (500, 30_000, 50), content='One file'),
            agy_input(4, '2026-11-23T09:05:00Z', 'Go on'),
            agy_planner(5, '2026-11-23T09:05:10Z', neon, (2_000, 50_000, 80), tools=run),
            agy_result(6, '2026-11-23T09:05:15Z', 'b.txt'),
            agy_planner(7, '2026-11-23T09:10:00Z', neon, (3_000, 40_000, 60), tools=run),
            agy_result(8, '2026-11-23T09:10:05Z', 'c.txt'),
            agy_planner(9, '2026-11-23T09:11:00Z', neon, (1_000, 30_001, 40), tools=run),
            agy_result(10, '2026-11-23T09:11:05Z', 'd.txt'),
            agy_planner(11, '2026-11-23T09:12:00Z', neon, None, content='No usage on this one'),
            agy_planner(13, '2026-11-23T09:13:00Z', neon_low, (999, 29_000, 30), content='Done'),
            agy_input(14, '2026-11-23T09:20:00Z', 'Switch to flash'),
            agy_planner(15, '2026-11-23T09:20:10Z', flash, (20_000, 0, 30), content='Flash here'),
            agy_input(16, '2026-11-23T09:30:00Z', 'Back to neon'),
            agy_planner(17, '2026-11-23T09:30:10Z', neon, (25_000, 0, 40), content='Neon again'),
            agy_planner(18, '2026-11-23T09:31:00Z', neon, (1_000, 26_000, 40), tools=run),
            agy_result(19, '2026-11-23T09:31:05Z', 'e.txt'),
            agy_planner(20, '2026-11-23T09:32:00Z', None, (500, 1_000, 10), content='Model not named'),
            system(21, '2026-11-23T09:40:00Z', 'A background task finished.'),
            agy_planner(22, '2026-11-23T09:40:10Z', neon, (2_000, 0, 20), content='Noted'),
        ],
    )
    # subagents: each has a 50,000 drop that is not diagnosed (decision 25)
    for id_, created in (
        (c_child, '2026-11-23T09:20:00'),
        (c_orphan, '2026-11-23T10:00:00'),
        (c_deep, '2026-11-23T10:30:00'),
    ):
        log(
            id_,
            [
                system(0, f'{created}Z', 'You are a subagent. Count the files.'),
                agy_planner(1, f'{created[:-2]}10Z', flash, (100, 50_000, 10), tools=run),
                agy_result(2, f'{created[:-2]}15Z', 'counted'),
                agy_planner(3, f'{created[:-2]}30Z', flash, (100, 0, 10), content='3 files'),
            ],
        )
    # c_steady: reads that only grow, two pairs compared, no drop
    log(
        c_steady,
        [
            agy_input(0, '2026-11-24T09:00:00Z', 'Steady'),
            agy_planner(1, '2026-11-24T09:00:10Z', neon, (1_000, 0, 10), tools=run),
            agy_result(2, '2026-11-24T09:00:15Z', 'x'),
            agy_planner(3, '2026-11-24T09:00:30Z', neon, (500, 1_000, 10), tools=run),
            agy_result(4, '2026-11-24T09:00:35Z', 'y'),
            agy_planner(5, '2026-11-24T09:01:00Z', neon, (500, 1_500, 10), content='Steady done'),
        ],
    )
    # c_single: one call, nothing to compare it with
    log(
        c_single,
        [
            agy_input(0, '2026-11-24T10:00:00Z', 'Once'),
            agy_planner(1, '2026-11-24T10:00:10Z', neon, (800, 0, 10), content='Once done'),
        ],
    )
    # c_nocall: a response without usage only
    log(
        c_nocall,
        [
            agy_input(0, '2026-11-24T11:00:00Z', 'Nothing'),
            agy_planner(1, '2026-11-24T11:00:10Z', neon, None, content='No usage'),
        ],
    )
    print(f'wrote {AGY_CACHE_OUT}')


# ---------------------------------------------------------------------------------------------
# Live sessions (`live/`): what `core::live` reads of a running session. Transcript tails with
# `api-request` records (their `cacheControl` decides the TTL) and the pid files under
# `~/.claude/sessions`. Shapes follow Claude Code 2.1.332. Ids are explicit (no `uid()`), so
# adding this never changes the other fixtures.

LIVE_OUT = Path(__file__).parent / 'live'
LIVE_SID = 'aaaaaaaa-0000-4000-8000-00000000000a'
LIVE_T0 = '2026-12-01T10:00:00.000Z'


def live_cache_control(ttl):
    """`ttl` '1h': 1-hour markers (the system prompt and the last message); None: 5-minute ones,
    which Claude Code writes without any `ttl`."""
    mark = {'type': 'ephemeral', 'ttl': '1h'} if ttl else {'type': 'ephemeral'}
    return [
        {'path': ['system', 1], 'value': dict(mark, scope='global') if ttl else dict(mark)},
        {'path': ['system', 2], 'value': dict(mark)},
        {'path': ['messages', 1, 'content'], 'value': dict(mark)},
    ]


def live_request(rid, ts, ttl='1h', source='repl_main_thread', cache_control=True):
    d = {
        'type': 'api-request',
        'sessionId': LIVE_SID,
        'id': rid,
        'timestamp': ts,
        'version': '2.1.332',
        'querySource': source,
        'shapeHash': 'shape',
        'params': {'model': 'claude-opus-5-5', 'betas': ['claude-code-20250219']},
        'keep': 0,
        'tail': ['hash'],
    }
    if cache_control is True:
        d['cacheControl'] = live_cache_control(ttl)
    elif cache_control is not False:
        d['cacheControl'] = cache_control  # a deliberately odd value
    d['requestDigest'] = 'digest'
    return d


def live_reply(uuid, ts, rid, context=152000, model='claude-opus-5-5', sidechain=False, ref=True, usage=True):
    """An assistant record answering request `rid`; its prompt is `context` tokens."""
    d = {
        'parentUuid': None,
        'isSidechain': sidechain,
        'sessionId': LIVE_SID,
        'uuid': uuid,
        'timestamp': ts,
        'type': 'assistant',
        'message': {
            'id': f'msg_{uuid}',
            'role': 'assistant',
            'model': model,
            'content': [{'type': 'text', 'text': 'ok'}],
            'stop_reason': 'end_turn',
        },
    }
    if ref:
        d['requestRef'] = rid
    if usage:
        d['message']['usage'] = api_usage(inp=1000, out=20, w1h=1000, read=context - 2000)
    return d


def live_prompt(uuid, ts, text='go on'):
    return {'type': 'user', 'uuid': uuid, 'parentUuid': None, 'sessionId': LIVE_SID, 'timestamp': ts,
            'isSidechain': False, 'message': {'role': 'user', 'content': text}}


def live_compact(uuid, ts):
    return {'type': 'system', 'subtype': 'compact_boundary', 'uuid': uuid, 'parentUuid': None,
            'sessionId': LIVE_SID, 'timestamp': ts, 'isSidechain': False, 'content': 'Conversation compacted'}


LIVE_T1 = '2026-12-01T10:30:00.000Z'
LIVE_T2 = '2026-12-01T11:00:00.000Z'


def live_transcripts():
    """name → records. The last valid main-thread request decides, and the comments below say
    what each file stands for."""
    one = lambda t, ttl='1h', n='a': [  # a prompt, a request, its answer
        live_prompt(f'p-{n}', t),
        live_request(f'r-{n}', t, ttl),
        live_reply(f'u-{n}', t.replace('.000Z', '.500Z'), f'r-{n}'),
    ]
    return {
        # the plain case: one request with 1-hour markers, 152k tokens of context
        'one_hour': one(LIVE_T0),
        # a later request replaces the earlier one
        'two_requests': one(LIVE_T0) + one(LIVE_T1, '1h', 'b'),
        # 5-minute markers carry no ttl at all
        'five_minutes': one(LIVE_T0, None),
        # 1 hour, then a request that only writes `ephemeral` (Claude Code dropped to 5 minutes)
        'ttl_drop': one(LIVE_T0) + one(LIVE_T1, None, 'b'),
        # a request without `cacheControl` keeps the TTL of the one before
        'ttl_omitted': one(LIVE_T0) + [
            live_prompt('p-b', LIVE_T1), live_request('r-b', LIVE_T1, cache_control=False),
            live_reply('u-b', '2026-12-01T10:30:00.500Z', 'r-b', context=160000)],
        # an empty and an odd `cacheControl` count as missing too
        'ttl_empty': one(LIVE_T0) + [
            live_prompt('p-b', LIVE_T1), live_request('r-b', LIVE_T1, cache_control=[]),
            live_reply('u-b', '2026-12-01T10:30:00.500Z', 'r-b')],
        'ttl_odd': one(LIVE_T0) + [
            live_prompt('p-b', LIVE_T1), live_request('r-b', LIVE_T1, cache_control='bad'),
            live_reply('u-b', '2026-12-01T10:30:00.500Z', 'r-b')],
        # the second request never got an answer: the first still stands
        'no_response': one(LIVE_T0) + [live_prompt('p-b', LIVE_T1), live_request('r-b', LIVE_T1)],
        # only an SDK-sourced request, with an answer
        'sdk_only': [live_request('r-s', LIVE_T0, source='sdk'), live_reply('u-s', LIVE_T0, 'r-s')],
        # an SDK request between the main request and its answer does not replace it
        'sdk_between': [live_request('r-a', LIVE_T0), live_request('r-s', LIVE_T0, source='sdk'),
                        live_reply('u-a', '2026-12-01T10:00:00.500Z', 'r-a')],
        # a subagent's answer (sidechain) never commits the main request
        'sidechain_reply': one(LIVE_T0) + [live_prompt('p-b', LIVE_T1), live_request('r-b', LIVE_T1),
                                         live_reply('u-b', LIVE_T1, 'r-b', sidechain=True)],
        # a synthetic answer (an error Claude Code made up) and an answer without usage
        'synthetic_reply': [live_request('r-a', LIVE_T0), live_reply('u-a', LIVE_T0, 'r-a', model='<synthetic>')],
        'no_usage': [live_request('r-a', LIVE_T0), live_reply('u-a', LIVE_T0, 'r-a', usage=False)],
        # an answer to some other request
        'other_ref': [live_request('r-a', LIVE_T0), live_reply('u-a', LIVE_T0, 'r-other')],
        # an answer without `requestRef` belongs to the pending request
        'no_ref': [live_request('r-a', LIVE_T0), live_reply('u-a', LIVE_T0, 'r-a', ref=False)],
        # compaction: nothing is warm until the next main-thread answer
        'compact_last': one(LIVE_T0) + [live_compact('c-1', LIVE_T1)],
        'compact_then_call': one(LIVE_T0) + [live_compact('c-1', LIVE_T1)] + one(LIVE_T2, '1h', 'b'),
    }


def live_pid_file(pid, **fields):
    d = {
        'pid': pid, 'sessionId': f'aaaaaaaa-0000-4000-8000-{pid:012d}', 'cwd': '/Users/me/Code/alpha',
        'startedAt': 1795576207534, 'version': '2.1.332', 'kind': 'interactive', 'entrypoint': 'cli',
        'name': f'session-{pid}', 'status': 'idle', 'updatedAt': 1795576540038, 'statusUpdatedAt': 1795576540038,
    }
    for key, value in fields.items():
        if value is None:
            d.pop(key, None)
        else:
            d[key] = value
    return d


def live_pid_files():
    """file name → content (a dict, or raw text for a file that is not JSON)."""
    return {
        '1001.json': live_pid_file(1001),
        '1002.json': live_pid_file(1002, entrypoint='sdk-ts'),
        '1003.json': live_pid_file(1003, kind=None, entrypoint=None, status='shell'),
        '1004.json': live_pid_file(1004, kind='daemon'),
        '1005.json': live_pid_file(1005, status='waiting'),
        '1006.json': live_pid_file(1006, status='busy'),
        '1007.json': live_pid_file(1007, status=None),
        '1008.json': live_pid_file(1008, sessionId=None),
        '1009.json': live_pid_file(1009, status='sleeping'),
        '1010.json': live_pid_file(1010, cwd=None),
        'broken.json': '{"pid": 1011, "sessionId":',
        '1001.abcdef.key': 'not a pid file',
    }


def live_main():
    for name, records in live_transcripts().items():
        write_jsonl(LIVE_OUT / f'{name}.jsonl', records)
    shutil.rmtree(LIVE_OUT / 'sessions', ignore_errors=True)
    for name, content in live_pid_files().items():
        path = LIVE_OUT / 'sessions' / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content if isinstance(content, str) else dumps(content) + '\n', encoding='utf-8')
    print(f'wrote {LIVE_OUT}')


def keep_empty_dirs(root: Path):
    """Put a `.gitkeep` in every empty directory under `root`: git carries no empty directory, and
    a fresh checkout (the release CI) would lack one a test needs (`agy/brain/<id>` of a
    conversation without a log, an empty `annotations/`). A directory with its own `.gitignore`
    (a tool's cache) is skipped. `agy_sessions.rs::the_fixtures_have_no_empty_directory_…`."""
    if (root / '.gitignore').exists():
        return
    children = list(root.iterdir())
    if not children:
        (root / '.gitkeep').write_bytes(b'')
    for child in children:
        if child.is_dir() and not child.is_symlink():
            keep_empty_dirs(child)


if __name__ == '__main__':
    main()
    codex_main()
    codex_history_main()
    codex_usage_main()
    codex_cache_fixture()
    agy_main()
    agy_conv_main()
    agy_usage_main()
    agy_pricing_main()
    agy_cache_main()
    live_main()
    write_jsonl(OUT.parent / 'turn_rules.jsonl', turn_rule_rows())
    write_jsonl(OUT.parent / 'reader.jsonl', reader_rows)
    write_jsonl(OUT.parent / 'conversation.jsonl', conversation_rows())
    with (OUT.parent / 'conversation.jsonl').open('a') as fp:
        fp.write('{"type":')
    write_jsonl(OUT.parent / 'iterations.jsonl', iteration_rows())

    write_jsonl(OUT.parent / 'cache_store.jsonl', cache_store_rows())
    keep_empty_dirs(OUT.parent)
