#!/usr/bin/env python3
"""Actual PTY history/live/thread/reconnect workflow on explicitly granted peers."""
import asyncio
import json
import struct
import thread_acceptance as ta
from terminal_vt import require
from layout_oracle import warning_ready

original_role = ta.request_role

def role(message, bundle):
    query = message[2]
    if 'since' in query:
        root = bundle['root']
        require(set(query) == {'authors', 'kinds', 'limit', 'since', 'until'}, 'history selector broadened')
        require(query['authors'] == [bundle['author']] and query['kinds'] == [1] and query['limit'] == 1, 'history scope changed')
        require(root['created_at'] - 5 <= query['since'] <= query['until'] <= root['created_at'] + 5, 'history bounds changed')
        return 'history'
    return original_role(message, bundle)


async def run(command, out):
    ta.request_role = role
    out.mkdir(parents=True, exist_ok=False)
    bundle = ta.load_bundle()
    root = bundle['root']
    cache = out / 'cache.jsonl'
    cache.write_text(json.dumps(root) + '\n')
    sibling = ta.ThreadRelay(bundle)
    await sibling.start()
    sibling.gate.set()
    try:
        options = ['--relay', sibling.url, '--reconnect-attempts', '1', '--history-since', str(root['created_at'] - 5), '--history-until', str(root['created_at'] + 5), '--history-page-size', '1', '--history-requests', '4', '--history-deadline-ms', '15000']
        # Case supplies its relay last, so the explicitly supplied sibling is primary.
        case = ta.ThreadCase(command + options, out / 'pty', cache, bundle)
        start = case.relay.start
        async def start_repair():
            await start()
            # Listener is now owned, before inherited Case builds CLI arguments.
            case.command += ['--repair-relay', case.relay.url]
        case.relay.start = start_repair
        async with case:
            await case.ready([root['content']])
            await case.wait(sibling.ready, 'second source admission')
            await case.wait(lambda: sibling.by_role('history'), 'primary history request')
            first_history = sibling.by_role('history')[1]
            await sibling.deliver('history', 'EVENT', root)
            await sibling.deliver('history', 'EOSE')
            await case.wait(lambda: sibling.by_role('history')[1] != first_history, 'inclusive overlap page')
            await sibling.deliver('history', 'EVENT', root)
            await sibling.deliver('history', 'EOSE')
            await case.wait(lambda: case.relay.by_role('history'), 'repair request')
            repair = case.relay.by_role('history')[1]
            # Repair is outstanding here. Only now release fresh live sibling data.
            await case.relay.deliver('feed', 'EVENT', bundle['unrelated'])
            await case.wait(lambda: bundle['unrelated']['content'] in case.tty.screen.text(), 'live progress during pending repair')
            require('selected ' + root['id'][:12] in case.tty.screen.text(), 'history/live moved selection')
            await case.relay.deliver('profile', 'EOSE')
            await sibling.deliver('profile', 'EOSE')
            await case.wait(lambda: 'coverage unresolved' in case.tty.screen.text(), 'persistent history warning')
            case.tty.resize(8, 13)
            await case.wait(lambda: case.tty.screen.drawn_after_resize and warning_ready(case.tty.screen, '! unresolved'), 'complete narrow history warning')
            require(any(line.startswith('>') for line in case.tty.screen.text().splitlines()), 'narrow selection lost')
            case.tty.resize(28, 120)
            await case.wait(lambda: case.tty.screen.drawn_after_resize and root['content'] in case.tty.screen.text(), 'restored feed size')
            case.tty.send(b'\r')
            await case.wait(lambda: case.relay.by_role(root['id']) and sibling.by_role(root['id']), 'thread demand on both sources')
            old_thread = case.relay.by_role(root['id'])[1]
            await case.relay.deliver(root['id'], 'EVENT', bundle['reply'])
            await case.wait(lambda: bundle['reply']['content'] in case.tty.screen.text(), 'actual reply while repair pending')
            require(repair not in case.relay.closes, 'repair retired with thread open')
            case.tty.send(b'jb')
            await case.wait(lambda: old_thread in case.relay.closes and 'verified feed' in case.tty.screen.text(), 'thread close preserves feed')
            require(repair not in case.relay.closes, 'thread close canceled repair')
            ws, _ = case.relay.by_role('feed')
            await ws.send(['EVENT', old_thread, bundle['thread']['events']['late']])
            # A fresh legitimate frame provides a barrier after the stale callback.
            await case.relay.deliver('feed', 'EVENT', bundle['after'])
            await case.wait(lambda: bundle['after']['content'] in case.tty.screen.text(), 'feed survives stale thread frame')
            old_ws, old_feed = sibling.by_role('feed')
            await old_ws.frame(struct.pack('!H', 1012), opcode=8)
            await case.wait(lambda: sibling.by_role('feed')[1] != old_feed, 'primary source reconnect')
            await sibling.deliver('feed', 'EVENT', bundle['after'])
            await sibling.deliver('feed', 'EOSE')
            await case.wait(lambda: 'reconnect used 1/1' in case.tty.screen.text(), 'reconnect and history remain visible')
            require('selected ' + root['id'][:12] in case.tty.screen.text(), 'selection lost across reconnect')
            require(sibling.contacts == 2 and case.relay.contacts == 1, 'unexpected source contact')
            await case.finish()
        require(not sibling.errors, 'sibling protocol error')
    finally:
        ta.request_role = original_role
        await sibling.close()
        (out / 'sibling.json').write_text(json.dumps({'events': sibling.events, 'contacts': sibling.contacts, 'errors': sibling.errors, 'active': len(sibling.active), 'tasks': len(sibling.tasks)}, indent=2) + '\n')

