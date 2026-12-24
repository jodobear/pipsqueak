"""Additive I2 contract. Reuses sealed I1 PTY, parser, cleanup and result runner."""
import asyncio
import copy
import errno
import importlib.machinery
import importlib.util
import hashlib
import re
import socket
from urllib.parse import urlsplit
import json
from pathlib import Path
import time
from terminal_relay import Relay, WebSocket, strict_object, validate_request
from terminal_vt import Failure, require
from layout_oracle import FEED_HELP, reading_offset, validated_reading_offset

ROOT = Path(__file__).resolve().parent
loader = importlib.machinery.SourceFileLoader('i1_check', str(ROOT / 'check-terminal'))
spec = importlib.util.spec_from_loader(loader.name, loader)
i1 = importlib.util.module_from_spec(spec)
loader.exec_module(i1)
STALE = 'I2_STALE_CLOSED_MUST_NOT_RENDER'
INVALID = 'I2_INVALID_REPLY_MUST_NOT_RENDER'


def load_bundle():
    bundle = i1.load_bundle()
    manifest = json.loads((ROOT / 'fixtures/i2-thread-manifest.json').read_text())
    require(set(manifest['sha256']) == {'i2-thread.json', 'i2-thread-valid.jsonl'}, 'unexpected I2 fixture inventory')
    for name, digest in manifest['sha256'].items():
        require(hashlib.sha256((ROOT / 'fixtures' / name).read_bytes()).hexdigest() == digest, 'I2 fixture hash mismatch')
    extra = json.loads((ROOT / 'fixtures/i2-thread.json').read_text())
    rows = [json.loads(line) for line in (ROOT / 'fixtures/i2-thread-valid.jsonl').read_text().splitlines()]
    require(rows == list(extra['events'].values()), 'I2 JSONL/bundle mismatch')
    require(set(extra['events']) == {'cross', 'hostile', 'late', 'second', 'duringSecond'}, 'unexpected I2 event inventory')
    require(extra['events']['cross']['pubkey'] != bundle['author'], 'cross-author fixture must differ')
    require(extra['events']['late']['pubkey'] == bundle['author'], 'late fixture must expose primary-store leakage')
    bundle['thread'] = extra
    return bundle


def primary_new(text):
    """One visible feed-labeled count, anywhere. Avoid inferring hidden ingestion."""
    matches = re.findall(r'\bfeed\s*[:=]?\s*(\d+)\s+new\b|\b(\d+)\s+new(?:\s+notes)?\s+(?:in\s+)?feed\b', text, re.I)
    return int(next(value for value in matches[0] if value)) if len(matches) == 1 else None


def primary_progress(text, expected):
    count = primary_new(text)
    require(count is None or count <= expected, 'primary count exceeded authorized arrivals')
    return count == expected


class HintSentinel(Relay):
    async def start(self):
        endpoint = urlsplit(self.author)
        require(endpoint.scheme == 'ws' and endpoint.hostname == '127.0.0.1' and endpoint.port == 43973,
                'hint must name fixed private loopback sentinel')
        # The signed hint fixes this port across checkouts. Only compete for
        # the listener, before starting the relay or launching the child.
        deadline = time.monotonic() + 5
        while True:
            try:
                listener = socket.create_server((endpoint.hostname, endpoint.port))
                break
            except OSError as error:
                if error.errno != errno.EADDRINUSE:
                    raise Failure(f'hint sentinel bind failed at {endpoint.netloc}: {error}') from error
                await asyncio.sleep(0.001)
                if time.monotonic() >= deadline:
                    raise Failure(f'hint sentinel {endpoint.netloc} in use for 5s. '
                                  'Free the port before running check-thread') from error
        try:
            # Record ownership before start_serving yields to cancellation.
            self.server = await asyncio.start_server(self.connected, sock=listener, start_serving=False)
        except BaseException:
            listener.close()
            raise
        await self.server.start_serving()
        self.url = self.author
        return self


def request_role(message, bundle):
    require(type(message) is list and len(message) == 3 and message[0] == 'REQ', 'one filter per REQ')
    ident, query = message[1:]
    require(type(ident) is str and 1 <= len(ident) <= 64, 'invalid subscription ID')
    require(type(query) is dict, 'filter must be object')
    if '#e' not in query:
        _, kind = validate_request(message, bundle['author'])
        return 'feed' if kind == 1 else 'profile'
    require(set(query) == {'#e', 'kinds', 'limit'}, 'thread filter must scope only root/kind/bound')
    require(type(query['kinds']) is list and len(query['kinds']) == 1 and type(query['kinds'][0]) is int and query['kinds'] == [1], 'thread kind differs')
    require(type(query['limit']) is int and 1 <= query['limit'] <= 50, 'thread bound must be integer 1..50')
    roots = query['#e']
    require(type(roots) is list and len(roots) == 1 and type(roots[0]) is str and
            roots[0] in (bundle['root']['id'], bundle['unrelated']['id']), 'thread root scope differs')
    return roots[0]


class ThreadRelay(Relay):
    """Only protocol classification differs. I1 owns listener/writer/task retirement."""
    def __init__(self, bundle):
        super().__init__(bundle['author'])
        self.bundle = bundle
        self.roles = {}

    async def accept(self, reader, writer):
        task = asyncio.current_task()
        try:
            await asyncio.wait_for(self.gate.wait(), 5)
            ws = WebSocket(reader, writer)
            await asyncio.wait_for(ws.handshake(), 3)
            while True:
                raw = await ws.receive()
                if raw is None: break
                msg = json.loads(raw, object_pairs_hook=strict_object)
                require(type(msg) is list and len(msg) >= 2, 'bad relay message')
                self.events.append(('in', msg))
                if msg[0] == 'REQ':
                    role = request_role(msg, self.bundle)
                    require(msg[1] not in self.roles, 'subscription ID reused')
                    require(not any(self.roles[previous[1]] == role and previous[1] not in self.closes
                                    and not peer.writer.is_closing() for peer, previous in self.requests), 'duplicate active role')
                    self.roles[msg[1]] = role
                    self.requests.append((ws, msg))
                elif msg[0] == 'CLOSE':
                    require(len(msg) == 2 and type(msg[1]) is str and msg[1] in self.roles, 'unknown CLOSE')
                    require(msg[1] not in self.closes, 'duplicate CLOSE')
                    self.closes.append(msg[1])
                else: require(False, 'unexpected relay command')
        except (asyncio.IncompleteReadError, ConnectionError): pass
        except asyncio.CancelledError: raise
        except Exception as exc:
            self.errors.append(str(exc) if isinstance(exc, Failure) else type(exc).__name__)
        finally:
            # Relay.close must join a handler already waiting for connection_lost.
            # Cancelling it would cancel the writer's shared close future.
            if not self.closing:
                self.tasks.discard(task)
                self.retiring[task] = writer
            writer.close()
            try: await writer.wait_closed()
            except ConnectionError: pass
            self.active.discard(writer)

    def by_role(self, role):
        rows = [(ws, msg[1]) for ws, msg in self.requests if self.roles[msg[1]] == role]
        return rows[-1] if rows else None

    def ready(self):
        return all(self.by_role(role) for role in ('feed', 'profile'))

    async def deliver(self, role, command, *args):
        target = self.by_role(role)
        require(target is not None, 'missing scoped request')
        ws, ident = target
        msg = [command, ident, *args]
        self.events.append(('out', msg))
        await asyncio.wait_for(ws.send(msg), 2)


class ThreadCase(i1.Case):
    def __init__(self, command, directory, cache, bundle):
        super().__init__(command, directory, cache, bundle)
        self.relay = ThreadRelay(bundle)
        self.sentinel = HintSentinel(bundle['thread']['hint'])
        self.forbidden = (INVALID, STALE, bundle['thread']['events']['late']['content'])
        self._cleanup_started = False
        self._entry_completed = False

    async def __aenter__(self):
        try:
            await self.sentinel.start()
            self.started = time.monotonic()
            result = await super().__aenter__()
            self._entry_completed = True
            return result
        except BaseException as original:
            # Inherited entry may already have attempted every closer. Preserve its
            # original/group error and never retry ownership-consuming teardown.
            if self._cleanup_started: raise
            try: await self.close_resources()
            except BaseException as cleanup:
                raise BaseExceptionGroup('thread entry and cleanup failed', [original, cleanup])
            raise

    async def close_resources(self):
        self._cleanup_started = True
        errors = []
        try: await super().close_resources()
        except BaseException as error: errors.append(error)
        try: await self.sentinel.close()
        except BaseException as error: errors.append(error)
        try:
            # Only successful inherited entry owns this evidence directory. mkdir
            # failure may name unrelated existing evidence, which must stay intact.
            if self._entry_completed:
                (self.directory / 'sentinel.json').write_text(json.dumps({
                    'url': self.sentinel.author, 'contacts': self.sentinel.contacts,
                    'active': len(self.sentinel.active), 'tasks': len(self.sentinel.tasks),
                    'retiring': len(self.sentinel.retiring)}) + '\n')
        except BaseException as error: errors.append(error)
        if len(errors) == 1: raise errors[0]
        if errors: raise BaseExceptionGroup('thread case cleanup failed', errors)

    async def wait(self, predicate, label, timeout=3):
        def checked():
            # Check whole capture too. Several complete frames may arrive per pump.
            require(self.sentinel.contacts == 0, 'unauthorized relay hint contact')
            require(not any(token.encode() in self.tty.raw for token in self.forbidden),
                    label + ': stale/untrusted text rendered')
            return predicate()
        await super().wait(checked, label, timeout)

    async def absent_until(self, predicate, forbidden, label, timeout=3):
        def checked():
            text = self.tty.screen.text()
            require(not any(token in text for token in forbidden), label + ': stale/untrusted text rendered')
            return predicate()
        await self.wait(checked, label, timeout)

    def primary_open(self):
        target = self.relay.by_role('feed')
        require(target is not None and target[1] not in self.relay.closes, 'primary demand retired with thread')
        require(self.tty.poll_exit() is None, 'thread close quit app')


def initial_feed_kind(screen, event):
    header = screen.row_text(screen.grid[0]).rstrip()
    if header in ('Inert feed', 'Inert model feed'):
        try:
            row, _ = screen.token(event['content'])
            metadata = screen.row_text(screen.grid[row - 1]) if row else ''
            return 'legacy' if event['pubkey'][:12] in metadata and str(event['created_at']) in metadata else None
        except Failure:
            return None
    try:
        require(header == 'Pipsqueak / verified feed', 'complete feed header')
        require(validated_reading_offset(screen) == 20, 'complete wide feed pane')
        require(screen.row_text(screen.grid[-1]).rstrip() == FEED_HELP[120], 'complete initial footer')
        require('selected ' + event['id'][:12] in screen.row_text(screen.grid[1]), 'initial selected ID')
        screen.token(event['content'])
        return 'app'
    except Failure:
        return None


def complete_six_feed(screen):
    try:
        require(screen.row_text(screen.grid[0]).rstrip() == 'Pipsqueak / verified feed', 'feed redraw')
        require(validated_reading_offset(screen) == 20, 'complete feed pane')
        return (screen.row_text(screen.grid[1]).startswith('6 notes ')
                and screen.row_text(screen.grid[-1]).rstrip() == FEED_HELP[120])
    except Failure:
        return False


def sixth_feed_visible(screen, event, sibling):
    try:
        offset = validated_reading_offset(screen)
        require(offset == 20, 'wide feed pane')
        require(screen.row_text(screen.grid[-1]).rstrip() == FEED_HELP[120], 'complete feed footer')
        require('selected ' + event['id'][:12] in screen.row_text(screen.grid[1]), 'sixth selected ID')
        row, _ = screen.token(event['content'])
        require(sibling['content'] in screen.text(), 'same-frame primary progress')
        require(row > 1 and dict(screen.grid[row - 1][offset].style).get('7'), 'sixth own reverse heading')
        require(screen.row_text(screen.grid[row - 1])[offset:].rstrip() ==
                '> by ' + event['pubkey'][:12] + '  ·  unix ' + str(event['created_at']),
                'sixth exact metadata')
        return True
    except Failure:
        return False


async def thread(command, out, bundle, open_key=b'\r', close_key=b'\x1b'):
    cache = out / 'thread-cache.jsonl'
    cache.write_text(json.dumps(bundle['root']) + '\n')
    a, b = bundle['root']['id'], bundle['unrelated']['id']
    extra = bundle['thread']['events']
    first_visible = [bundle['root']['content'], bundle['reply']['content'], extra['cross']['content'],
                     'I2_HOSTILE_BEGIN', 'I2_HOSTILE_END']
    async with ThreadCase(command, out / 'thread', cache, bundle) as case:
        await case.ready([bundle['root']['content']])
        await case.wait(lambda: initial_feed_kind(case.tty.screen, bundle['root']) is not None,
                        'complete initial feed layout')
        feed_kind = initial_feed_kind(case.tty.screen, bundle['root'])
        require(len(case.relay.requests) == 2, 'thread demand before keyboard open')
        await case.relay.deliver('feed', 'EOSE')
        case.tty.send(open_key)
        await case.wait(lambda: case.relay.by_role(a), 'selected root thread request')
        case.primary_open()
        invalid = copy.deepcopy(bundle['reply'])
        invalid['content'] = INVALID + '\x1b]52;c;I2_ATTACK\x07'
        await case.relay.deliver(a, 'EVENT', bundle['unrelated'])
        await case.relay.deliver(a, 'EVENT', invalid)
        await case.relay.deliver(a, 'EVENT', bundle['reply'])
        await case.relay.deliver(a, 'EVENT', extra['cross'])
        await case.relay.deliver(a, 'EVENT', extra['hostile'])
        await case.relay.deliver(a, 'EOSE')
        def first(): return all(token in case.tty.screen.text() for token in first_visible)
        await case.absent_until(first, [bundle['unrelated']['content'], INVALID], 'verified thread replies')
        require(b'\x1b]52;c;I2_ATTACK' not in case.tty.raw, 'raw invalid hostile reply bytes')
        require(b'\x1b]52;c;I2_BAD' not in case.tty.raw, 'raw valid hostile reply bytes')
        # Shared store contains same-author original reply. This baseline is observed
        # before releasing distinct primary event, so no late observer update can stand in.
        await case.wait(lambda: first() and primary_new(case.tty.screen.text()) == 1, 'primary count before first arrival')
        await case.relay.deliver('feed', 'EVENT', bundle['unrelated'])
        await case.absent_until(lambda: first() and primary_new(case.tty.screen.text()) == 2,
                                [bundle['unrelated']['content']], 'feed advances while first thread open')
        case.primary_open()
        case.relay.events.append(('observation', ['first-thread-feed-count', 1, 2]))
        case.tty.send(close_key)
        await case.absent_until(lambda: case.relay.by_role(a)[1] in case.relay.closes,
                                [INVALID], 'thread demand CLOSE')
        case.primary_open()
        case.tty.send(b'g')
        await case.wait(lambda: bundle['unrelated']['content'] in case.tty.screen.text(), 'arrival retained across thread close')
        await case.relay.deliver(a, 'CLOSED', STALE)
        await case.relay.deliver(a, 'EVENT', invalid)
        await case.relay.deliver('feed', 'EVENT', bundle['after'])
        await case.absent_until(lambda: bundle['after']['content'] in case.tty.screen.text(),
                                [STALE, INVALID], 'original feed post-close progress')
        case.primary_open()
        case.tty.send(b'g')
        case.tty.send(open_key)
        await case.wait(lambda: case.relay.by_role(b), 'latest selected root thread request')
        second_id = case.relay.by_role(b)[1]
        # No EOSE/CLOSED for second request. Valid current reply is receive barrier.
        await case.relay.deliver(b, 'EVENT', extra['second'])
        def second(): return all(token in case.tty.screen.text() for token in (bundle['unrelated']['content'], extra['second']['content']))
        await case.absent_until(lambda: second() and primary_progress(case.tty.screen.text(), 0),
                                [bundle['root']['content'], bundle['reply']['content']], 'second thread initial pending reply')
        require(second_id not in case.relay.closes, 'second thread CLOSE already received before Escape')
        # This valid matching reply has never reached any subscription/cache before.
        await case.relay.deliver(a, 'EVENT', extra['late'])
        await case.relay.deliver(a, 'EVENT', bundle['reply'])
        await case.relay.deliver(a, 'CLOSED', STALE)
        await case.relay.deliver('feed', 'EVENT', extra['duringSecond'])
        await case.absent_until(lambda: second() and primary_progress(case.tty.screen.text(), 1),
                                [bundle['root']['content'], bundle['reply']['content']], 'feed advances while second thread open')
        case.tty.resize(29, 121)
        await case.absent_until(lambda: case.tty.screen.drawn_after_resize and second() and primary_progress(case.tty.screen.text(), 1),
                                [bundle['reply']['content'], bundle['root']['content'], STALE, INVALID], 'new thread excludes old root')
        case.primary_open()
        # Peer receipt order only. A sender may already have queued CLOSE. Actual
        # pending-demand/cancellation causality requires CALLER-CONTRACT evidence.
        require(second_id not in case.relay.closes, 'second thread CLOSE already received before Escape')
        escape_index = len(case.relay.events)
        case.relay.events.append(('input', ['Escape', second_id]))
        case.tty.send(close_key)
        await case.absent_until(lambda: second_id in case.relay.closes, [STALE, INVALID], 'second thread CLOSE')
        close_index = next(i for i, event in enumerate(case.relay.events) if event == ('in', ['CLOSE', second_id]))
        require(close_index > escape_index, 'second thread CLOSE peer receipt preceded Escape')
        case.tty.send(b'g')
        await case.relay.deliver('feed', 'EVENT', bundle['reusedAfter'])
        if feed_kind == 'app':
            await case.wait(lambda: complete_six_feed(case.tty.screen),
                            'six retained feed IDs before navigation')
            case.tty.send(b'jjjjj')
            progress = lambda: sixth_feed_visible(case.tty.screen, bundle['reusedAfter'], extra['duringSecond'])
        else:
            progress = lambda: all(token in case.tty.screen.text() for token in
                                   (bundle['reusedAfter']['content'], extra['duringSecond']['content']))
        await case.absent_until(progress, [STALE, INVALID, extra['late']['content']],
                                'feed progress after second close')
        require(time.monotonic() - case.started < 12, 'thread workflow waited for pending profile')
        await case.finish()
        require(not any(token.encode() in case.tty.raw for token in case.forbidden), 'shutdown drain: stale/untrusted text rendered')
        require(b'\x1b]52;c;I2_ATTACK' not in case.tty.raw and b'\x1b]52;c;I2_BAD' not in case.tty.raw, 'raw hostile reply bytes reached terminal')
        require(case.relay.contacts == 1, 'extra connection or reconnect')
        require(len(case.relay.requests) == 4, 'unexpected extra demand')
        require(not case.relay.errors and not case.relay.active, 'peer not retired')
        (case.directory / 'observations.json').write_text(json.dumps({
            'selected_roots': [a, b], 'thread_close_ids': [case.relay.by_role(r)[1] for r in (a,b)],
            'feed_id': case.relay.by_role('feed')[1], 'restored': True,
            'first_open_feed_count': [1, 2], 'second_open_feed_count': [0, 1],
            'second_eose_sent': False, 'second_close_peer_receipt_after_escape_input': close_index > escape_index,
            'pending_operation_observed': False, 'cancellation_causality_proven': False,
            'unseen_late_reply_id': extra['late']['id'], 'internal_callbacks_observed': False,
            'external_destinations_observed': False}) + '\n')
    require(case.sentinel.contacts == 0, 'unauthorized relay hint contact')


async def run(command, out, open_key=b'\r', close_key=b'\x1b'):
    out.mkdir(parents=True, exist_ok=False)
    bundle = load_bundle()
    try:
        await thread(command, out, bundle, open_key, close_key)
        row = {'case': 'thread', 'passed': True}
    except Exception as exc:
        row = {'case': 'thread', 'passed': False, 'error_class': type(exc).__name__,
               'reason': str(exc) if isinstance(exc, Failure) else 'see retained artifacts'}
    (out / 'results.json').write_text(json.dumps([row], indent=2) + '\n')
    return row
