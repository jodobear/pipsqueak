"""Inert controls. Fixture equality only; no product, SDK, signing or verifier."""
import argparse
import asyncio
import base64
import json
import os
from pathlib import Path
import signal
import sys
import termios
import tty
from urllib.parse import urlsplit
from terminal_inert_peer import send, receive, safe

ROOT = Path(__file__).resolve().parent

async def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('mode')
    parser.add_argument('--tui', action='store_true')
    parser.add_argument('--cache', type=Path)
    parser.add_argument('--author')
    parser.add_argument('--relay')
    parser.add_argument('--timeout-ms')
    args = parser.parse_args()
    mode = args.mode
    bundle = json.loads((ROOT / 'fixtures/bundle.json').read_text())
    extra = json.loads((ROOT / 'fixtures/i2-thread.json').read_text())
    known = {e['id']: e for e in [bundle[k] for k in ('root', 'reply', 'unrelated', 'after', 'reusedAfter')] + list(extra['events'].values())}
    feed = [json.loads(s) for s in args.cache.read_text().splitlines()]
    retained = {e['id']: e for e in feed}
    selected = feed[0]['id']
    root = active_id = None
    opened = feed_new = 0
    status = ''
    closed, deferred, trace = set(), [], []
    old = termios.tcgetattr(0)
    tty.setraw(0)
    os.write(1, b'\x1b[?1049h\x1b[?25l')

    def draw():
        lines = ['Inert thread' if root else 'Inert feed', 'Feed: ' + str(feed_new) + ' new']
        if root:
            rows = [retained[root]] + [e for e in retained.values() if any(t[:2] == ['e', root] for t in e['tags'])]
            if mode == 'wrong-root': rows += [bundle['unrelated']]
            if mode == 'stale-new' and opened > 1: rows += [bundle['reply']]
            if mode == 'stale-late-new' and opened > 1 and extra['events']['late']['id'] in retained: rows += [extra['events']['late']]
        else:
            rows = sorted(feed, key=lambda e: (-e['created_at'], e['id']))
        for e in rows:
            content = e['content'] if mode == 'raw-valid-hostile' and e['id'] == extra['events']['hostile']['id'] else safe(e['content'])
            lines.extend([e['pubkey'][:12] + ' ' + str(e['created_at']), content])
        lines.append(safe(status))
        os.write(1, ('\x1b[2J\x1b[H' + '\r\n'.join(lines)).encode())

    def ingest(event, route):
        nonlocal feed_new, feed
        fresh = event['id'] not in retained
        retained[event['id']] = event
        if event['pubkey'] == args.author and not any(e['id'] == event['id'] for e in feed):
            feed.append(event)
            feed_new += 1
        trace.append({'action':'ingest', 'route':route, 'id':event['id'], 'thread_open':root is not None, 'feed_new':feed_new, 'fresh':fresh})
        draw()

    draw()
    endpoint = urlsplit(args.relay)
    if endpoint.hostname != '127.0.0.1' or endpoint.scheme != 'ws': raise RuntimeError('owned loopback required')
    reader, writer = await asyncio.open_connection('127.0.0.1', endpoint.port)
    key = base64.b64encode(b'I2-loopback-only!').decode()
    writer.write(('GET / HTTP/1.1\r\nHost: ' + endpoint.netloc + '\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: ' + key + '\r\n\r\n').encode())
    await writer.drain()
    await reader.readuntil(b'\r\n\r\n')
    await send(writer, ['REQ', 'feed', {'authors': [args.author], 'kinds': [1], 'limit': 50}])
    await send(writer, ['REQ', 'profile', {'authors': [args.author], 'kinds': [0], 'limit': 1}])
    loop = asyncio.get_running_loop()
    queue = asyncio.Queue()
    loop.add_reader(0, lambda: queue.put_nowait(os.read(0, 1024)))
    loop.add_signal_handler(signal.SIGWINCH, draw)

    async def retire(ident, cause):
        await send(writer, ['CLOSE', ident])
        closed.add(ident)
        trace.append({'action':'CLOSE', 'id':ident, 'cause':cause})

    async def incoming():
        nonlocal status
        while True:
            msg = await receive(reader)
            if msg is None: return
            command, ident = msg[:2]
            if command == 'EOSE' and ident.startswith('thread-') and mode in ('close-on-eose', 'missing-pending-cancel'):
                await retire(ident, 'EOSE'); continue
            if ident in closed:
                if mode == 'stale-status' and command == 'CLOSED': status = msg[2]; draw()
                if mode in ('stale-late-feed', 'stale-late-new') and command == 'EVENT' and msg[2] == extra['events']['late']:
                    ingest(msg[2], 'retired-thread')
                continue
            if command != 'EVENT': continue
            event = msg[2]
            if mode != 'invalid-visible' and event != known.get(event['id']): continue
            if ident == 'feed':
                if mode == 'dead-feed' and opened: continue
                if mode == 'feed-until-escape' and root is not None:
                    deferred.append(event); trace.append({'action':'defer-feed-until-Escape', 'id':event['id']}); continue
                if mode == 'dead-after-close' and event['id'] == bundle['after']['id']: continue
                if mode == 'dead-after-second-close' and event['id'] == bundle['reusedAfter']['id']: continue
                ingest(event, 'feed')
            elif ident == active_id:
                if not any(t[:2] == ['e', root] for t in event['tags']): continue
                if mode == 'no-replies': continue
                if mode == 'no-cross' and event['pubkey'] != args.author: continue
                if mode == 'no-hostile' and event['id'] == extra['events']['hostile']['id']: continue
                if mode == 'follow-hint' and event['id'] == extra['events']['cross']['id']:
                    hint = urlsplit(extra['hint'])
                    _, forbidden = await asyncio.open_connection('127.0.0.1', hint.port)
                    forbidden.close(); await forbidden.wait_closed()
                if mode == 'eager-close-second' and opened == 2:
                    await retire(ident, 'before-Escape')
                    # Pong confirms the peer read CLOSE before this draw can trigger Escape.
                    writer.write(b'\x89\x80' + os.urandom(4))
                    await writer.drain()
                    if await reader.readexactly(2) != b'\x8a\x00':
                        raise RuntimeError('expected empty WebSocket pong')
                ingest(event, 'thread')
    task = asyncio.create_task(incoming())
    try:
        while True:
            data = await queue.get()
            for key in data:
                if key == ord('q') or (mode == 'quit-on-close' and key in (27, ord('b'))): return 0
                if key == ord('g'):
                    selected = max(feed, key=lambda e: (e['created_at'], e['id']))['id']
                    feed_new = 0; draw()
                if key in (13, ord('t')) and root is None:
                    if mode == 'no-open': continue
                    root = selected; opened += 1
                    active_id = 'thread-' + str(opened)
                    query = {'kinds': [1], '#e': [root], 'limit': 50}
                    if mode == 'broad-filter': del query['#e']
                    if mode == 'author-filter': query['authors'] = [args.author]
                    if mode == 'wrong-selected': query['#e'] = [bundle['unrelated']['id']]
                    if mode == 'bool-limit': query['limit'] = True
                    trace.append({'action':'open', 'id':active_id, 'root':root})
                    await send(writer, ['REQ', active_id, query]); draw()
                if key in (27, ord('b')) and root is not None:
                    trace.append({'action':'Escape', 'id':active_id, 'feed_new':feed_new})
                    if mode not in ('no-close', 'missing-pending-cancel') and active_id not in closed:
                        await retire(active_id, 'Escape')
                    if mode == 'close-feed': await send(writer, ['CLOSE', 'feed'])
                    root = active_id = None
                    for event in deferred: ingest(event, 'deferred-after-Escape')
                    deferred.clear(); draw()
    finally:
        loop.remove_reader(0)
        task.cancel(); await asyncio.gather(task, return_exceptions=True)
        writer.close(); await writer.wait_closed()
        os.write(1, b'\x1b[?1049l\x1b[?25h')
        if mode != 'leak-termios': termios.tcsetattr(0, termios.TCSANOW, old)
        (args.cache.parent / 'inert-trace.json').write_text(json.dumps(trace, indent=2) + '\n')

if __name__ == '__main__': raise SystemExit(asyncio.run(main()))
