"""Home PTY acceptance."""
import asyncio, json, sys, time, termios, hashlib, re
from functools import partial
from contextlib import asynccontextmanager
from pathlib import Path
P = Path(__file__).resolve().parent
import thread_acceptance as ta
from terminal_pty import Terminal
from terminal_vt import require
from history_checks import close_peers
from home_checks import (
    check_author_connection, check_refresh_connection, close_subscription, completed_selection,
    HOME_HELP, ordered, refresh_failure_row, refresh_request_role, request_role, require_no_refresh_failure,
    require_refresh_progress, require_refresh_total, selected, visible_rows,
)
from layout_oracle import FEED_HELP, THREAD_HELP
F = json.loads((P / 'fixtures/home.json').read_text())
ta.request_role = lambda msg, bundle: bundle['home_role'](msg)
HELP = {120: HOME_HELP[120], 80: HOME_HELP[80], 63: 'q quit j/k move [/] pages t replies n nested g newest v full', 56: 'q quit j/k move [/] pages t replies n nested g newest', 13: FEED_HELP[13]}

class AuthorRelay(ta.ThreadRelay):
    "First home relay with per-connection demand and contact checks."

    def __init__(self, bundle):
        super().__init__(bundle)
        self.connections = {}
        self.contact_limit = 2
        self.author_connection = None

    def connected(self, reader, writer):
        connection = self.contacts + 1
        self.connections[writer] = connection
        self.events.append(('connection', [connection, 'accepted']))
        if connection > self.contact_limit:
            self.errors.append('unexpected first home relay contact')
        super().connected(reader, writer)

    def request_key(self, ws, ident):
        return self.connections[ws.writer], ident

    def allow_author_connection(self):
        require(self.contacts == self.contact_limit, 'prior first home relay contacts incomplete')
        self.contact_limit += 1
        self.author_connection = self.contact_limit

    def check_role_connection(self, role, connection):
        primary = self.by_role('feed')
        primary_connection = self.connections[primary[0].writer] if primary else None
        check_author_connection(role, connection, primary_connection, self.author_connection)

    async def accept(self, reader, writer):
        task = asyncio.current_task()
        connection = self.connections[writer]
        try:
            await asyncio.wait_for(self.gate.wait(), 5)
            ws = ta.WebSocket(reader, writer)
            await asyncio.wait_for(ws.handshake(), 3)
            while True:
                raw = await ws.receive()
                if raw is None:
                    break
                msg = json.loads(raw, object_pairs_hook=ta.strict_object)
                require(type(msg) is list and len(msg) >= 2, 'bad home relay message')
                self.events.append(('connection', [connection, 'received']))
                self.events.append(('in', msg))
                if msg[0] == 'REQ':
                    role = ta.request_role(msg, self.bundle)
                    self.check_role_connection(role, connection)
                    key = self.request_key(ws, msg[1])
                    require(key not in self.roles, 'subscription ID reused on this home connection')
                    require(not any(self.roles[self.request_key(peer, req[1])] == role
                                    and self.request_key(peer, req[1]) not in self.closes
                                    and not peer.writer.is_closing() for peer, req in self.requests),
                            'duplicate active home role')
                    self.roles[key] = role
                    self.requests.append((ws, msg))
                elif msg[0] == 'CLOSE':
                    self.closes.append(close_subscription(msg, connection, self.roles, self.closes))
                else:
                    require(False, 'unexpected home relay command')
        except (asyncio.IncompleteReadError, ConnectionError):
            pass
        except asyncio.CancelledError:
            raise
        except Exception as error:
            self.errors.append(str(error) if isinstance(error, ta.Failure) else type(error).__name__)
        finally:
            # Preserve ThreadRelay ownership of the writer's shared close waiter.
            if not self.closing:
                self.tasks.discard(task)
                self.retiring[task] = writer
            writer.close()
            try:
                await writer.wait_closed()
            except ConnectionError:
                pass
            self.active.discard(writer)
            self.events.append(('connection', [connection, 'retired']))

    def by_role(self, role):
        rows = [(ws, msg[1]) for ws, msg in self.requests
                if self.roles[self.request_key(ws, msg[1])] == role]
        return rows[-1] if rows else None


class HomeCase(ta.i1.Case):

    def __init__(self, binary, out, *, author_detour=False):
        super().__init__([binary], out, None, dict(author=F['owner']))
        self.home_roots = set() if author_detour else {F['root']['id']}
        self.author_key = None
        self.author_thread_root = None
        first_relay = AuthorRelay if author_detour else ta.ThreadRelay
        self.relay = first_relay(dict(self.bundle, home_role=partial(self.wire_role, 0)))
        self.other = ta.ThreadRelay(dict(self.bundle, home_role=partial(self.wire_role, 1)))
        self.sentinel = ta.HintSentinel(F['hint'])
        self.peers = [self.relay, self.other]
        self.visited = []
        self.expected_contacts = 2
        self.server_closed = {}
        self.expected_roles = {
            peer: ['list', 'feed', 'thread:' + F['root']['id'], 'thread:' + F['root']['id']]
            for peer in self.peers
        }

    def wire_role(self, source, message):
        return request_role(message, F['owner'], F['authors'], self.home_roots, source=source,
                            author=self.author_key, author_root=self.author_thread_root)

    @staticmethod
    def role_inventory(peer):
        if isinstance(peer, AuthorRelay):
            return [peer.roles[peer.request_key(ws, msg[1])] for ws, msg in peer.requests]
        return [peer.roles[msg[1]] for _, msg in peer.requests]

    async def __aenter__(self):
        self.directory.mkdir(parents=True, exist_ok=False)
        try:
            for peer in [*self.peers, self.sentinel]:
                await peer.start()
            self.output = (self.directory / 'terminal.bin').open('wb')
            argv = [*self.command, '--home', F['owner'], '--tui', '--timeout-ms', '5000']
            for peer in self.peers:
                argv.extend(['--relay', peer.url])
            (self.directory / 'command.json').write_text(json.dumps(argv) + '\n')
            self.tty = Terminal(argv, capture=self.output)
            return self
        except BaseException as error:
            try:
                await self.close_resources()
            except BaseException as cleanup:
                raise BaseExceptionGroup('home entry/cleanup', [error, cleanup])
            raise

    async def close_resources(self):
        errors = []
        if self.tty is not None:
            try:
                self.tty.close()
            except BaseException as error:
                errors.append(error)
        try:
            await close_peers([(peer, self.directory / (name + '.json')) for peer, name in zip([*self.peers, self.sentinel], ['peer0', 'peer1', 'denied'])])
        except BaseException as error:
            errors.append(error)
        for peer in [*self.peers, self.sentinel]:
            try:
                require(not peer.errors, 'late home peer error ' + str(peer.errors))
                require(not peer.active and (not peer.tasks) and (not peer.retiring), 'home peer retirement incomplete')
            except BaseException as error:
                errors.append(error)
        if self.output is not None:
            try:
                self.output.close()
            except BaseException as error:
                errors.append(error)
        if errors:
            raise BaseExceptionGroup('home cleanup', errors)

    async def wait(self, predicate, label, timeout=3):

        def checked():
            require(not self.other.errors, 'second peer error ' + str(self.other.errors))
            require(self.sentinel.contacts == 0, 'denied hint contacted')
            require(F['unrelated']['content'].encode() not in self.tty.raw, 'unrelated note rendered')
            require(F['stale']['content'].encode() not in self.tty.raw, 'retired thread note rendered')
            return predicate()
        await super().wait(checked, label, timeout)

    def ready_frame(self, thread=False):
        screen = self.tty.screen
        return screen.row_text(screen.grid[-1]).rstrip() == (THREAD_HELP if thread and screen.cols == 120 else HELP[screen.cols])

    def identity(self, event):
        try:
            selected(self.tty.screen, event, narrow=self.tty.screen.cols == 13)
        except ta.Failure:
            return False
        return self.ready_frame()

    def capture(self, name):
        (self.directory / (name + '.json')).write_text(json.dumps(dict(text=self.tty.screen.text(), grid=[[dict(text=c.text, style=c.style) for c in row] for row in self.tty.screen.grid]), indent=2) + '\n')

    async def lists(self, reverse=False):
        await self.wait(lambda: self.tty.screen.row_text(self.tty.screen.grid[-1]).rstrip() == 'g newest · q quit · [/] pages' and 'list pending' in self.tty.screen.text(), 'bootstrap full frame')
        for peer in self.peers:
            peer.gate.set()
        await self.wait(lambda: all((peer.by_role('list') for peer in self.peers)), 'both finite list requests')
        lists = [F['selected'], F['tied']]
        if reverse:
            lists.reverse()
        await self.peers[0].deliver('list', 'EVENT', lists[0])
        await self.peers[0].deliver('list', 'EOSE')
        require(not any((peer.by_role('feed') for peer in self.peers)), 'feed before complete two-source selection')
        await self.peers[1].deliver('list', 'EVENT', lists[1])
        await self.peers[1].deliver('list', 'EOSE')
        await self.wait(lambda: all((peer.by_role('feed') for peer in self.peers)), 'two frozen multi-author feeds')
        winner = min(lists, key=lambda row: row['id'])
        await self.wait(lambda: self.tty.screen.row_text(self.tty.screen.grid[-1]).rstrip() == 'g newest · q quit · [/] pages' and winner['id'][:12] in self.tty.screen.text(), 'winning list identity')

    async def finish(self, *args, **kwargs):
        await super().finish(*args, **kwargs)
        end = time.monotonic() + 2
        while any((peer.active for peer in self.peers)) and time.monotonic() < end:
            await asyncio.sleep(0.005)
        for peer in self.peers:
            require(not peer.active, 'home peer survives stop')
            require(not peer.errors, 'home peer late error')
            if isinstance(peer, AuthorRelay):
                require(set(peer.closes) == {peer.request_key(ws, msg[1]) for ws, msg in peer.requests},
                        'home request missing CLOSE on its connection')
                require(peer.contacts == peer.contact_limit == 4, 'first home relay final contact count')
            else:
                require(set(peer.closes) == {msg[1] for _, msg in peer.requests} - self.server_closed.get(peer, set()), 'home request missing CLOSE')
                require(peer.contacts == self.expected_contacts, 'home final contact count')
            require(self.role_inventory(peer) == self.expected_roles[peer], 'home final ordered role inventory')
        require(self.sentinel.contacts == 0, 'denied contact at finish')
        (self.directory / 'visited.json').write_text(json.dumps(self.visited) + '\n')

async def trial(binary, out, reverse):
    async with HomeCase(binary, out) as case:
        await case.lists(reverse)
        rows = ordered(F['notes'], F['authors'])
        root = F['root']
        await case.peers[0].deliver('feed', 'EVENT', root)
        await case.wait(lambda: case.identity(root), 'first home note')
        offers = rows[1:]
        if reverse:
            offers = offers[::-1]
        for n, event in enumerate(offers):
            await case.peers[n % 2].deliver('feed', 'EVENT', event)
        await case.peers[1].deliver('feed', 'EVENT', root)
        await case.peers[0].deliver('feed', 'EVENT', F['unrelated'])
        for peer in case.peers:
            await peer.deliver('feed', 'EOSE')
        await case.wait(lambda: case.identity(root) and 'retained 1-50 / 65' in case.tty.screen.text(), '65 retained, anchor stable')
        visible_rows(case.tty.screen, rows)
        case.capture('home')
        for group in [rows[:50], rows[50:]]:
            if group[0] != rows[0]:
                case.tty.send(b'[')
            for index, event in enumerate(group):
                if index:
                    case.tty.send(b'j')
                await case.wait(lambda: case.identity(event), 'exact local note ' + event['content'])
                visible_rows(case.tty.screen, rows)
                case.visited.append(event['id'])
                (case.directory / 'visited.json').write_text(json.dumps(case.visited) + '\n')
        require(case.visited == [row['id'] for row in rows], 'all 65 retained IDs must be reachable exactly once')
        case.capture('older')
        case.tty.send(b'g')
        await case.wait(lambda: case.identity(root), 'newest root')
        case.tty.send(b'n')
        role = 'thread:' + root['id']
        await case.wait(lambda: all((peer.by_role(role) for peer in case.peers)), 'nested two-peer request')
        for peer in case.peers:
            await peer.deliver(role, 'EVENT', F['reply'])
            await peer.deliver(role, 'EVENT', F['nested'])
        await case.wait(lambda: case.ready_frame(True) and F['reply']['content'] in case.tty.screen.text() and (F['nested']['content'] in case.tty.screen.text()), 'actual nested content')
        case.capture('thread')
        await case.peers[0].deliver('feed', 'EVENT', F['during'])
        await case.wait(lambda: case.ready_frame(True) and 'Feed: 1 new' in case.tty.screen.text(), 'feed progress during thread')
        ids = [peer.by_role(role)[1] for peer in case.peers]
        case.tty.send(b'b')
        await case.wait(lambda: all((ident in peer.closes for peer, ident in zip(case.peers, ids))) and case.identity(root), 'thread retirement preserves selection')
        for peer in case.peers:
            await peer.deliver(role, 'EVENT', F['stale'])
        await case.peers[1].deliver('feed', 'EVENT', F['after'])
        await case.wait(lambda: case.identity(root) and F['after']['content'] in case.tty.screen.text(), 'fresh feed after stale callback')
        case.capture('after-close')
        case.tty.send(b'n')
        await case.wait(lambda: all((peer.by_role(role)[1] != old for peer, old in zip(case.peers, ids))), 'new distinct nested subscriptions')
        second_ids = [peer.by_role(role)[1] for peer in case.peers]
        for peer, old in zip(case.peers, ids):
            ws, _ = peer.by_role(role)
            raw = ['EVENT', old, F['stale']]
            peer.events.append(('out', raw))
            await ws.send(raw)
            await peer.deliver(role, 'EVENT', F['second'])
        await case.wait(lambda: case.ready_frame(True) and F['second']['content'] in case.tty.screen.text(), 'new pending nested callback')
        require(all((ident not in peer.closes for peer, ident in zip(case.peers, second_ids))), 'new thread already retired')
        case.capture('reopened-thread')
        case.tty.send(b'b')
        await case.wait(lambda: case.identity(root) and all((ident in peer.closes for peer, ident in zip(case.peers, second_ids))), 'reopened pending thread close')
        for width in [80, 63, 56, 13]:
            case.tty.resize(24 if width != 13 else 8, width)
            await case.wait(lambda: case.tty.screen.drawn_after_resize and case.identity(root), 'complete home resize ' + str(width))
            if width in [56, 63]:
                header = case.tty.screen.row_text(case.tty.screen.grid[0]).rstrip()
                winner = min([F['selected'], F['tied']], key=lambda event: event['id'])
                require(header == 'home owner ' + F['owner'][:12] + ' · 2 authors · list ' + winner['id'][:12], 'whole compact home heading')
                summary = case.tty.screen.row_text(case.tty.screen.grid[1]).rstrip()
                require(summary.endswith('selected ' + root['id'][:12]), 'whole compact selected identity')
                require('retained' not in summary, 'partial compact pager')
            if width == 13:
                require(case.tty.screen.row_text(case.tty.screen.grid[0]).rstrip() == 'Home', 'tiny home heading')
                require('! unresolved' in case.tty.screen.text(), 'tiny warning')
            case.capture('width-' + str(width))
        await case.finish()

async def refusal(binary, out, mode):
    async with HomeCase(binary, out) as case:
        case.expected_contacts = 1
        case.expected_roles = {peer: ['list'] for peer in case.peers}
        await case.wait(lambda: case.tty.screen.row_text(case.tty.screen.grid[-1]).rstrip() == 'g newest · q quit · [/] pages' and 'list pending' in case.tty.screen.text(), 'refusal bootstrap')
        for peer in case.peers:
            peer.gate.set()
        await case.wait(lambda: all((peer.by_role('list') for peer in case.peers)), 'refusal list requests')
        if mode == 'cancel':
            await case.finish()
        else:
            await case.peers[0].deliver('list', 'EVENT', F['selected'])
            await case.peers[0].deliver('list', 'EOSE')
            if mode == 'unreadable':
                row = dict(F['selected'], content='\ud800')
                await case.peers[1].deliver('list', 'EVENT', row)
            elif mode == 'closed':
                case.server_closed.setdefault(case.peers[1], set()).add(case.peers[1].by_role('list')[1])
                await case.peers[1].deliver('list', 'CLOSED', 'explicit refusal')
            else:
                raise RuntimeError('unknown refusal fixture')
            await case.finish(expected=1, quit_key=False)
            raw = bytes(case.tty.raw)
            require(('source 1: ' + mode).encode() in raw, 'lost distinct source exit diagnostic')
            require(b'source 0: eose' in raw, 'lost healthy list sibling diagnostic')
            require(raw.rfind(b'home list resolution failed') > raw.rfind(b'\x1b[?1049l'), 'diagnostic before terminal restoration')
        require(all((not peer.by_role('feed') for peer in case.peers)), 'failed or canceled list created note demand')

@asynccontextmanager
async def author_traffic(case, peer, event):
    """Bounded duplicate traffic. Receipt checks, not elapsed sleeps, prove progress."""
    stop = asyncio.Event()
    sent = 0

    async def produce():
        nonlocal sent
        for _ in range(1000):
            if stop.is_set():
                break
            await peer.deliver('author', 'EVENT', event)
            sent += 1
            # Pacing load is separate from the existing observation deadlines.
            await asyncio.sleep(0.001)

    task = asyncio.create_task(produce())
    original = None
    try:
        await case.wait(lambda: sent > 0 or task.done(), 'author traffic begins')
        if task.done():
            await task
            require(False, 'author traffic ended before concurrent work')
        yield lambda: sent >= 2 and not task.done()
    except BaseException as error:
        original = error
    finally:
        stop.set()
        try:
            await asyncio.wait_for(task, 2)
        except BaseException as cleanup:
            if original is not None:
                raise BaseExceptionGroup('author traffic and body failed', [original, cleanup])
            raise
    peer.events.append(('observation', ['sustained-author-inputs', sent]))
    if original is not None:
        raise original


async def author_detour(binary, out):
    async with HomeCase(binary, out, author_detour=True) as case:
        first, second = case.peers
        root, reply = F['root'], F['reply']
        by_text = {row['content']: row for row in F['notes']}
        home_note, retired_note = by_text['HB034'], by_text['HB035']
        next_author = F['during']
        require(ordered([home_note, retired_note, root], [root['pubkey']]) == [root, home_note, retired_note]
                and home_note['created_at'] == root['created_at'], 'author fixture tie order changed')
        require(next_author['pubkey'] == F['authors'][1] != root['pubkey'],
                'second author fixture scope changed')
        thread_role = 'author-thread:' + root['id']
        case.expected_roles = {first: ['list', 'feed', 'author', thread_role, 'author'],
                               second: ['list', 'feed']}
        await case.lists()
        case.tty.resize(24, 80)
        screen = case.tty.screen

        def frame(event, heading, *, back=False):
            header = screen.row_text(screen.grid[0]).rstrip()
            footer = screen.row_text(screen.grid[-1]).rstrip()
            if (not header.startswith(heading) or not re.search(r'\bq quit\b', footer)
                    or (back and not re.search(r'\bb(?:/Esc)? back\b', footer))):
                return False
            try:
                completed_selection(screen, case.tty.raw, event)
            except ta.Failure:
                return False
            return True

        def author_frame(event):
            header = screen.row_text(screen.grid[0]).rstrip()
            return (header.startswith('Pipsqueak / ')
                    and re.search(r'\bauthor ' + event['pubkey'][:12] + r'\b', header)
                    and frame(event, header, back=True))

        def press(key):
            case.tty.send(key.encode())
            first.events.append(('observation', ['key', key]))

        await second.deliver('feed', 'EVENT', home_note)
        for peer in case.peers:
            await peer.deliver('feed', 'EOSE')
        home_heading = 'Pipsqueak / home owner ' + F['owner'][:12]
        await case.wait(lambda: frame(home_note, home_heading), 'selected verified primary before author')
        case.ui()
        require(first.contacts == second.contacts == 2, 'extra contact before explicit author action')
        require(all(case.role_inventory(peer) == ['list', 'feed'] for peer in case.peers),
                'author or thread demand before explicit action')
        def home_rows(event):
            row, _ = screen.token(event['content'])
            return row, tuple(screen.grid[row - 1]), tuple(screen.grid[row])

        initial_home_rows = home_rows(home_note)
        require(re.search(r'\b1 new\b', screen.row_text(screen.grid[1])), 'initial home arrival count')
        primary = {peer: peer.by_role('feed') for peer in case.peers}

        def primary_open():
            first_ws, first_id = primary[first]
            second_ws, second_id = primary[second]
            require(first.by_role('feed') == (first_ws, first_id)
                    and first.request_key(first_ws, first_id) not in first.closes
                    and first_ws.writer in first.active, 'original first home feed retired during author detour')
            require(second.by_role('feed') == (second_ws, second_id) and second_id not in second.closes
                    and second_ws.writer in second.active, 'original second home feed retired during author detour')

        async def open_author(event, label):
            previous = first.by_role('author')
            press('u')
            case.author_key = event['pubkey']
            first.allow_author_connection()
            await case.wait(lambda: first.by_role('author') is not None
                            and first.by_role('author') != previous, label)
            return first.by_role('author')

        author_socket, author_id = await open_author(home_note, 'explicit author request on first source')
        author_request = first.request_key(author_socket, author_id)
        await first.deliver('author', 'EVENT', home_note)
        await case.wait(lambda: author_frame(home_note), 'author opens at selected verified note')
        require(root['content'] not in screen.text(), 'author root appeared before its signed delivery')
        await first.deliver('author', 'EVENT', root)
        await first.deliver('author', 'EOSE')
        await case.wait(lambda: author_frame(home_note) and root['content'] in screen.text(),
                        'earlier tie-break arrival leaves author selection unchanged')
        press('k')
        await case.wait(lambda: author_frame(root), 'newer author note selected before thread')
        case.capture('author')
        primary_open()
        require(author_request not in first.closes, 'author follow closed before thread action')
        require(case.role_inventory(first) == ['list', 'feed', 'author'], 'thread demand before explicit action')

        press('n')
        case.author_thread_root = root['id']
        await case.wait(lambda: first.by_role(thread_role), 'explicit finite author thread on first source')
        thread_socket, thread_id = first.by_role(thread_role)
        thread_request = first.request_key(thread_socket, thread_id)
        async with author_traffic(case, first, home_note) as traffic_active:
            await first.deliver(thread_role, 'EVENT', reply)
            thread_heading = 'Pipsqueak / nested replies · root ' + root['id'][:12]
            await case.wait(lambda: frame(root, thread_heading, back=True) and reply['content'] in screen.text(),
                            'selected author thread root and signed cross-author reply')
            press('j')
            await case.wait(lambda: frame(reply, thread_heading, back=True)
                            and ta.primary_new(screen.text()) is not None, 'selected reply before primary arrival')
            initial_new = ta.primary_new(screen.text())
            await second.deliver('feed', 'EVENT', next_author)
            await case.wait(lambda: frame(reply, thread_heading, back=True)
                            and ta.primary_progress(screen.text(), initial_new + 1),
                            'primary progresses with reply still selected')
            await case.wait(lambda: traffic_active(), 'author traffic remains active through primary and thread progress')
            case.capture('author-thread')
        require(thread_request not in first.closes and author_request not in first.closes,
                'scoped demand closed before thread EOSE')
        await first.deliver(thread_role, 'EOSE')
        await case.wait(lambda: thread_request in first.closes and frame(reply, thread_heading, back=True),
                        'finite author thread closes at EOSE with reply retained')
        case.author_thread_root = None

        press('b')
        await case.wait(lambda: author_frame(root), 'first back restores selected author root')
        require(author_request not in first.closes and author_socket.writer in first.active,
                'first back retired author follow')
        primary_open()
        case.capture('author-return')
        await first.deliver(thread_role, 'EVENT', F['stale'])
        require(author_request not in first.closes and author_socket.writer in first.active,
                'author retired before second back')

        press('b')
        case.author_key = None
        await case.wait(lambda: author_request in first.closes and author_socket.writer not in first.active
                        and frame(home_note, home_heading) and home_rows(home_note) == initial_home_rows
                        and re.search(r'\b3 new\b', screen.row_text(screen.grid[1])),
                        'second back closes author connection and restores exact home anchor and count')
        primary_open()
        case.capture('home-return')

        press('g')
        def newest_home():
            if not frame(next_author, home_heading):
                return False
            try:
                require(visible_rows(screen, [next_author, root, home_note]) == [next_author, root, home_note],
                        'newest home must show the exact canonical retained rows')
                require(re.search(r'\b0 new\b', screen.row_text(screen.grid[1])), 'newest clears arrival count')
            except ta.Failure:
                return False
            return True

        await case.wait(newest_home, 'explicit newest reveals retained arrivals in canonical order')
        # The author socket is closed. Probe its old ID on the primary socket.
        live_socket, live_id = primary[first]
        if author_id == live_id:
            first.events.append(('observation', ['retired author ID probe unobserved', 'active feed ID collision', author_id]))
        else:
            stale = ['EVENT', author_id, retired_note]
            first.events.append(('connection', [first.connections[live_socket.writer], 'retired author ID probe']))
            first.events.append(('out', stale))
            await asyncio.wait_for(live_socket.send(stale), 2)
        # The live event follows on the same socket and confirms primary progress.
        await first.deliver('feed', 'EVENT', F['after'])
        await case.wait(lambda: frame(next_author, home_heading) and F['after']['content'] in screen.text(),
                        'original home continues after retired author ID probe')
        require(retired_note['content'].encode() not in case.tty.raw, 'note with retired author ID rendered')
        require(case.role_inventory(first) == ['list', 'feed', 'author', thread_role],
                'author demand before second explicit action')
        next_socket, next_author_id = await open_author(next_author, 'second selected author request on first source')
        next_request = first.request_key(next_socket, next_author_id)
        await first.deliver('author', 'EVENT', next_author)
        await first.deliver('author', 'EOSE')
        await case.wait(lambda: author_frame(next_author), 'second author opens at its selected verified note')
        require(next_request not in first.closes, 'second author closed before back')
        case.capture('second-author')

        press('b')
        case.author_key = None
        await case.wait(lambda: next_request in first.closes and next_socket.writer not in first.active
                        and frame(next_author, home_heading), 'second author connection closes and preserves home selection')
        primary_open()
        await case.finish()
        require(F['stale']['content'].encode() not in case.tty.raw, 'retired author thread note rendered')
        require(retired_note['content'].encode() not in case.tty.raw, 'note with retired author ID rendered')


class RefreshRelay(AuthorRelay):
    def check_role_connection(self, role, connection):
        check_refresh_connection(role, connection)


class RefreshCase(HomeCase):
    def __init__(self, binary, out):
        super().__init__(binary, out)
        self.peers = [RefreshRelay(peer.bundle) for peer in self.peers]
        self.relay, self.other = self.peers
        self.original_authors = [F['root']['pubkey']]
        self.child = 'thread:' + F['root']['id']
        self.roles = ['list', 'feed', self.child, 'refused-list', 'retry-list', 'replacement']
        self.allowed = {'list'}
        self.retry_eose = set()
        self.refused = None

    def wire_role(self, source, message):
        peer = self.peers[source]
        index = len(peer.requests)
        expected = self.roles[index] if index < len(self.roles) else None
        return refresh_request_role(message, F['owner'], self.original_authors, F['authors'],
                                    self.home_roots, expected=expected,
                                    enabled=expected in self.allowed, both_eose=len(self.retry_eose) == 2)

    def refresh(self, role):
        self.allowed.add(role)
        for peer in self.peers:
            peer.contact_limit += 1
            peer.events.append(('observation', ['r', role]))
        self.tty.send(b'r')

    async def wait_role(self, role):
        await self.wait(lambda: all(peer.by_role(role) for peer in self.peers), role + ' on both sources')

    async def wait_frame(self, anchor, winner, rows, *, refused_after=None, new_count=None, body_row=None, position=None):
        screen = self.tty.screen
        authors = self.original_authors if winner == F['older'] else F['authors']
        header = (f"Pipsqueak / home owner {F['owner'][:12]} · {len(authors)} authors"
                  f" · list {winner['id'][:12]}")

        def ready():
            text = screen.text()
            footer = screen.row_text(screen.grid[-1]).rstrip()
            if (not screen.row_text(screen.grid[0]).startswith(header)
                    or not re.search(r'\bq quit\b', footer)
                    or 'initial EOSE' not in text
                    or any(row['content'] not in text for row in rows)):
                return False
            try:
                completed_selection(screen, self.tty.raw, anchor)
            except ta.Failure:
                return False
            if new_count is not None:
                try:
                    require_refresh_progress(screen, self.tty.raw, anchor, new_count, body_row=body_row, position=position)
                except ta.Failure:
                    return False
            if refused_after is not None and not refresh_failure_row(screen, self.tty.raw, refused_after):
                return False
            if winner == F['selected']:
                require(not refresh_failure_row(screen, self.tty.raw), 'refresh failure survived replacement')
            require_refresh_total(screen, len(rows))
            require(visible_rows(screen, rows) == rows, 'exact active home rows through refresh')
            return True

        label = 'fresh refresh failure with original selection, list and rows' if refused_after is not None else (
            'verified home frame for list ' + winner['id'][:12])
        await self.wait(ready, label)

    def check_original(self):
        for peer in self.peers:
            ws, ident = peer.by_role('feed')
            require(ws.writer in peer.active and peer.request_key(ws, ident) not in peer.closes,
                    'original home transport retired before replacement')

    async def finish(self):
        await ta.i1.Case.finish(self)
        end = time.monotonic() + 2
        while any(peer.active for peer in self.peers) and time.monotonic() < end:
            await asyncio.sleep(0.005)
        for source, peer in enumerate(self.peers):
            require(not peer.active and not peer.errors, 'refresh peer survives quit or reported a wire error')
            requests = {peer.request_key(ws, msg[1]) for ws, msg in peer.requests}
            require(self.role_inventory(peer) == self.roles, 'exact ordered refresh role inventory')
            require(requests - set(peer.closes) <= ({self.refused} if source == 1 else set()),
                    'refresh subscription missing CLOSE')
            require(peer.contacts == 5, 'exact home refresh contact count')
        require(self.sentinel.contacts == 0, 'denied hint contacted during refresh')


async def refresh_trial(binary, out):
    async with RefreshCase(binary, out) as case:
        first, second = case.peers
        root, older, newer = F['root'], F['older'], F['selected']
        notes = {row['content']: row for row in F['notes']}
        progress = [notes[name] for name in ('HB034', 'HB035', 'HB031', 'HB032')]
        fresh, unsolicited = F['during'], notes['HC028']
        require([tag[1] for tag in older['tags']] == case.original_authors
                and list(dict.fromkeys(tag[1] for tag in newer['tags'])) == F['authors']
                and newer['created_at'] > older['created_at']
                and fresh['pubkey'] == unsolicited['pubkey'] == F['authors'][1]
                and all(note['pubkey'] == root['pubkey'] for note in progress),
                'refresh signed fixture membership')

        await case.wait(lambda: 'list pending' in case.tty.screen.text()
                        and 'q quit' in case.tty.screen.row_text(case.tty.screen.grid[-1]),
                        'refresh bootstrap')
        for peer in case.peers:
            peer.gate.set()
        await case.wait_role('list')
        await first.deliver('list', 'EVENT', older)
        await first.deliver('list', 'EOSE')
        case.allowed.add('feed')
        await second.deliver('list', 'EOSE')
        await case.wait_role('feed')
        await first.deliver('feed', 'EVENT', root)
        for peer in case.peers:
            await peer.deliver('feed', 'EOSE')
        await case.wait_frame(root, older, [root])
        case.ui()
        case.tty.resize(38, 120)
        await case.wait_frame(root, older, [root])
        require(case.tty.screen.rows == 38 and case.tty.screen.drawn_after_resize,
                'complete 120×38 home frame after resize')
        case.capture('refresh-resized')

        case.allowed.add(case.child)
        case.tty.send(b'n')
        await case.wait_role(case.child)
        await case.wait(lambda: case.ready_frame(thread=True)
                        and case.tty.screen.text().startswith('Pipsqueak / nested replies'),
                        'nested home view before r')
        case.tty.send(b'rb')
        await case.wait(lambda: all(peer.request_key(*peer.by_role(case.child)) in peer.closes
                                    for peer in case.peers),
                        'nested r ignores refresh and back closes both subscriptions')
        await case.wait_frame(root, older, [root])

        quiet_until = time.monotonic() + 0.15
        await case.wait(lambda: time.monotonic() >= quiet_until, 'nested r stayed inactive after back')
        require(all(peer.contacts == 2 for peer in case.peers), 'nested r queued a resolver contact')
        case.check_original()
        held_after = len(case.tty.raw)
        case.refresh('refused-list')
        await case.wait_role('refused-list')
        await first.deliver('refused-list', 'EVENT', newer)
        await first.deliver('refused-list', 'EOSE')
        case.tty.send(b'rrr')
        await first.deliver('feed', 'EVENT', progress[0])
        await second.deliver('feed', 'EVENT', progress[1])
        await case.wait_frame(root, older, ordered([root, *progress[:2]], case.original_authors))
        case.check_original()
        case.capture('refresh-held')
        hold_until = time.monotonic() + 0.1
        await case.wait(lambda: time.monotonic() >= hold_until, 'held refresh before explicit refusal')
        require_no_refresh_failure(case.tty.raw, held_after)
        ws, ident = second.by_role('refused-list')
        case.refused = second.request_key(ws, ident)
        refusal = ['CLOSED', ident, 'explicit refresh refusal']
        second.events.append(('out', refusal))
        refused_after = len(case.tty.raw)
        async with asyncio.timeout(2):
            await ws.send(refusal)
        await case.wait_frame(root, older, ordered([root, *progress[:2]], case.original_authors),
                              refused_after=refused_after)
        await case.wait(lambda: all(peer.by_role('refused-list')[0].writer not in peer.active
                                    for peer in case.peers),
                        'both refused refresh resolver sockets retired before retry')
        await second.deliver('feed', 'EVENT', progress[2])
        await case.wait_frame(root, older, ordered([root, *progress[:3]], case.original_authors),
                              refused_after=refused_after)
        case.check_original()
        require(newer['id'][:12].encode() not in case.tty.raw,
                'refused refresh published a provisional home list')
        case.capture('refresh-failed')
        hold_until = time.monotonic() + 0.1
        await case.wait(lambda: time.monotonic() >= hold_until, 'pending r did not queue a retry')

        case.refresh('retry-list')
        await case.wait_role('retry-list')
        case.allowed.add('replacement')
        await second.deliver('retry-list', 'EVENT', newer)
        await second.deliver('retry-list', 'EOSE')
        case.retry_eose.add(second)
        await first.deliver('retry-list', 'EVENT', newer)
        await first.deliver('feed', 'EVENT', progress[3])
        old_rows = ordered([root, *progress], case.original_authors)
        await case.wait_frame(root, older, old_rows)
        case.check_original()
        hold_until = time.monotonic() + 0.1
        await case.wait(lambda: time.monotonic() >= hold_until, 'replacement still gated by first list EOSE')
        case.check_original()
        require(newer['id'][:12].encode() not in case.tty.raw,
                'home list changed before both retry EOSE')
        for peer in case.peers:
            peer.contact_limit += 1
        case.retry_eose.add(first)
        ws, ident = first.by_role('retry-list')
        message = ['EOSE', ident]
        first.events.append(('out', message))
        async with asyncio.timeout(2):
            await ws.send(message)
        await case.wait_role('replacement')

        for peer in case.peers:
            await peer.deliver('replacement', 'EOSE')
        await case.wait_frame(root, newer, old_rows)
        await case.wait(lambda: all(peer.by_role('retry-list')[0].writer not in peer.active
                                    for peer in case.peers),
                        'successful refresh resolver sockets retired')

        ws, _ = second.by_role('replacement')
        unknown_id = 'unsolicited-replacement'
        require(second.request_key(ws, unknown_id) not in second.roles, 'unsolicited fixture ID in use')
        message = ['EVENT', unknown_id, unsolicited]
        second.events.append(('out', message))
        async with asyncio.timeout(2):
            await ws.send(message)
        invalid = 'INVALID_REPLACEMENT_SIGNATURE'
        await second.deliver('replacement', 'EVENT', F['unrelated'])
        await second.deliver('replacement', 'EVENT', dict(fresh, content=invalid))
        await second.deliver('replacement', 'EVENT', fresh)
        # Refresh does not pin a previously free home. Preserve selection as
        # a newer eligible arrival appears above it, then explicitly go newest.
        await case.wait_frame(root, newer, ordered([*old_rows, fresh], F['authors']), new_count=6, body_row=8, position=2)
        case.capture('refresh-anchored-fresh')
        case.tty.send(b'g')
        await case.wait_frame(fresh, newer, ordered([*old_rows, fresh], F['authors']), new_count=0, position=1)
        case.capture('refresh-replaced')
        await case.wait(lambda: all(peer.by_role('feed')[0].writer not in peer.active
                                    and peer.request_key(*peer.by_role('feed')) in peer.closes
                                    for peer in case.peers),
                        'both original feeds closed and retired before quit')
        await case.finish()
        require(unsolicited['content'].encode() not in case.tty.raw,
                'unsolicited signed replacement event rendered')
        require(invalid.encode() not in case.tty.raw, 'invalid signature replacement event rendered')


async def run(binary, out):
    out = Path(out)
    out.mkdir()
    (out / 'binding.json').write_text(json.dumps(dict(binary=binary, sha256=hashlib.sha256(Path(binary).read_bytes()).hexdigest(), fixture=hashlib.sha256((P / 'fixtures/home.json').read_bytes()).hexdigest())) + '\n')
    cases = [('forward', lambda: trial(binary, out / 'forward', False)), ('reverse', lambda: trial(binary, out / 'reverse', True))]
    cases.extend(((mode, lambda mode=mode: refusal(binary, out / mode, mode)) for mode in ['cancel', 'unreadable', 'closed']))
    cases.append(('author-detour', lambda: author_detour(binary, out / 'author-detour')))
    cases.append(('refresh', lambda: refresh_trial(binary, out / 'refresh')))
    results = []
    for name, case in cases:
        try:
            await case()
            results.append(dict(name=name, passed=True))
        except BaseException as error:
            results.append(dict(name=name, passed=False, error=repr(error)))
            (out / 'results.json').write_text(json.dumps(results, indent=2) + '\n')
            raise
        (out / 'results.json').write_text(json.dumps(results, indent=2) + '\n')
