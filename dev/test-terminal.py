"""Independent driver tests. Inert processes and private Unix sockets or owned loopback."""
import asyncio
import hashlib
import importlib.machinery
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import shutil
import unittest
from unittest.mock import patch
sys.dont_write_bytecode = True
from terminal_vt import Cell, Failure, Screen
from terminal_pty import Terminal
from terminal_relay import WebSocket, Relay, validate_request, strict_object

ROOT = Path(__file__).resolve().parent
loader = importlib.machinery.SourceFileLoader('check_terminal', str(ROOT / 'check-terminal'))
spec = importlib.util.spec_from_loader(loader.name, loader)
check = importlib.util.module_from_spec(spec)
loader.exec_module(check)


class ProcessTests(unittest.IsolatedAsyncioTestCase):
    unix_peer = False

    async def run_in_temp(self, command_builder, cases, arrows=False):
        # Every run owns its temp dir. No pre-existing checkout evidence dir needed.
        # Keep pathname sockets short even with a deep runner temp directory.
        with tempfile.TemporaryDirectory(prefix='i1-terminal-v3-', dir='/tmp' if self.unix_peer else None) as name:
            directory = Path(name)
            command = [sys.executable, '-B']
            peer = command_builder(directory)
            if self.unix_peer:
                socket_path = str(directory / 'relay.sock')

                class UnixRelay(Relay):
                    async def start(self):
                        self.server = await asyncio.start_unix_server(self.connected, socket_path)
                        self.url = 'ws://127.0.0.1:0'  # Sentinel for the inert peer adapter.
                        return self

                command.extend([str(ROOT / 'terminal_unix_peer.py'), socket_path])
                with patch.object(check, 'Relay', UnixRelay):
                    result = await check.run(command + peer, directory / 'run', cases, arrows)
            else:
                result = await check.run(command + peer, directory / 'run', cases, arrows)
            for path in directory.rglob('process.json'):
                process = json.loads(path.read_text())
                self.assertTrue(process['reaped'])
                with self.assertRaises(ProcessLookupError): os.kill(process['pid'], 0)
        self.assertFalse(directory.exists(), 'synthetic run left temp artifacts')
        return result

    async def run_case(self, mode='good', cases=('navigation', 'hostile', 'invalid', 'live'), arrows=False):
        return await self.run_in_temp(lambda _: [str(ROOT / 'terminal_inert_peer.py'), mode], cases, arrows)

    async def run_parent(self, name, case):
        def prepare(directory):
            shutil.copyfile(ROOT / 'controls' / name, directory / 'peer.py')
            (directory / 'fixtures').mkdir()
            shutil.copyfile(ROOT / 'fixtures/bundle.json', directory / 'fixtures/bundle.json')
            return [str(directory / 'peer.py'), 'good']
        return (await self.run_in_temp(prepare, (case,)))[0]

    async def test_good_all_cases(self):
        result = await self.run_case()
        self.assertTrue(all(x['passed'] for x in result), result)

    async def test_good_arrow_navigation(self):
        self.assertTrue((await self.run_case(cases=('navigation',), arrows=True))[0]['passed'])

    async def test_plain_headless_text_cannot_pass(self):
        row = (await self.run_case('headless', ('navigation',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('active TUI', row['reason'])

    async def test_ignored_navigation_detected(self):
        row = (await self.run_case('no-navigation', ('navigation',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('selection', row['reason'])

    async def test_stale_resize_detected(self):
        row = (await self.run_case('stale-resize', ('navigation',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('repaint', row['reason'])

    async def test_raw_hostile_detected(self):
        result = await self.run_case('raw-hostile', ('hostile',))
        self.assertFalse(result[0]['passed'])
        self.assertIn('forbidden', result[0]['reason'])

    async def test_contact_before_invalid_detected(self):
        row = (await self.run_case('invalid-contact', ('invalid',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('contacted relay', row['reason'])

    async def test_post_eose_loss_detected(self):
        row = (await self.run_case('stop-after-eose', ('live',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('post-EOSE', row['reason'])

    async def test_profile_barrier_detected(self):
        row = (await self.run_case('wait-profile', ('live',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('post-EOSE', row['reason'])

    async def test_termios_leak_detected(self):
        row = (await self.run_case('leak-termios', ('navigation',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('termios', row['reason'])

    async def test_cursor_leak_detected(self):
        row = (await self.run_case('leak-cursor', ('navigation',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('modes', row['reason'])

    async def test_hang_killed_reaped(self):
        row = (await self.run_case('hang', ('navigation',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('exit', row['reason'])

    async def test_legal_csi_hostile_process_detected(self):
        row = (await self.run_case('raw-CSI_ERASE', ('hostile',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('cache content', row['reason'])

    async def test_raw_c0_process_detected(self):
        row = (await self.run_case('raw-C0', ('hostile',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('control', row['reason'])

    async def test_raw_c1_process_detected(self):
        row = (await self.run_case('raw-C1', ('hostile',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('control', row['reason'])

    async def test_raw_bidi_process_detected(self):
        row = (await self.run_case('raw-BIDI', ('hostile',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('bidi', row['reason'])

    async def test_parent_wrong_diagnostic_regression(self):
        row = await self.run_parent('wrong-diagnostic.py', 'invalid')
        self.assertFalse(row['passed'])
        self.assertIn('unrelated invalid-cache diagnostic', row['reason'])

    async def test_parent_same_id_regression(self):
        row = await self.run_parent('same-id.py', 'live')
        self.assertFalse(row['passed'])
        self.assertIn('subscription ID reused', row['reason'])

    async def test_parent_missing_limit_regression(self):
        row = await self.run_parent('missing-limit.py', 'live')
        self.assertFalse(row['passed'])
        self.assertIn('filter fields', row['reason'])

    async def test_baseline_cache_error_positive(self):
        row = (await self.run_case('invalid-baseline', ('invalid',)))[0]
        self.assertTrue(row['passed'], row)

    async def test_invalid_cache_failure_classes(self):
        faults = {
            'invalid-unknown': 'unrelated invalid-cache diagnostic',
            'invalid-missing': 'unrelated invalid-cache diagnostic',
            'invalid-panic-one': 'unrelated invalid-cache diagnostic',
            'invalid-panic': 'unexpected exit status',
            'invalid-signal': 'unexpected exit status',
            'invalid-zero': 'unexpected exit status',
            'invalid-silence': 'missing human-readable',
            'invalid-generic': 'missing human-readable',
            'invalid-no-cache': 'missing human-readable',
        }
        for mode, reason in faults.items():
            with self.subTest(mode=mode):
                row = (await self.run_case(mode, ('invalid',)))[0]
                self.assertFalse(row['passed'])
                self.assertIn(reason, row['reason'])

    async def test_exact_filter_and_id_fault_processes(self):
        faults = {
            'same-id': 'subscription ID reused',
            'missing-limit': 'filter fields',
            'missing-profile-limit': 'filter fields',
            'bool-profile-limit': 'limit/type',
            'bool-kind': 'kind scope/type',
            'float-kind': 'kind scope/type',
            'float-limit': 'limit/type',
            'wrong-limit': 'limit/type',
            'profile-limit-50': 'limit/type',
            'extra-since': 'filter fields',
            'extra-until': 'filter fields',
            'numeric-id': 'invalid subscription ID',
            'bool-id': 'invalid subscription ID',
            'empty-id': 'invalid subscription ID',
            'long-id': 'invalid subscription ID',
            'list-id': 'invalid subscription ID',
            'multi-filter': 'one filter',
            'extra-author': 'author scope/type',
            'duplicate-kind': 'duplicate subscription kind',
        }
        for mode, reason in faults.items():
            with self.subTest(mode=mode):
                row = (await self.run_case(mode, ('live',)))[0]
                self.assertFalse(row['passed'])
                self.assertIn(reason, row['reason'])

    async def test_metadata_selection_positive_variants(self):
        for mode in ('metadata-good', 'metadata-highlight', 'metadata-other-glyph'):
            with self.subTest(mode=mode):
                row = (await self.run_case(mode, ('navigation',)))[0]
                self.assertTrue(row['passed'], row)

    async def test_visible_cursor_selection_preserved(self):
        row = (await self.run_case('cursor-only', ('navigation',)))[0]
        self.assertTrue(row['passed'], row)

    async def test_metadata_false_movement_rejected(self):
        for mode in ('metadata-stuck', 'metadata-wrong-row', 'metadata-counter', 'metadata-time-only',
                     'metadata-unrelated', 'metadata-false-decoration', 'metadata-detached', 'metadata-wrong-timestamp', 'metadata-third-changes'):
            with self.subTest(mode=mode):
                row = (await self.run_case(mode, ('navigation',)))[0]
                self.assertFalse(row['passed'])
                self.assertIn('selection did not move', row['reason'])

    async def test_metadata_return_must_be_observed(self):
        row = (await self.run_case('metadata-no-return', ('navigation',)))[0]
        self.assertFalse(row['passed'])
        self.assertIn('selection did not return', row['reason'])

    async def test_body_process_transfer_controls(self):
        row = (await self.run_case('body-style', ('navigation',)))[0]
        self.assertTrue(row['passed'], row)
        for mode, reason in (('body-counter', 'selection did not move'), ('body-arbitrary', 'selection did not move'), ('body-no-return', 'selection did not return')):
            with self.subTest(mode=mode):
                row = (await self.run_case(mode, ('navigation',)))[0]
                self.assertFalse(row['passed'])
                self.assertIn(reason, row['reason'])


class ScreenTests(unittest.TestCase):
    def test_unicode_and_styles_split(self):
        screen = Screen()
        raw = '\x1b[?1049h\x1b[31m┌ café 界 e\u0301\x1b[0m'.encode()
        for b in raw: screen.feed(bytes([b]))
        self.assertIn('café 界 e\u0301', screen.text())
        self.assertEqual(31, dict(screen.grid[0][0].style)['fg'])
        self.assertTrue(any(c.text == '' for c in screen.grid[0]))

    def test_concealed_text_not_visible(self):
        screen = Screen()
        screen.feed(b'visible\x1b[8mhidden\x1b[28m readable')
        self.assertNotIn('hidden', screen.text())
        self.assertIn('readable', screen.text())
        with self.assertRaises(Failure): screen.token('hidden')

    def test_resize_invalidates_cells(self):
        screen = Screen()
        screen.feed(b'stale expected cached text')
        screen.resize(28, 120)
        self.assertNotIn('cached', screen.text())
        self.assertFalse(screen.drawn_after_resize)
        screen.feed(b'new')
        self.assertTrue(screen.drawn_after_resize)

    def test_current_screen_not_past_output(self):
        screen = Screen()
        screen.feed(b'cache\x1b[2J\x1b[Hother')
        self.assertNotIn('cache', screen.text())

    def test_fragmented_controls_refused(self):
        for raw in (b'\x1b]52;c;a\x07', b'\x1bPq\x1b\\', b'\x1b_x\x1b\\',
                    b'\x1b[6n', b'\x1b[8;50;200t', b'\x07', b'\x00', '\u009b2J'.encode(), '\u202e'.encode()):
            with self.subTest(raw=raw):
                screen = Screen()
                with self.assertRaises(Failure):
                    for byte in raw: screen.feed(bytes([byte]))

    def test_legal_csi_injection_loses_prefix(self):
        screen = Screen()
        screen.feed(b'BEGIN\x1b[2J\x1b[1;1Hattack END')
        self.assertNotIn('BEGIN', screen.text())

    def test_truncated_escape_and_mode_leak(self):
        screen = Screen()
        screen.feed(b'\x1b[')
        with self.assertRaises(Failure): screen.finish()
        screen = Screen()
        screen.feed(b'\x1b[?25l')
        with self.assertRaises(Failure): screen.finish()

    def test_alternate_restores_primary(self):
        screen = Screen()
        screen.feed(b'primary\x1b[?1049hother\x1b[?1049l')
        self.assertTrue(screen.text().startswith('primary'))
        screen.finish()

    def test_restore_sgr_normalizes_style(self):
        screen = Screen()
        screen.feed(b'\x1b[7ma\x1b[27mb\x1b[38;2;1;2;3mc\x1b[0md')
        self.assertEqual((), screen.grid[0][1].style)
        self.assertEqual((), screen.grid[0][3].style)

    def test_fixture_hashes_and_thread_markers(self):
        b = check.load_bundle()
        self.assertEqual(3, len(b['cache']))
        self.assertEqual(9, len(b['malicious']))
        self.assertEqual(b['root']['pubkey'], b['reply']['pubkey'])
        markers = {tuple(tag[:4]) for tag in b['reply']['tags'] if tag[0] == 'e'}
        self.assertIn(('e', b['root']['id'], '', 'root'), markers)
        self.assertIn(('e', b['root']['id'], '', 'reply'), markers)
        self.assertNotEqual(b['root']['id'], b['unrelated']['id'])


class CleanupTests(unittest.TestCase):
    def peer(self, mode):
        return [sys.executable, '-B', str(ROOT / 'terminal_inert_lowlevel.py'), mode]

    def test_spawn_failure_no_fd_leak(self):
        before = len(list(Path('/proc/self/fd').iterdir()))
        with self.assertRaises(FileNotFoundError): Terminal(['/no/such/i1-command'])
        self.assertEqual(before, len(list(Path('/proc/self/fd').iterdir())))

    def test_observer_exception_reaps(self):
        with self.assertRaises(ValueError):
            with Terminal(self.peer('hang')) as tty:
                proc = tty.child
                raise ValueError('observer')
        self.assertIsNotNone(proc.poll())
        with self.assertRaises(ProcessLookupError): os.kill(proc.pid, 0)

    def test_output_flood_bounded(self):
        with Terminal(self.peer('flood'), output_limit=1024) as tty:
            with self.assertRaisesRegex(Failure, 'output limit'): tty.until(lambda: False)

    def test_nonzero_exit(self):
        with Terminal(self.peer('exit-bad')) as tty:
            with self.assertRaisesRegex(Failure, 'exit status'): tty.wait_exit()

    def test_missing_text(self):
        with Terminal(self.peer('missing-text')) as tty:
            with self.assertRaisesRegex(Failure, 'deadline'):
                tty.until(lambda: 'cache proof text' in tty.screen.text(), 0.15)


class ProtocolTests(unittest.IsolatedAsyncioTestCase):
    def ws(self, raw):
        class Writer:
            def __init__(self): self.data = b''
            def write(self, value): self.data += value
            async def drain(self): pass
        reader = asyncio.StreamReader()
        for b in raw: reader.feed_data(bytes([b]))
        reader.feed_eof()
        return WebSocket(reader, Writer())

    def frame(self, raw, opcode=1, fin=True):
        mask = b'ABCD'
        return bytes([(128 if fin else 0) | opcode, 128 | len(raw)]) + mask + bytes(c ^ mask[i % 4] for i, c in enumerate(raw))

    async def test_masked_fragment_and_ping(self):
        ws = self.ws(self.frame(b'hel', fin=False) + self.frame(b'ping', 9) + self.frame(b'lo', 0))
        self.assertEqual('hello', await ws.receive())
        self.assertTrue(ws.writer.data.startswith(b'\x8a'))

    async def test_unmasked_refused(self):
        with self.assertRaisesRegex(Failure, 'mask'): await self.ws(b'\x81\x01x').receive()

    async def test_oversized_refused_before_body(self):
        import struct
        with self.assertRaisesRegex(Failure, 'bound'):
            await self.ws(b'\x81\xff' + struct.pack('!Q', 1048577)).receive()


class VerdictTests(unittest.TestCase):
    def test_metadata_transfer_requires_swap_and_fixed_third(self):
        self.assertTrue(check.metadata_moved(('selected', 'plain', 'plain'), ('plain', 'selected', 'plain')))
        for after in (('selected', 'plain', 'plain'), ('plain', 'plain', 'selected'),
                      ('counter1', 'counter2', 'plain'), ('plain', 'selected', 'changed')):
            self.assertFalse(check.metadata_moved(('selected', 'plain', 'plain'), after))
        self.assertFalse(check.metadata_moved(None, ('plain', 'selected', 'plain')))

    def test_metadata_association_uses_signed_timestamps(self):
        events = check.load_bundle()['cache']
        for iso in (False, True):
            screen = Screen()
            payload = ''
            for event in events:
                label = check.timestamp_labels(event)[1 if iso else 0]
                payload += event['pubkey'][:12] + ' ' + label + '\r\n' + event['content'] + '\r\n'
            screen.feed(payload.encode())
            self.assertIsNotNone(check.metadata_witness(screen, events))
            screen.grid[0] = screen.grid[2][:]
            self.assertIsNone(check.metadata_witness(screen, events))

    def wide_feed(self, events, selected=0):
        screen = Screen(28, 121)
        def put(row, column, text, reverse=False):
            for char in text:
                screen.grid[row][column] = Cell(char, (('7', True),) if reverse else ())
                column += 1
        put(0, 0, 'Pipsqueak / verified feed')
        put(1, 0, 'selected ' + events[selected]['id'][:12])
        put(27, 0, check.FEED_HELP[120])
        for row in range(2, 26):
            put(row, 0, {2: 'FEEDS', 4: 'g newest'}.get(row, '').ljust(18) + '│ ')
        for index, event in enumerate(events):
            row = 2 + 5 * index
            marker = '> ' if index == selected else '  '
            put(row, 20, marker + 'by ' + event['pubkey'][:12] + '  ·  unix ' + str(event['created_at']), index == selected)
            for part in range(3):
                put(row + part + 1, 22, event['content'][part * 98:(part + 1) * 98])
        return screen

    def test_wide_metadata_swap_rejects_sidebar_and_wrong_offset(self):
        events = check.load_bundle()['cache']
        before = check.metadata_witness(self.wide_feed(events), events)
        after = check.metadata_witness(self.wide_feed(events, 1), events)
        self.assertTrue(check.metadata_moved(before, after))
        for column, char in [(0, 'X'), (18, ' '), (20, '>')]:
            screen = self.wide_feed(events)
            if column == 20:
                screen.grid[2][0] = Cell('F', (('7', True),))
            else:
                screen.grid[2][column] = Cell(char)
            self.assertIsNone(check.metadata_witness(screen, events))
            self.assertIsNone(check.body_witness(screen, events))
        self.assertTrue(check.metadata_moved(before, check.metadata_witness(self.wide_feed(events, 1), events)))

    def test_hostile_token_wrap_stays_inside_its_signed_card(self):
        events = [dict(event) for event in check.load_bundle()['cache']]
        events[0]['content'] = 'BEGIN' + 'x' * 92 + 'SUFFIX'
        attack = dict(prefix='BEGIN', suffix='SUFFIX')
        def accepted(screen):
            return check.hostile_repaint(screen, events[0], events[1], attack)
        self.assertTrue(accepted(self.wide_feed(events)))
        screen = self.wide_feed(events)
        screen.grid[3][119] = Cell('X')
        self.assertFalse(accepted(screen), 'missing split token cell')
        screen = self.wide_feed(events)
        screen.grid[3], screen.grid[4] = screen.grid[4], screen.grid[3]
        self.assertFalse(accepted(screen), 'wrong body order')
        screen = self.wide_feed(events)
        screen.grid[4][22:27] = [Cell() for _ in range(5)]
        for index, char in enumerate('SUFFIX'):
            screen.grid[9][22 + index] = Cell(char)
        self.assertFalse(accepted(screen), 'suffix borrowed from guard card')
        screen = self.wide_feed(events)
        for index, char in enumerate('SUFFIX'):
            screen.grid[4][index] = Cell(char)
        self.assertFalse(accepted(screen), 'body token in sidebar')
        for kind in ('header', 'footer'):
            screen = self.wide_feed(events)
            for index, char in enumerate('SUFFIX'):
                screen.grid[4][index] = Cell(char)
            row = 0 if kind == 'header' else 27
            screen.grid[row] = [Cell() for _ in range(121)]
            for index, char in enumerate('Broken app header' if kind == 'header' else 'Full note'):
                screen.grid[row][index] = Cell(char)
            self.assertFalse(accepted(screen), 'malformed app frame borrowed sidebar token')
        self.assertTrue(accepted(self.wide_feed(events)))

    def test_cache_error_wording(self):
        for text in ('pipsqueak: cache line 1: verification failed: bad signature',
                     'invalid cache signature', 'Cache signature verification failed',
                     'failed to verify cache line 1', 'cache: invalid signature'):
            with self.subTest(text=text): check.require_cache_verification_error(text)

    def test_wrong_diagnostics_rejected(self):
        for text in ('', 'unknown or repeated option: --tui', 'usage: --cache FILE',
                     'cache: No such file or directory (os error 2)', 'cache error',
                     'signature verification failed', 'cache verification succeeded',
                     'thread main panicked: cache verification failed',
                     'unknown option --tui; cache verification failed'):
            with self.subTest(text=text):
                with self.assertRaises(Failure): check.require_cache_verification_error(text)

    def test_exact_typed_requests(self):
        for kind, limit in ((0, 1), (1, 50)):
            self.assertEqual(('sub', kind), validate_request(
                ['REQ', 'sub', {'authors': ['author'], 'kinds': [kind], 'limit': limit}], 'author'))
        for kind, limit in ((True, 50), (False, 1), (1.0, 50), (0.0, 1), (0, True), (1, 50.0)):
            with self.subTest(kind=kind, limit=limit):
                with self.assertRaises(Failure): validate_request(
                    ['REQ', 'sub', {'authors': ['author'], 'kinds': [kind], 'limit': limit}], 'author')

    def test_duplicate_json_fields_rejected(self):
        with self.assertRaises(Failure):
            json.loads('{"limit":1,"limit":50}', object_pairs_hook=strict_object)

    def test_audit_rechecks_distinct_ids_and_exact_filters(self):
        relay = Relay('author')
        relay.contacts = 1
        relay.requests = [(None, ['REQ', 'same', {'authors': ['author'], 'kinds': [1], 'limit': 50}]),
                          (None, ['REQ', 'same', {'authors': ['author'], 'kinds': [0], 'limit': 1}])]
        with self.assertRaisesRegex(Failure, 'ID reused'): relay.audit('author')
        relay.requests[1][1][1] = 'different'
        relay.audit('author')
        del relay.requests[0][1][2]['limit']
        with self.assertRaisesRegex(Failure, 'filter fields'): relay.audit('author')


from terminal_regressions import BodyTransferTests, CaseCleanupTests, CompletionTests
from terminal_late_tests import LateCallbackTests
from terminal_ownership_tests import OwnershipTests

if __name__ == '__main__':
    if sys.argv[1:2] == ['--unix-peer']:
        ProcessTests.unix_peer = True
        del sys.argv[1]
    unittest.main(verbosity=2)
