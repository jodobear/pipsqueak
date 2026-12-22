#!/usr/bin/env python3
"""Actual PTY history/live/thread/reconnect workflow on explicitly granted peers."""
import asyncio
import json
import hashlib
from pathlib import Path
import struct
import time
import sys
import copy
from history_checks import close_peers, controls, postdrain
import thread_acceptance as ta
from terminal_vt import require
from layout_oracle import THREAD_HELP, warning_ready, status_ready

original_role = ta.request_role

def role(message, bundle):
    require(type(message) is list and len(message) == 3 and message[0] == 'REQ', 'one filter per history REQ')
    query = message[2]
    require(type(query) is dict, 'history filter must be object')
    if 'since' in query:
        root = bundle['root']
        require(all(type(query.get(key)) is int for key in ('limit', 'since', 'until'))
                and type(query.get('kinds')) is list
                and len(query['kinds']) == 1 and type(query['kinds'][0]) is int, 'history integer types changed')
        require(set(query) == {'authors', 'kinds', 'limit', 'since', 'until'}, 'history selector broadened')
        require(query['authors'] == [bundle['author']] and query['kinds'] == [1] and query['limit'] == 1, 'history scope changed')
        require(root['created_at'] - 5 <= query['since'] <= query['until'] <= root['created_at'] + 5, 'history bounds changed')
        return 'history'
    return original_role(message, bundle)


def role_controls():
    bundle = ta.load_bundle()
    t = bundle['root']['created_at']
    query = dict(authors=[bundle['author']], kinds=[1], limit=1, since=t-5, until=t+5)
    valid = ['REQ', 'history-control', query]
    require(role(valid, bundle) == 'history', 'valid history rejected')
    mutations = []
    changed = copy.deepcopy(valid)
    changed.append({})
    mutations.append(changed)
    for field in ('kinds', 'limit', 'since', 'until'):
        for scalar in (True, '1', float(query[field][0] if field == 'kinds' else query[field])):
            changed = copy.deepcopy(valid)
            changed[2][field] = [scalar] if field == 'kinds' else scalar
            mutations.append(changed)
    for field, value in [('authors', ['0' * 64]), ('kinds', [0]), ('limit', 2),
                         ('since', t-6), ('until', t+6), ('since', t+6), ('extra', 1)]:
        changed = copy.deepcopy(valid)
        changed[2][field] = value
        mutations.append(changed)
    for changed in mutations:
        try: role(changed, bundle)
        except ta.Failure: pass
        else: require(False, 'history classifier accepted altered scope/type')


async def retired(peer, budget=2):
    async with asyncio.timeout(budget):
        while peer.active:
            await asyncio.sleep(.005)


async def retirement_controls():
    class Peer:
        active = set()
    peer = Peer()
    await retired(peer, .01)
    peer.active = {object()}
    try:
        await retired(peer, .01)
    except TimeoutError:
        return
    require(False, 'retirement checker accepted active sibling')


async def combined(command, out):
    await retirement_controls()
    await controls()
    role_controls()
    out.mkdir(parents=True, exist_ok=False)
    bundle = ta.load_bundle()
    root = bundle['root']
    fixture = Path(__file__).resolve().parent / 'fixtures/x6-profiles.json'
    manifest = json.loads(fixture.with_name('x6-profiles-manifest.json').read_text())
    require(hashlib.sha256(fixture.read_bytes()).hexdigest() == manifest['sha256'], 'profile fixture hash')
    profiles = json.loads(fixture.read_text())
    require(all(event['pubkey'] == bundle['author'] for event in profiles.values()), 'profile author differs')
    cache = out / 'cache.jsonl'
    cache.write_text(json.dumps(root) + '\n')
    sibling = ta.ThreadRelay(bundle)
    await sibling.start()
    sibling.gate.set()
    ta.request_role = role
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
            case.forbidden += ('X6_PROFILE_STALE_MUST_NOT_RENDER', 'X6_PROFILE_INVALID_MUST_NOT_RENDER', 'X6_PROFILE_LATE_MUST_NOT_RENDER')
            await case.ready([root['content']])
            row, _ = case.tty.screen.token(root['content'])
            metadata = case.tty.screen.row_text(case.tty.screen.grid[row-1])
            require(root['pubkey'][:12] in metadata and str(root['created_at']) in metadata, 'cached identity/time missing')
            await case.wait(sibling.ready, 'second source admission before profile')
            await sibling.deliver('profile', 'EVENT', profiles['first'])
            await case.wait(lambda: 'X6_PROFILE_FIRST' in case.tty.screen.text(), 'first signed profile')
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
            await case.wait(lambda: 'history pending' in case.tty.screen.text() and '1 unresolved gaps' in case.tty.screen.text(), 'gap remains visible during repair')
            require(case.tty.screen.text().count('coverage unresolved') == 1, 'duplicate coverage warning')
            await case.relay.deliver('profile', 'EVENT', profiles['newer'])
            await case.wait(lambda: r'X6_PROFILE_NEW\u{1b}[2J' in case.tty.screen.text(), 'verified newer escaped profile')
            await sibling.deliver('profile', 'EVENT', profiles['stale'])
            # Repair is outstanding here. Only now release fresh live sibling data.
            await case.relay.deliver('feed', 'EVENT', bundle['unrelated'])
            await case.wait(lambda: bundle['unrelated']['content'] in case.tty.screen.text(), 'live progress during pending repair')
            require('selected ' + root['id'][:12] in case.tty.screen.text(), 'history/live moved selection')
            await sibling.deliver('profile', 'EOSE')
            await case.wait(lambda: sibling.by_role('profile')[1] in sibling.closes and status_ready(case.tty.screen, 'profile eose'), 'stale profile processed')
            require(r'X6_PROFILE_NEW\u{1b}[2J' in case.tty.screen.text(), 'stale profile replaced current')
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
            await case.wait(lambda: status_ready(case.tty.screen, 'Loading direct replies', THREAD_HELP) and r'X6_PROFILE_NEW\u{1b}[2J' in case.tty.screen.text(), 'readable profile in complete thread frame')
            await case.relay.deliver('profile', 'EVENT', profiles['invalid'])
            await case.relay.deliver('profile', 'EVENT', profiles['unreadable'])
            await case.wait(lambda: 'profile metadata unreadable' in case.tty.screen.text() and status_ready(case.tty.screen, 'Loading direct replies', THREAD_HELP), 'complete unreadable profile frame while thread open')
            require('X6_PROFILE_NEW' not in case.tty.screen.text(), 'unreadable current retained old name')
            old_profile = case.relay.by_role('profile')[1]
            await case.relay.deliver('profile', 'EOSE')
            await case.wait(lambda: old_profile in case.relay.closes, 'finite profile retired')
            case.tty.send(b'j')
            await case.wait(lambda: 'selected ' + bundle['reply']['id'][:12] in case.tty.screen.text(), 'exact reply selection before close')
            case.tty.send(b'b')
            await case.wait(lambda: old_thread in case.relay.closes and 'verified feed' in case.tty.screen.text(), 'thread close preserves feed')
            require(repair not in case.relay.closes, 'thread close canceled repair')
            ws, _ = case.relay.by_role('feed')
            stale = ['EVENT', old_thread, bundle['thread']['events']['late']]
            case.relay.events.append(('out', stale))
            await ws.send(stale)
            # A fresh legitimate frame provides a barrier after the stale callback.
            await case.relay.deliver('feed', 'EVENT', bundle['after'])
            await case.wait(lambda: bundle['after']['content'] in case.tty.screen.text(), 'feed survives stale thread frame')
            old_ws, old_feed = sibling.by_role('feed')
            await old_ws.frame(struct.pack('!H', 1012), opcode=8)
            await case.wait(lambda: sibling.by_role('feed')[1] != old_feed, 'primary source reconnect')
            require(bundle['unicode']['content'] not in case.tty.screen.text(), 'post-reconnect control was already visible')
            retired_profile = ['EVENT', old_profile, profiles['late']]
            case.relay.events.append(('out', retired_profile))
            await case.relay.by_role('feed')[0].send(retired_profile)
            await sibling.deliver('feed', 'EVENT', bundle['unicode'])
            await case.wait(lambda: bundle['unicode']['content'] in case.tty.screen.text(), 'distinct post-reconnect progress')
            await sibling.deliver('feed', 'EOSE')
            await case.wait(lambda: status_ready(case.tty.screen, 'live eose'), 'complete post-reconnect outcome frame')
            require('reconnect used 1/1' in case.tty.screen.text() and '1 unresolved gaps' in case.tty.screen.text(), 'reconnect or history warning clipped')
            visible = sorted([bundle[name] for name in ('root', 'reply', 'unrelated', 'after', 'unicode')], key=lambda event: (-event['created_at'], event['id']))
            require(ta.i1.metadata_witness(case.tty.screen, visible) is not None, 'final signed note metadata incomplete')
            rows = [case.tty.screen.token(event['content'])[0] for event in visible]
            require(rows == sorted(rows) and len(set(rows)) == len(rows), 'final visible note order differs')
            (out / 'oracle.json').write_text(json.dumps({'selected_before_close': bundle['reply']['id'], 'selected_after_close': root['id'], 'visible_final_ids': [event['id'] for event in visible], 'profile_ids': {name:event['id'] for name,event in profiles.items()}, 'post_reconnect_id': bundle['unicode']['id'], 'visible_rows': rows}, indent=2) + '\n')
            require('selected ' + root['id'][:12] in case.tty.screen.text(), 'selection lost across reconnect')
            require(sibling.contacts == 2 and case.relay.contacts == 1, 'unexpected source contact')
            for peer in (sibling, case.relay):
                require(list(peer.roles.values()).count('profile') == 1, 'profile demand retried or broadened')
            await case.finish()
            await retired(sibling)
            require(not sibling.active, 'sibling socket survived before forced cleanup')
            (out / 'retirement.json').write_text(json.dumps({'monotonic_ns': time.monotonic_ns(), 'phase': 'before fixture cleanup', 'primary_active': len(sibling.active), 'repair_active': len(case.relay.active)}) + '\n')
        require(not sibling.errors, 'sibling protocol error')
    finally:
        ta.request_role = original_role
        await close_peers([(sibling, out / 'sibling.json')], sys.exception())
    postdrain(out, bundle)


async def read_budget(command, out, count):
    """Every explicit source admits replies while all other read roles stay pending."""
    out.mkdir(parents=True, exist_ok=False)
    bundle = ta.load_bundle()
    root = bundle['root']
    cache = out / 'cache.jsonl'
    cache.write_text(json.dumps(root) + '\n')
    siblings = []
    previous_role = ta.request_role
    ta.request_role = role
    try:
        options = []
        for _ in range(count - 1):
            peer = ta.ThreadRelay(bundle)
            siblings.append(peer)
            await peer.start()
            peer.gate.set()
            options += ['--relay', peer.url]
        options += ['--history-since', str(root['created_at'] - 5),
                    '--history-until', str(root['created_at'] + 5),
                    '--history-page-size', '1', '--history-requests', '4',
                    '--history-deadline-ms', '15000']
        async with ta.ThreadCase(command + options, out / 'pty', cache, bundle) as case:
            peers = [*siblings, case.relay]
            await case.ready([root['content']])
            await case.wait(lambda: all(peer.ready() for peer in peers), 'all feed and profile requests')
            await case.wait(lambda: siblings[0].by_role('history'), 'pending history page')
            def pending():
                for peer in peers:
                    for kind in ('feed', 'profile'):
                        require(peer.by_role(kind)[1] not in peer.closes, kind + ' retired early')
                histories = [(peer, msg[1]) for peer in peers for _, msg in peer.requests
                             if peer.roles[msg[1]] == 'history']
                require(len(histories) == 1, 'expected one serial history request')
                require(histories[0][1] not in histories[0][0].closes, 'history retired early')
            pending()
            case.tty.send(b'\r')
            await case.wait(lambda: all(peer.by_role(root['id']) for peer in peers),
                            'root reply request on every source')
            pending()
            for peer in peers:
                requests = [msg for _, msg in peer.requests if peer.roles[msg[1]] == root['id']]
                require(len(requests) == 1 and len(requests[0]) == 3,
                        'expected one exact root request per source')
                require(requests[0][2] == {'kinds': [1], '#e': [root['id']], 'limit': 50},
                        'root reply selector changed')
            await peers[-1].deliver(root['id'], 'EVENT', bundle['reply'])
            await case.wait(lambda: bundle['reply']['content'] in case.tty.screen.text(), 'reply under full demand')
            case.tty.send(b'b')
            await case.wait(lambda: all(peer.by_role(root['id'])[1] in peer.closes for peer in peers)
                            and 'verified feed' in case.tty.screen.text(), 'all thread demands closed')
            pending()
            await siblings[0].deliver('feed', 'EVENT', bundle['unrelated'])
            await case.wait(lambda: bundle['unrelated']['content'] in case.tty.screen.text(),
                            'sibling feed progresses with history pending after thread close')
            pending()
            await case.finish()
            for peer in peers:
                await retired(peer)
                require(not peer.errors and peer.contacts == 1, 'source error or unexpected reconnect')
            require(case.sentinel.contacts == 0, 'unauthorized hint contact')
            (out / 'result.json').write_text(json.dumps({'peers': count, 'reply_requests': count,
                'history_requests': 1, 'active_before_cleanup': [len(peer.active) for peer in peers]}) + '\n')
    finally:
        ta.request_role = previous_role
        await close_peers([(peer, out / ('source-' + str(index) + '.json'))
                           for index, peer in enumerate(siblings)], sys.exception())


async def run(command, out):
    await combined(command, out)
    for count in (6, 8):
        await read_budget(command, out / ('read-budget-' + str(count)), count)
