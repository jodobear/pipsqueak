"""Home PTY acceptance."""
import asyncio, json, sys, time, termios, hashlib
from pathlib import Path
P = Path(__file__).resolve().parent
import thread_acceptance as ta
from terminal_pty import Terminal
from terminal_vt import require
from history_checks import close_peers
from home_checks import request_role, ordered, selected, visible_rows
from layout_oracle import FEED_HELP, THREAD_HELP
F = json.loads((P / 'fixtures/home.json').read_text())
ta.request_role = lambda msg, bundle: request_role(msg, F['owner'], F['authors'], {F['root']['id']})
HELP = {120: FEED_HELP[120], 80: FEED_HELP[80], 63: 'q quit j/k move [/] pages t replies n nested g newest v full', 56: 'q quit j/k move [/] pages t replies n nested g newest', 13: FEED_HELP[13]}

class HomeCase(ta.i1.Case):

    def __init__(self, binary, out):
        super().__init__([binary], out, None, dict(author=F['owner']))
        self.relay = ta.ThreadRelay(self.bundle)
        self.other = ta.ThreadRelay(self.bundle)
        self.sentinel = ta.HintSentinel(F['hint'])
        self.peers = [self.relay, self.other]
        self.visited = []
        self.expected_contacts = 2
        self.server_closed = {}
        self.expected_roles = ['list', 'feed', 'thread:' + F['root']['id'], 'thread:' + F['root']['id']]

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
            require(set(peer.closes) == {msg[1] for _, msg in peer.requests} - self.server_closed.get(peer, set()), 'home request missing CLOSE')
            require(peer.contacts == self.expected_contacts, 'home final contact count')
            require([peer.roles[msg[1]] for _, msg in peer.requests] == self.expected_roles, 'home final ordered role inventory')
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
        case.expected_roles = ['list']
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

async def run(binary, out):
    out = Path(out)
    out.mkdir()
    (out / 'binding.json').write_text(json.dumps(dict(binary=binary, sha256=hashlib.sha256(Path(binary).read_bytes()).hexdigest(), fixture=hashlib.sha256((P / 'fixtures/home.json').read_bytes()).hexdigest())) + '\n')
    cases = [('forward', lambda: trial(binary, out / 'forward', False)), ('reverse', lambda: trial(binary, out / 'reverse', True))]
    cases.extend(((mode, lambda mode=mode: refusal(binary, out / mode, mode)) for mode in ['cancel', 'unreadable', 'closed']))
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
