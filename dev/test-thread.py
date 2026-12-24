"""Synthetic PTY oracle tests. Negative controls must fail for expected boundary."""
import asyncio
import copy
import errno
import json
import os
import socket
from pathlib import Path
import sys
import tempfile
import unittest
from thread_acceptance import run, request_role, i1
from terminal_vt import Cell, Failure, Screen, require
from terminal_inert_peer import safe
from types import SimpleNamespace
from unittest.mock import patch
import thread_acceptance as acceptance
import time
ROOT = Path(__file__).resolve().parent
RESULTS = []
OFFLINE_RESULTS = []
NEGATIVE_MODES = {
    'no-open': 'selected root thread request',
    'wrong-selected': 'selected root thread request',
    'broad-filter': 'relay validation',
    'author-filter': 'relay validation',
    'bool-limit': 'relay validation',
    'no-replies': 'verified thread replies',
    'wrong-root': 'stale/untrusted',
    'invalid-visible': 'stale/untrusted',
    'no-close': 'thread demand CLOSE',
    'close-feed': 'primary demand',
    'quit-on-close': 'unexpected process exit',
    'dead-feed': 'feed advances while first thread open',
    'dead-after-close': 'original feed post-close progress',
    'dead-after-second-close': 'feed progress after second close',
    'stale-status': 'stale/untrusted',
    'stale-new': 'stale/untrusted',
    'leak-termios': 'termios not restored',
    'feed-until-escape': 'feed advances while first thread open',
    'eager-close-second': 'second thread CLOSE already received before Escape',
    'missing-pending-cancel': 'second thread CLOSE',
    'no-cross': 'verified thread replies',
    'no-hostile': 'verified thread replies',
    'raw-valid-hostile': 'forbidden ESC/OSC/DCS/APC command',
    'stale-late-feed': 'primary count exceeded authorized arrivals',
    'stale-late-new': 'stale/untrusted',
    'follow-hint': 'unauthorized relay hint contact',
}

class ThreadTests(unittest.IsolatedAsyncioTestCase):
    async def trial(self, mode, **keys):
        with tempfile.TemporaryDirectory(prefix='i2-thread-') as directory:
            out = Path(directory) / 'run'
            row = await run([sys.executable, '-B', str(ROOT / 'thread_inert_peer.py'), mode], out, **keys)
            processes = list(out.rglob('process.json'))
            self.assertEqual(len(processes), 1, row)
            for p in processes:
                process = json.loads(p.read_text())
                self.assertTrue(process['reaped'])
                self.assertIsNotNone(process['exit'])  # Completion evidence belongs to I1; never probe released PID.
            trace = json.loads((out / 'inert-trace.json').read_text()) if (out / 'inert-trace.json').exists() else []
        self.assertFalse(out.parent.exists())
        RESULTS.append({'mode': mode, 'alternate_keys': bool(keys), 'result': row, 'reaped': True, 'temp_removed': True, 'trace': trace})
        return row

    async def test_good(self):
        row = await self.trial('good'); self.assertTrue(row['passed'], row)

    async def test_alternate_keys(self):
        row = await self.trial('good', open_key=b't', close_key=b'b'); self.assertTrue(row['passed'], row)

    async def test_finite_first_refresh_pending_second(self):
        row = await self.trial('close-on-eose'); self.assertTrue(row['passed'], row)

    async def test_negative_controls(self):
        modes = NEGATIVE_MODES
        for mode, reason in modes.items():
            with self.subTest(mode=mode):
                row = await self.trial(mode)
                self.assertFalse(row['passed'], row)
                self.assertIn(reason, row.get('reason', ''), row)



class OfflineCase(acceptance.ThreadCase):
    """Logical scheduling model only. No PTY, child, network peer, SDK or real verifier."""
    mode = 'good'

    def __init__(self, command, directory, cache, bundle):
        self.directory, self.bundle = directory, bundle
        self.started = time.monotonic()
        self.root = self.active_id = None
        self.selected = bundle['root']['id']
        self.feed = [bundle['root']]
        self.retained = {self.selected: bundle['root']}
        self.opened = self.feed_new = 0
        self.status = ''
        self.exited = False
        self.pending, self.deferred, self.trace = [], [], []
        self.roles = {}
        self.extra = bundle['thread']['events']
        self.known = {e['id']: e for e in [bundle[k] for k in ('root','reply','unrelated','after','reusedAfter')] + list(self.extra.values())}
        self.relay = SimpleNamespace(requests=[], closes=[], errors=[], active=set(), contacts=1, events=[])
        self.relay.by_role, self.relay.deliver = self.by_role, self.deliver
        self.sentinel = SimpleNamespace(contacts=0)
        self.forbidden = (acceptance.INVALID, acceptance.STALE, self.extra['late']['content'])
        self.tty = SimpleNamespace(raw=bytearray(), exit_status=None, poll_exit=self.poll_exit, screen=Screen(28, 120))
        self.tty.send, self.tty.pump, self.tty.resize = self.key, self.pump, self.resize

    def poll_exit(self):
        self.tty.exit_status = 0 if self.exited else None
        return self.tty.exit_status

    async def __aenter__(self):
        self.directory.mkdir(parents=True)
        self.draw()
        return self

    async def __aexit__(self, *_): pass

    async def ready(self, _):
        for role, kind, limit in [('feed',1,50), ('profile',0,1)]:
            self.request(role, {'authors':[self.bundle['author']], 'kinds':[kind], 'limit':limit})

    def request(self, ident, query):
        msg = ['REQ', ident, query]
        try: role = acceptance.request_role(msg, self.bundle)
        except Failure as error:
            self.relay.errors.append(str(error)); return
        self.roles[ident] = role
        self.relay.requests.append((None, msg))
        self.relay.events.append(('in', msg))

    def by_role(self, role):
        values = [(None, ident) for ident, value in self.roles.items() if value == role]
        return values[-1] if values else None

    async def deliver(self, role, command, *args):
        _, ident = self.by_role(role)
        self.pending.append((ident, command, args))
        self.relay.events.append(('out', [command, ident, *args]))

    def retire(self, ident, cause):
        self.relay.closes.append(ident)
        self.relay.events.append(('in', ['CLOSE', ident]))
        self.trace.append({'action':'CLOSE', 'cause':cause, 'id':ident})

    def ingest(self, event, route):
        self.retained[event['id']] = event
        if event['pubkey'] == self.bundle['author'] and not any(e['id'] == event['id'] for e in self.feed):
            self.feed.append(event); self.feed_new += 1
        self.trace.append({'action':'ingest', 'route':route, 'thread_open':self.root is not None, 'id':event['id']})
        self.draw()

    def draw(self):
        lines = ['Inert model thread' if self.root else 'Inert model feed', 'Feed: ' + str(self.feed_new) + ' new']
        if self.root:
            rows = [self.retained[self.root]] + [e for e in self.retained.values() if any(t[:2] == ['e', self.root] for t in e['tags'])]
            if self.mode == 'wrong-root': rows += [self.bundle['unrelated']]
            if self.mode == 'stale-new' and self.opened > 1: rows += [self.bundle['reply']]
            if self.mode == 'stale-late-new' and self.opened > 1 and self.extra['late']['id'] in self.retained: rows += [self.extra['late']]
        else: rows = sorted(self.feed, key=lambda e: (-e['created_at'], e['id']))
        for e in rows:
            content = e['content'] if self.mode == 'raw-valid-hostile' and e == self.extra['hostile'] else safe(e['content'])
            lines += [e['pubkey'][:12] + ' ' + str(e['created_at']), content]
        lines.append(safe(self.status))
        raw = ('\x1b[2J\x1b[H' + '\r\n'.join(lines)).encode()
        self.tty.raw.extend(raw)
        self.tty.screen.feed(raw)

    def resize(self, rows, cols):
        self.tty.screen.resize(rows, cols); self.draw()

    def pump(self, *_):
        while self.pending:
            ident, command, args = self.pending.pop(0)
            if command == 'EOSE' and ident.startswith('thread-') and self.mode in ('close-on-eose','missing-pending-cancel'):
                self.retire(ident, 'EOSE'); continue
            if ident in self.relay.closes:
                if self.mode == 'stale-status' and command == 'CLOSED': self.status = args[0]; self.draw()
                if self.mode in ('stale-late-feed','stale-late-new') and command == 'EVENT' and args[0] == self.extra['late']:
                    self.ingest(args[0], 'retired-thread')
                continue
            if command != 'EVENT': continue
            event = args[0]
            if self.mode != 'invalid-visible' and event != self.known.get(event['id']): continue
            if ident == 'feed':
                if self.mode == 'dead-feed' and self.opened: continue
                if self.mode == 'feed-until-escape' and self.root is not None:
                    self.deferred.append(event); self.trace.append({'action':'defer-until-Escape'}); continue
                if self.mode == 'dead-after-close' and event == self.bundle['after']: continue
                if self.mode == 'dead-after-second-close' and event == self.bundle['reusedAfter']: continue
                self.ingest(event, 'feed')
            elif ident == self.active_id:
                if not any(t[:2] == ['e', self.root] for t in event['tags']): continue
                if self.mode == 'no-replies': continue
                if self.mode == 'no-cross' and event['pubkey'] != self.bundle['author']: continue
                if self.mode == 'no-hostile' and event == self.extra['hostile']: continue
                if self.mode == 'follow-hint' and event == self.extra['cross']: self.sentinel.contacts += 1
                self.ingest(event, 'thread')
                if self.mode == 'eager-close-second' and self.opened == 2: self.retire(ident, 'before-Escape')

    def key(self, data):
        if data == b'g':
            self.selected = max(self.feed, key=lambda e: (e['created_at'], e['id']))['id']
            self.feed_new = 0; self.draw()
        elif data in (b'\r',b't') and self.root is None:
            if self.mode == 'no-open': return
            self.root = self.selected; self.opened += 1
            self.active_id = 'thread-' + str(self.opened)
            query = {'#e':[self.root], 'kinds':[1], 'limit':50}
            if self.mode == 'broad-filter': del query['#e']
            if self.mode == 'author-filter': query['authors'] = [self.bundle['author']]
            if self.mode == 'bool-limit': query['limit'] = True
            if self.mode == 'wrong-selected': query['#e'] = [self.bundle['unrelated']['id']]
            self.request(self.active_id, query); self.draw()
        elif data in (b'\x1b',b'b') and self.root is not None:
            self.trace.append({'action':'Escape', 'id':self.active_id})
            if self.mode == 'quit-on-close': self.exited = True; return
            if self.mode not in ('no-close','missing-pending-cancel') and self.active_id not in self.relay.closes:
                self.retire(self.active_id, 'Escape')
            if self.mode == 'close-feed': self.retire('feed', 'Escape')
            self.root = self.active_id = None
            for event in self.deferred: self.ingest(event, 'deferred-after-Escape')
            self.deferred.clear(); self.draw()

    async def wait(self, predicate, label, timeout=3):
        # Real checker predicates and inherited capture/sentinel checks; no wall waits.
        require(not self.exited, label + ': unexpected process exit')
        await super().wait(predicate, label, timeout=0)

    async def finish(self, **_):
        require(self.mode != 'leak-termios', 'termios not restored')
        self.exited = True
        self.poll_exit()


class SixthFeedChecks(unittest.TestCase):
    def test_delayed_feed_redraw_cannot_be_classified_as_legacy(self):
        event = dict(id='a' * 64, pubkey='b' * 64, created_at=1700001001, content='CACHE_NOTE')
        screen = Screen(29, 121)
        def put(row, column, text):
            for char in text:
                screen.grid[row][column] = Cell(char)
                column += 1
        put(0, 0, 'Pipsqueak / direct replies')
        put(3, 22, event['content'])
        self.assertIsNone(acceptance.initial_feed_kind(screen, event))
        self.assertFalse(acceptance.complete_six_feed(screen))
        screen.grid[0] = [Cell() for _ in range(121)]
        put(0, 0, 'Pipsqueak / verified')
        self.assertIsNone(acceptance.initial_feed_kind(screen, event))
        screen.grid[0] = [Cell() for _ in range(121)]
        put(0, 0, 'Pipsqueak / verified feed')
        put(1, 0, '6 notes selected ' + event['id'][:12])
        for row in range(2, 27):
            put(row, 0, {2: 'FEEDS', 4: 'g newest'}.get(row, '').ljust(18) + '│ ')
        put(2, 20, '> by ' + event['pubkey'][:12] + '  ·  unix 1700001001')
        self.assertIsNone(acceptance.initial_feed_kind(screen, event))
        self.assertFalse(acceptance.complete_six_feed(screen))
        put(28, 0, acceptance.FEED_HELP[120])
        self.assertEqual(acceptance.initial_feed_kind(screen, event), 'app')
        self.assertTrue(acceptance.complete_six_feed(screen))
        screen.grid[0] = [Cell() for _ in range(121)]
        put(0, 0, 'Inert thread')
        self.assertIsNone(acceptance.initial_feed_kind(screen, event))
        for label in ('Inert feed', 'Inert model feed'):
            screen.grid[0] = [Cell() for _ in range(121)]
            put(0, 0, label)
            self.assertEqual(acceptance.initial_feed_kind(screen, event), 'legacy')

    def test_sixth_identity_and_own_style_are_required(self):
        screen = Screen(29, 121)
        event = dict(id='a' * 64, pubkey='b' * 64, created_at=1700001001, content='SIXTH_SIGNED_NOTE')
        sibling = dict(content='LIVE_PROGRESS_NOTE')
        def put(row, column, text, style=()):
            for char in text:
                screen.grid[row][column] = Cell(char, style)
                column += 1
        put(0, 0, 'Pipsqueak / verified feed')
        put(1, 0, '6 notes selected ' + event['id'][:12])
        for row in range(2, 27):
            put(row, 0, {2: 'FEEDS', 4: 'g newest'}.get(row, '').ljust(18) + '│ ')
        put(22, 20, '> by ' + event['pubkey'][:12] + '  ·  unix 1700001001', (('7', True),))
        put(23, 22, event['content'])
        put(13, 22, sibling['content'])
        put(28, 0, acceptance.FEED_HELP[120])
        self.assertTrue(acceptance.sixth_feed_visible(screen, event, sibling))
        self.assertFalse(acceptance.sixth_feed_visible(screen, dict(event, id='c' * 64), sibling))
        screen.grid[22][20] = Cell('>')
        self.assertFalse(acceptance.sixth_feed_visible(screen, event, sibling))
        screen.grid[22][20] = Cell('>', (('7', True),))
        self.assertTrue(acceptance.sixth_feed_visible(screen, event, sibling))


class OfflineChecks(unittest.TestCase):
    def trial(self, mode, **keys):
        with tempfile.TemporaryDirectory(prefix='i2-offline-') as directory:
            out = Path(directory) / 'run'
            class Model(OfflineCase): pass
            Model.mode = mode
            with patch.object(acceptance, 'ThreadCase', Model), \
                 patch('subprocess.Popen', side_effect=AssertionError('offline process forbidden')), \
                 patch('pty.openpty', side_effect=AssertionError('offline PTY forbidden')), \
                 patch('asyncio.start_server', side_effect=AssertionError('offline listener forbidden')), \
                 patch('asyncio.open_connection', side_effect=AssertionError('offline connection forbidden')), \
                 patch('os.killpg', side_effect=AssertionError('offline signal forbidden')), \
                 patch('os.kill', side_effect=AssertionError('offline signal forbidden')):
                row = asyncio.run(acceptance.run([], out, **keys))
            OFFLINE_RESULTS.append({'mode':mode, 'result':row, 'kind':'logical model only'})
        self.assertFalse(out.parent.exists())
        return row

    def test_logical_positive_controls(self):
        for mode, keys in [('good',{}), ('good',{'open_key':b't','close_key':b'b'}), ('close-on-eose',{})]:
            with self.subTest(mode=mode, keys=keys):
                row = self.trial(mode, **keys); self.assertTrue(row['passed'],row)

    def test_logical_negative_controls(self):
        for mode, reason in NEGATIVE_MODES.items():
            with self.subTest(mode=mode):
                row = self.trial(mode)
                self.assertFalse(row['passed'],row)
                self.assertIn(reason,row.get('reason',''),row)

    def test_fixture_relationships(self):
        bundle = acceptance.load_bundle()
        events = bundle['thread']['events']
        original = [json.loads(line) for line in (ROOT / 'fixtures/valid.jsonl').read_text().splitlines()]
        self.assertNotIn(events['late']['id'], {event['id'] for event in original})
        self.assertEqual(events['late']['pubkey'], bundle['author'])
        self.assertNotEqual(events['cross']['pubkey'], bundle['author'])
        self.assertEqual(events['cross']['pubkey'], events['hostile']['pubkey'])
        for name in ('cross','hostile','late','second'):
            event = events[name]
            parent = bundle['unrelated'] if name == 'second' else bundle['root']
            self.assertEqual(event['kind'],1)
            self.assertIn(['e',parent['id'],bundle['thread']['hint'],'root'],event['tags'])
            self.assertIn(['e',parent['id'],bundle['thread']['hint'],'reply'],event['tags'])
        self.assertIn('\x1b]52;c;I2_BAD\x07',events['hostile']['content'])
        self.assertIn('\u202e',events['hostile']['content'])
        self.assertEqual(events['duringSecond']['pubkey'],bundle['author'])
        self.assertLess(events['duringSecond']['created_at'],bundle['unrelated']['created_at'])

    def test_visible_count_grammar(self):
        for text, expected in [('Feed: 0 new',0), ('FEED 2 new',2), ('3 new notes in feed',3),
                               ('thread: 2 new',None), ('Feed: 0 new Feed: 1 new',None), ('Feed: -1 new',None)]:
            with self.subTest(text=text): self.assertEqual(acceptance.primary_new(text), expected)
        with self.assertRaises(Failure): acceptance.primary_progress('Feed: 2 new',1)

    def test_typed_thread_filters(self):
        bundle = i1.load_bundle()
        base = ['REQ', 'thread', {'#e': [bundle['root']['id']], 'kinds': [1], 'limit': 50}]
        self.assertEqual(request_role(base, bundle), bundle['root']['id'])
        mutations = [('limit', True), ('limit', 50.0), ('limit', 0), ('limit', 51),
                     ('kinds', [True]), ('kinds', [1.0]), ('#e', []), ('#e', [bundle['root']['id'], bundle['unrelated']['id']])]
        for key, value in mutations:
            msg = copy.deepcopy(base); msg[2][key] = value
            with self.subTest(key=key, value=value), self.assertRaises(Failure): request_role(msg, bundle)



class ThreadResourceChecks(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.case = acceptance.ThreadCase([], root / 'case', None, acceptance.load_bundle())

    async def test_shutdown_during_rejected_request_keeps_writer_wait(self):
        relay = self.case.relay
        closing = asyncio.Event()

        class Transport(asyncio.Transport):
            def get_extra_info(self, name, default=None): return default
            def close(self): closing.set()
            def is_closing(self): return closing.is_set()

        reader = asyncio.StreamReader()
        protocol = asyncio.StreamReaderProtocol(reader, relay.connected)
        relay.gate.set()
        with patch.object(acceptance.WebSocket, 'handshake', side_effect=Failure('invalid request')):
            protocol.connection_made(Transport())
            async with asyncio.timeout(2):
                await closing.wait()
            asyncio.get_running_loop().call_soon(protocol.connection_lost, None)
            await relay.close()
        self.assertEqual(relay.errors, ['invalid request'])
        self.assertFalse(relay.active or relay.tasks or relay.retiring)

    async def test_busy_then_free_before_entry(self):
        owner = await acceptance.HintSentinel(self.case.sentinel.author).start()
        self.addAsyncCleanup(owner.close)
        create = socket.create_server

        acquired = None

        def bind(address):
            nonlocal acquired
            try:
                listener = create(address)
            except OSError as error:
                if error.errno == errno.EADDRINUSE and owner.server.is_serving():
                    self.assertFalse(entry.called)
                    owner.server.close()
                raise
            acquired = time.monotonic()
            return listener

        with patch.object(socket, 'create_server', bind), patch.object(i1.Case, '__aenter__') as entry:
            self.case.directory.mkdir()
            async with self.case:
                entry.assert_awaited_once()
                self.assertGreaterEqual(self.case.started, acquired)
                self.assertFalse(owner.server.is_serving())
                self.assertTrue(self.case.sentinel.server.is_serving())
                self.assertEqual(owner.contacts, 0)

    async def test_persistent_conflict_stops_before_child(self):
        busy = OSError(errno.EADDRINUSE, 'busy')
        with patch.object(socket, 'create_server', side_effect=busy) as bind, patch.object(
                acceptance, 'time') as clock, patch.object(i1, 'Terminal') as launch:
            clock.monotonic.side_effect = [0, 4.999, 5]
            with self.assertRaisesRegex(Failure, '127[.]0[.]0[.]1:43973.*in use'):
                await self.case.__aenter__()
            self.assertEqual(bind.call_count, 2)
            launch.assert_not_called()
            self.assertFalse(self.case.directory.exists())

    async def test_unexpected_error_fails_immediately(self):
        denied = PermissionError(errno.EACCES, 'denied')
        with patch.object(socket, 'create_server', side_effect=denied) as bind:
            with self.assertRaisesRegex(Failure, 'denied') as caught:
                await self.case.__aenter__()
            self.assertIs(caught.exception.__cause__, denied)
            bind.assert_called_once()
            self.assertFalse(self.case.directory.exists())

    async def test_cancellation_during_listener_start_releases_port(self):
        with patch.object(asyncio.Server, 'start_serving', side_effect=asyncio.CancelledError):
            with self.assertRaises(asyncio.CancelledError):
                await self.case.__aenter__()
        self.assertFalse(self.case.sentinel.server.sockets)
        self.assertFalse(self.case.directory.exists())


class EntryChecks(unittest.TestCase):
    def test_reviewer_existing_directory_releases_sentinel_without_writes(self):
        with tempfile.TemporaryDirectory() as name:
            directory = Path(name)
            marker = directory / 'sentinel.json'
            marker.write_bytes(b'UNRELATED_EVIDENCE')
            before = {p.name:p.read_bytes() for p in directory.iterdir()}
            case = acceptance.ThreadCase([], directory, None, acceptance.load_bundle())
            calls = []
            async def start(): calls.append('start')
            async def close(): calls.append('sentinel-close')
            async def relay_close(): calls.append('relay-close')
            case.sentinel = SimpleNamespace(start=start,close=close)
            case.relay = SimpleNamespace(close=relay_close)
            with self.assertRaises(FileExistsError): asyncio.run(case.__aenter__())
            self.assertEqual(calls.count('sentinel-close'),1)
            self.assertEqual(before,{p.name:p.read_bytes() for p in directory.iterdir()})

    def test_mkdir_permission_failure_and_cleanup_errors_aggregate(self):
        with tempfile.TemporaryDirectory() as name:
            case = acceptance.ThreadCase([],Path(name)/'case',None,acceptance.load_bundle())
            original, cleanup = PermissionError('mkdir denied'), RuntimeError('sentinel close failed')
            calls = []
            async def start(): calls.append('start')
            async def close(): calls.append('close'); raise cleanup
            case.sentinel = SimpleNamespace(start=start,close=close)
            with patch.object(Path,'mkdir',side_effect=original):
                with self.assertRaises(BaseExceptionGroup) as caught: asyncio.run(case.__aenter__())
            def leaves(error):
                return [leaf for item in error.exceptions for leaf in leaves(item)] if isinstance(error,BaseExceptionGroup) else [error]
            self.assertEqual(leaves(caught.exception),[original,cleanup])
            self.assertEqual(calls,['start','close'])
            self.assertFalse(case.directory.exists())

    def test_inherited_entry_failure_has_one_cleanup_attempt(self):
        with tempfile.TemporaryDirectory() as name:
            case = acceptance.ThreadCase([],Path(name)/'case',None,acceptance.load_bundle())
            calls = []
            async def start(): calls.append('sentinel-start')
            async def sentinel_close(): calls.append('sentinel-close')
            async def relay_start(): calls.append('relay-start'); raise RuntimeError('relay entry failed')
            async def relay_close(): calls.append('relay-close')
            case.sentinel=SimpleNamespace(start=start,close=sentinel_close)
            case.relay=SimpleNamespace(start=relay_start,close=relay_close)
            with self.assertRaisesRegex(RuntimeError,'relay entry failed'): asyncio.run(case.__aenter__())
            self.assertEqual(calls,['sentinel-start','relay-start','relay-close','sentinel-close'])
            self.assertEqual(list(case.directory.iterdir()),[])

    def test_successful_entry_then_exit_closes_once(self):
        with tempfile.TemporaryDirectory() as name:
            case = acceptance.ThreadCase([],Path(name)/'case',None,acceptance.load_bundle())
            calls = []
            async def start(): calls.append('sentinel-start')
            async def close(): calls.append('sentinel-close')
            async def inherited_enter(obj):
                obj.directory.mkdir(); calls.append('base-enter'); return obj
            case.sentinel=SimpleNamespace(start=start,close=close,author='inert',contacts=0,active=set(),tasks=set(),retiring={})
            async def trial():
                with patch.object(i1.Case,'__aenter__',inherited_enter):
                    self.assertIs(await case.__aenter__(),case)
                await case.close_resources()
            asyncio.run(trial())
            self.assertEqual(calls,['sentinel-start','base-enter','sentinel-close'])
            self.assertEqual(json.loads((case.directory/'sentinel.json').read_text())['contacts'],0)
    def test_inherited_cleanup_errors_preserved_without_retry(self):
        with tempfile.TemporaryDirectory() as name:
            case=acceptance.ThreadCase([],Path(name)/'case',None,acceptance.load_bundle())
            original,relay_error,sentinel_error=RuntimeError('entry'),RuntimeError('relay cleanup'),RuntimeError('sentinel cleanup')
            calls=[]
            async def start(): pass
            async def close(): calls.append('sentinel'); raise sentinel_error
            async def relay_start(): raise original
            async def relay_close(): calls.append('relay'); raise relay_error
            case.sentinel=SimpleNamespace(start=start,close=close)
            case.relay=SimpleNamespace(start=relay_start,close=relay_close)
            with self.assertRaises(BaseExceptionGroup) as caught: asyncio.run(case.__aenter__())
            def leaves(error):
                return [leaf for item in error.exceptions for leaf in leaves(item)] if isinstance(error,BaseExceptionGroup) else [error]
            self.assertEqual(leaves(caught.exception),[original,relay_error,sentinel_error])
            self.assertEqual(calls,['relay','sentinel'])
            self.assertEqual(list(case.directory.iterdir()),[])

    def test_sentinel_start_failure_cleans_partial_entry(self):
        with tempfile.TemporaryDirectory() as name:
            case=acceptance.ThreadCase([],Path(name)/'case',None,acceptance.load_bundle())
            calls=[]
            async def start(): raise RuntimeError('sentinel start')
            async def close(): calls.append('sentinel-close')
            case.sentinel=SimpleNamespace(start=start,close=close)
            with self.assertRaisesRegex(RuntimeError,'sentinel start'): asyncio.run(case.__aenter__())
            self.assertEqual(calls,['sentinel-close'])
            self.assertFalse(case.directory.exists())



class EvidenceScopeChecks(unittest.TestCase):
    def test_public_exit_observer_without_child_access(self):
        case=acceptance.ThreadCase([],Path(tempfile.gettempdir())/'i2-unused',None,acceptance.load_bundle())
        case.relay=SimpleNamespace(by_role=lambda _: (None,'feed'),closes=[])
        calls=[]
        def poll(): calls.append('poll_exit'); return case.tty.exit_status
        case.tty=SimpleNamespace(poll_exit=poll,exit_status=None)
        case.primary_open()
        self.assertEqual(calls,['poll_exit'])
        case.tty.exit_status=0
        with self.assertRaisesRegex(Failure,'thread close quit app'): case.primary_open()

    def test_close_inflight_is_receipt_order_only(self):
        class CloseInFlight(OfflineCase):
            last=None
            def __init__(self,*args): super().__init__(*args); type(self).last=self
            def primary_open(self):
                super().primary_open()
                if self.opened==2 and self.tty.screen.drawn_after_resize:
                    self.inflight=self.active_id
                    self.trace.append({'action':'CLOSE generated before Escape','id':self.inflight})
            def key(self,data):
                if data==b'\x1b' and self.opened==2:
                    self.trace.append({'action':'Escape ignored for cancellation'})
                    self.root=self.active_id=None; self.draw()
                else: super().key(data)
            def pump(self,*args):
                if getattr(self,'inflight',None) and self.root is None:
                    self.retire(self.inflight,'pre-Escape CLOSE arrives at peer'); self.inflight=None
                super().pump(*args)
        with tempfile.TemporaryDirectory() as name:
            out=Path(name)/'run'
            with patch.object(acceptance,'ThreadCase',CloseInFlight): row=asyncio.run(acceptance.run([],out))
            self.assertTrue(row['passed'],row)
            observations=json.loads((out/'thread/observations.json').read_text())
            self.assertTrue(observations['second_close_peer_receipt_after_escape_input'])
            self.assertFalse(observations['pending_operation_observed'])
            self.assertFalse(observations['cancellation_causality_proven'])
            (Path(name)/'close-inflight-scope.json').write_text(json.dumps({
                'scope':'peer receipt order only, not cancellation causality',
                'result':row,'observations':observations,'trace':CloseInFlight.last.trace},indent=2)+'\n')


if __name__ == '__main__':
    result = unittest.main(exit=False).result
    suffix = 'optimized' if sys.flags.optimize else 'normal'
    prefix = 'offline-controls-' if 'OfflineChecks' in sys.argv else 'controls-'
    record = json.dumps({
        'tests': result.testsRun, 'failures': len(result.failures), 'errors': len(result.errors),
        'trials': RESULTS, 'logical_model_trials': OFFLINE_RESULTS}, indent=2) + '\n'
    if evidence := __import__('os').environ.get('I2_THREAD_EVIDENCE'):
        directory = Path(evidence)
        directory.mkdir(parents=True, exist_ok=True)
        (directory / (prefix + suffix + '.json')).write_text(record)
    raise SystemExit(0 if result.wasSuccessful() else 1)
