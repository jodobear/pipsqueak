"""Independent navigation and resource-failure controls. No app imports."""
import asyncio
import importlib.machinery
import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch
from terminal_vt import Screen, Failure
from terminal_pty import Terminal
from terminal_relay import Relay

loader = importlib.machinery.SourceFileLoader('v4_check', str(Path(__file__).parent / 'check-terminal'))
spec = importlib.util.spec_from_loader(loader.name, loader)
check = importlib.util.module_from_spec(spec)
loader.exec_module(check)
bundle = check.load_bundle()


class FrameTerminal:
    mode = 'marker'
    events = bundle['cache']
    def __init__(self):
        self.screen = Screen()
        self.draw(0)
    def draw(self, selected):
        self.screen.feed(b'\x1b[?25l\x1b[2J\x1b[H')
        for i, event in enumerate(self.events):
            prefix, suffix, style = '  ', '', ''
            if self.mode == 'counter': suffix = ' counter=' + str(selected if i < 2 else 0)
            elif self.mode == 'arbitrary': prefix = ('* ' if i == 0 else '  ') if selected == 0 else ('! ' if i == 0 else '? ' if i == 1 else '  ')
            elif self.mode == 'style': style = '\x1b[7m' if i == selected else ''
            else: prefix = '↪ ' if i == selected else '  '
            content = event['content']
            if self.mode == 'third-style-shift' and i == 2:
                n = 1 + selected
                content = '\x1b[1m' + content[:n] + '\x1b[22m' + content[n:]
            self.screen.feed((style + prefix + content + suffix + '\x1b[0m\r\n').encode())
    def send(self, key): self.draw(1 if key == b'j' or self.mode == 'no-return' else 0)
    def resize(self, rows, cols):
        self.screen.resize(rows, cols)
        self.screen.feed(b'x')
        if cols == 120: self.draw(0)


class FrameCase:
    mode = 'marker'
    events = bundle['cache']
    def __init__(self, *_):
        self.tty = FrameTerminal()
        self.tty.mode = self.mode
        self.tty.events = self.events
        self.tty.draw(0)
        self.relay = type('Audit', (), {'audit': lambda *_: None})()
    async def __aenter__(self): return self
    async def __aexit__(self, *_): pass
    async def ready(self, *_): pass
    async def finish(self): pass
    async def wait(self, predicate, label, timeout=3):
        if not predicate(): raise Failure(label)


class BodyTransferTests(unittest.IsolatedAsyncioTestCase):
    async def trial(self, mode, events=None):
        selected_bundle = dict(bundle, cache=events or bundle['cache'])
        FrameCase.mode = mode
        FrameCase.events = selected_bundle['cache']
        with patch.object(check, 'Case', FrameCase):
            await check.navigation(['never-executed'], Path('/never-written'), selected_bundle)
    async def test_counter_actual_navigation_rejected(self):
        with self.assertRaisesRegex(Failure, 'selection did not move'): await self.trial('counter')
    async def test_arbitrary_actual_navigation_rejected(self):
        with self.assertRaisesRegex(Failure, 'selection did not move'): await self.trial('arbitrary')
    async def test_marker_actual_transfer_and_return(self): await self.trial('marker')
    async def test_style_actual_transfer_and_return(self): await self.trial('style')
    async def test_body_return_required(self):
        with self.assertRaisesRegex(Failure, 'selection did not return'): await self.trial('no-return')

    async def test_third_body_cells_must_stay_exact(self):
        with self.assertRaisesRegex(Failure, 'selection did not move'):
            await self.trial('third-style-shift')
    async def test_unequal_signed_body_lengths(self):
        events = [bundle['cache'][0], bundle['cache'][2], bundle['reusedAfter']]
        self.assertNotEqual(len(events[0]['content']), len(events[1]['content']))
        for mode in ('marker', 'style'):
            await self.trial(mode, events)
        for mode in ('counter', 'arbitrary'):
            with self.assertRaisesRegex(Failure, 'selection did not move'):
                await self.trial(mode, events)


class Output:
    def __init__(self, fail=False): self.closed = False; self.fail = fail
    def close(self):
        self.closed = True
        if self.fail: raise OSError('capture close fault')


class Directory:
    def __init__(self, fail=None): self.fail = fail; self.output = Output(); self.name = ''
    def mkdir(self, **_): pass
    def __truediv__(self, name): self.name = name; return self
    def open(self, *_):
        if self.fail == 'open': raise OSError('capture open fault')
        return self.output
    def write_text(self, *_):
        if self.fail == 'command' and self.name == 'command.json': raise OSError('command write fault')


class TrackingRelay:
    def __init__(self, *_):
        self.started = self.closed = False
        self.url = 'ws://127.0.0.1:1'
        self.contacts = 0; self.events = []; self.errors = []; self.active = set()
    async def start(self): self.started = True
    async def close(self): self.closed = True


class CaseCleanupTests(unittest.IsolatedAsyncioTestCase):
    async def entry(self, fault):
        directory = Directory(fault)
        with patch.object(check, 'Relay', TrackingRelay):
            case = check.Case([], directory, Path('/unused'), bundle)
            with self.assertRaises(OSError): await case.__aenter__()
        self.assertTrue(case.relay.closed)
        if fault == 'command': self.assertTrue(directory.output.closed)
    async def test_capture_open_entry_cleanup(self): await self.entry('open')
    async def test_command_write_entry_cleanup(self): await self.entry('command')
    async def test_relay_close_failure_still_closes_capture(self):
        directory = Directory()
        with patch.object(check, 'Relay', TrackingRelay): case = check.Case([], directory, None, bundle)
        case.output = directory.output
        async def fail(): case.relay.closed = True; raise OSError('relay close fault')
        case.relay.close = fail
        with self.assertRaises(OSError): await case.__aexit__(None, None, None)
        self.assertTrue(case.output.closed)
    async def test_terminal_close_failure_still_attempts_all(self):
        directory = Directory()
        with patch.object(check, 'Relay', TrackingRelay): case = check.Case([], directory, None, bundle)
        case.output = directory.output
        class BadTerminal:
            child = None
            def close(self): raise OSError('terminal close fault')
        case.tty = BadTerminal()
        with self.assertRaises(OSError): await case.__aexit__(None, None, None)
        self.assertTrue(case.relay.closed)
        self.assertTrue(case.output.closed)
    async def test_terminal_wait_failure_still_closes_fds(self):
        tty = Terminal.__new__(Terminal)
        class Child:
            pid = 123
            returncode = None
            def wait(self, **_): raise OSError('wait fault')
        tty.child = Child(); tty.master = 1001; tty.slave = 1002
        tty._reaped = False; tty._ownership_lost = False; tty.exit_status = None
        with patch('terminal_pty.os.waitid', return_value=None), patch('terminal_pty.os.killpg'), patch('terminal_pty.os.close') as close:
            with self.assertRaises(OSError): tty.close()
        self.assertEqual([1001,1002], [call.args[0] for call in close.call_args_list])
    async def test_first_fd_close_failure_still_closes_second(self):
        tty = Terminal.__new__(Terminal); tty.child = None; tty.master = 1001; tty.slave = 1002
        with patch('terminal_pty.os.close', side_effect=[OSError('fd fault'), None]) as close:
            with self.assertRaises(OSError): tty.close()
        self.assertEqual([1001,1002], [call.args[0] for call in close.call_args_list])

    async def test_all_case_closers_attempted_when_each_fails(self):
        directory = Directory()
        with patch.object(check, 'Relay', TrackingRelay): case = check.Case([], directory, None, bundle)
        case.output = Output(fail=True)
        class BadTerminal:
            child = None
            closed = False
            def close(self): self.closed = True; raise OSError('terminal fault')
        case.tty = BadTerminal()
        async def fail(): case.relay.closed = True; raise OSError('relay fault')
        case.relay.close = fail
        with self.assertRaises(BaseExceptionGroup) as caught: await case.__aexit__(None, None, None)
        self.assertTrue(case.tty.closed and case.relay.closed and case.output.closed)
        self.assertEqual(3, len(caught.exception.exceptions))

    async def test_entry_original_and_cleanup_errors_preserved(self):
        directory = Directory('command'); directory.output.fail = True
        with patch.object(check, 'Relay', TrackingRelay): case = check.Case([], directory, Path('/unused'), bundle)
        with self.assertRaises(BaseExceptionGroup) as caught: await case.__aenter__()
        self.assertTrue(case.relay.closed and directory.output.closed)
        self.assertIn('command write fault', str(caught.exception.exceptions[0]))

    async def test_relay_closers_independent(self):
        class Server:
            waited = False
            def close(self): raise OSError('server close fault')
            async def wait_closed(self): self.waited = True
        class Writer:
            def __init__(self, fail): self.closed = False; self.fail = fail
            def close(self):
                self.closed = True
                if self.fail: raise OSError('writer close fault')
            def is_closing(self): return self.closed
            async def wait_closed(self): self.waited = True
        relay = Relay('author'); relay.server = Server()
        first, second = Writer(True), Writer(False)
        relay.active = {first, second}
        task = asyncio.create_task(asyncio.sleep(100))
        relay.tasks = {task}
        with self.assertRaises(BaseExceptionGroup) as caught: await relay.close()
        self.assertCountEqual([str(error) for error in caught.exception.exceptions],
                              ['server close fault', 'writer close fault'])
        self.assertTrue(relay.server.waited and first.closed and second.closed and task.done())
        self.assertTrue(first.waited and second.waited)

    async def test_server_wait_follows_handler_cancellation(self):
        task = asyncio.create_task(asyncio.sleep(100))
        class Server:
            def close(self): pass
            async def wait_closed(self):
                if not task.done(): raise AssertionError('handler not retired before server wait')
        relay = Relay('author'); relay.server = Server(); relay.tasks = {task}
        await relay.close()
        self.assertTrue(task.done())

    async def test_connection_owned_before_handler_first_turn(self):
        class Writer:
            closed = waited = False
            def close(self): self.closed = True
            def is_closing(self): return self.closed
            async def wait_closed(self): self.waited = True
        relay = Relay('author'); writer = Writer()
        relay.connected(None, writer)
        self.assertIn(writer, relay.active)
        self.assertEqual(1, relay.contacts)
        await relay.close()
        self.assertTrue(writer.closed and writer.waited)
        self.assertFalse(relay.active)
        self.assertTrue(all(task.done() for task in relay.tasks))


class CompletionTests(unittest.IsolatedAsyncioTestCase):
    def case(self, tail=b'final bytes', status=0, polls=(None, 0)):
        import os
        from types import SimpleNamespace
        read, write = os.pipe()
        self.addCleanup(os.close, read)
        self.addCleanup(os.close, write)
        os.set_blocking(read, False)
        screen = Screen()
        values = iter(polls)
        class Child:
            returncode = None
            queued = False
            def poll(self):
                value = next(values, status)
                if value is not None:
                    self.returncode = value
                    if not self.queued:
                        os.write(write, tail)
                        self.queued = True
                return value
        class Tty:
            master = read
            slave = -1
            before = ['saved attrs']
            eof = False
            child = Child()
            exit_status = None
            def poll_exit(self):
                self.exit_status = self.child.poll()
                return self.exit_status
            def pump(self, _):
                if __import__('select').select([read], [], [], 0)[0]:
                    screen.feed(os.read(read, 65536))
            def send(self, data): self.sent = data
        tty = Tty(); tty.screen = screen
        case = check.Case([], Path('/unused'), None, bundle)
        case.tty = tty
        case.relay = SimpleNamespace(errors=[], active=set())
        return case

    async def test_completion_between_polls_drains_final_bytes(self):
        case = self.case()
        with patch.object(check.termios, 'tcgetattr', return_value=case.tty.before):
            await case.finish(quit_key=False)
        self.assertEqual(case.tty.child.returncode, 0)
        self.assertIn('final bytes', case.tty.screen.text())

    async def test_completion_between_polls_preserves_bidi_failure(self):
        case = self.case(tail='prefix\u202esuffix'.encode())
        with patch.object(check.termios, 'tcgetattr', return_value=case.tty.before):
            with self.assertRaisesRegex(Failure, 'bidi'):
                await case.finish(quit_key=False)

    async def test_live_wait_still_rejects_premature_exit(self):
        case = self.case(polls=(0,))
        with self.assertRaisesRegex(Failure, 'unexpected process exit'):
            await case.wait(lambda: False, 'live note')

    async def test_completion_checks_exit_status(self):
        case = self.case(status=1, polls=(None, 1))
        with self.assertRaisesRegex(Failure, 'unexpected exit status'):
            await case.finish(quit_key=False)

    async def test_completion_checks_termios(self):
        case = self.case()
        with patch.object(check.termios, 'tcgetattr', return_value=['changed attrs']):
            with self.assertRaisesRegex(Failure, 'termios not restored'):
                await case.finish(quit_key=False)

    async def test_completion_checks_final_terminal_modes(self):
        case = self.case(tail=b'\x1b[?25l')
        with patch.object(check.termios, 'tcgetattr', return_value=case.tty.before):
            with self.assertRaisesRegex(Failure, 'modes'):
                await case.finish(quit_key=False)

    async def test_completion_checks_relay_errors(self):
        case = self.case()
        case.relay.errors.append('scripted relay fault')
        with self.assertRaisesRegex(Failure, 'relay validation'):
            await case.finish(quit_key=False)

    async def test_completion_deadline_kept(self):
        from types import SimpleNamespace
        from unittest.mock import Mock
        case = self.case(status=None, polls=(None,))
        with patch.object(check, 'time', SimpleNamespace(monotonic=Mock(side_effect=[0, 4]))):
            with self.assertRaisesRegex(Failure, 'bounded process exit: deadline'):
                await case.finish(quit_key=False)

    async def test_completion_checks_relay_retirement(self):
        from types import SimpleNamespace
        from unittest.mock import Mock
        case = self.case(polls=(0,))
        case.relay.active.add('unretired')
        with patch.object(check.termios, 'tcgetattr', return_value=case.tty.before), patch.object(
                check, 'time', SimpleNamespace(monotonic=Mock(side_effect=[0, 0, 3]))):
            with self.assertRaisesRegex(Failure, 'relay connection survives exit'):
                await case.finish(quit_key=False)

    async def test_quit_requires_running_child(self):
        case = self.case(polls=(0,))
        with self.assertRaisesRegex(Failure, 'process exited before quit'):
            await case.finish()

    async def test_ordinary_quit_still_drains_tail(self):
        case = self.case()
        with patch.object(check.termios, 'tcgetattr', return_value=case.tty.before):
            await case.finish()
        self.assertEqual(case.tty.sent, b'q')
        self.assertIn('final bytes', case.tty.screen.text())
