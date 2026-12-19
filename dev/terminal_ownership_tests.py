"""Owned inert process groups only. Never signal a PGID after leader reap."""
import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import unittest
from unittest.mock import patch
from terminal_pty import Terminal
from terminal_vt import Failure


class OwnershipTests(unittest.TestCase):
    def command(self, code): return [sys.executable, '-B', '-c', code]

    def test_external_wait_never_signals_on_close_or_repeat(self):
        tty = Terminal(self.command('pass'))
        tty.child.wait(timeout=2)
        with patch('terminal_pty.os.killpg') as sent:
            for _ in range(2):
                with self.assertRaisesRegex(Failure, 'outside terminal ownership'): tty.close()
            sent.assert_not_called()
        self.assertIsNone(tty.master)
        self.assertIsNone(tty.slave)

    def test_external_waitpid_never_signals(self):
        tty = Terminal(self.command('pass'))
        os.waitpid(tty.child.pid, 0)
        with patch('terminal_pty.os.killpg') as sent:
            with self.assertRaisesRegex(Failure, 'outside terminal ownership'): tty.close()
            sent.assert_not_called()
        # External reap prevents subprocess from knowing status; no further signals.
        tty.child.wait(timeout=2)

    def test_nonreaping_observation_retains_leader_until_group_cleanup(self):
        tty = Terminal(self.command('pass'))
        try:
            tty.until(lambda: tty.poll_exit() is not None)
            self.assertEqual(tty.exit_status, 0)
            self.assertIsNone(tty.child.returncode)
            self.assertIsNotNone(os.waitid(os.P_PID, tty.child.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT))
            with patch('terminal_pty.os.killpg', wraps=os.killpg) as sent:
                tty.close()
                sent.assert_called_once_with(tty.child.pid, signal.SIGKILL)
                tty.close()
                self.assertEqual(sent.call_count, 1)
            self.assertEqual(tty.child.returncode, 0)
            with self.assertRaises(ChildProcessError): os.waitid(os.P_PID, tty.child.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT)
        finally: tty.close()

    def test_same_group_descendant_dies_after_healthy_or_failed_leader(self):
        code = """import os, signal, sys
ready_read, ready_write = os.pipe()
child = os.fork()
if child == 0:
    os.close(ready_read)
    signal.signal(signal.SIGHUP, signal.SIG_IGN)
    os.write(ready_write, b'R')
    os.close(ready_write)
    while True: signal.pause()
os.close(ready_write)
if os.read(ready_read, 1) != b'R': sys.exit(2)
os.close(ready_read)
os.write(1, (str(child) + '\\n').encode())
if sys.argv[1] == 'exit': sys.exit(0)
while True: signal.pause()
"""
        for mode in ('exit', 'hang', 'observer-error'):
            with self.subTest(mode=mode):
                tty = Terminal([*self.command(code), mode])
                pidfd = None
                try:
                    tty.until(lambda: b'\n' in tty.raw)
                    descendant = int(tty.raw.splitlines()[0].strip())
                    pidfd = os.pidfd_open(descendant)
                    self.assertFalse(select.select([pidfd], [], [], 0)[0])
                    if mode == 'exit':
                        tty.wait_exit()
                        self.assertFalse(select.select([pidfd], [], [], 0)[0], 'descendant died before cleanup witness')
                    if mode == 'observer-error':
                        with self.assertRaisesRegex(ValueError, 'observer'):
                            with tty: raise ValueError('observer')
                    else: tty.close()
                    self.assertTrue(select.select([pidfd], [], [], 2)[0], 'owned descendant survived group cleanup')
                    self.assertEqual(tty.child.returncode, 0 if mode == 'exit' else -signal.SIGKILL)
                finally:
                    tty.close()
                    if pidfd is not None: os.close(pidfd)

    def test_constructor_before_spawn_failure_closes_partial_resources(self):
        for target in ('terminal_pty.termios.tcgetattr', 'terminal_pty.fcntl.ioctl'):
            with self.subTest(target=target):
                before = len(list(Path('/proc/self/fd').iterdir()))
                with patch(target, side_effect=OSError('setup fault')):
                    with self.assertRaisesRegex(OSError, 'setup fault'): Terminal(self.command('pass'))
                self.assertEqual(before, len(list(Path('/proc/self/fd').iterdir())))

    def test_constructor_after_spawn_failure_reaps_owned_child(self):
        before = len(list(Path('/proc/self/fd').iterdir()))
        spawned = []
        original = subprocess.Popen
        def spawn(*args, **kwargs):
            child = original(*args, **kwargs); spawned.append(child); return child
        with patch('terminal_pty.subprocess.Popen', side_effect=spawn), patch('terminal_pty.os.set_blocking', side_effect=OSError('post-spawn fault')):
            with self.assertRaisesRegex(OSError, 'post-spawn fault'): Terminal(self.command('import signal; signal.pause()'))
        self.assertEqual(len(spawned), 1)
        self.assertIsNotNone(spawned[0].returncode)
        self.assertEqual(before, len(list(Path('/proc/self/fd').iterdir())))

    def test_wait_error_after_reap_never_resignals(self):
        tty = Terminal(self.command('import signal; signal.pause()'))
        original = tty.child.wait
        def reap_then_fail(**kwargs):
            original(**kwargs)
            raise OSError('after reap fault')
        with patch('terminal_pty.os.killpg', wraps=os.killpg) as sent, patch.object(tty.child, 'wait', side_effect=reap_then_fail):
            with self.assertRaisesRegex(OSError, 'after reap fault'): tty.close()
            tty.close()
            self.assertEqual(sent.call_count, 1)
        self.assertIsNone(tty.master)
        self.assertIsNone(tty.slave)

    def test_fd_close_error_consumes_descriptor_ownership(self):
        tty = Terminal.__new__(Terminal)
        tty.child = None; tty.master = 1001; tty.slave = 1002
        with patch('terminal_pty.os.close', side_effect=[OSError('close fault'), None]) as closed:
            with self.assertRaisesRegex(OSError, 'close fault'): tty.close()
            tty.close()
            self.assertEqual(closed.call_count, 2)

    def test_group_signal_error_still_reaps_and_never_resignals(self):
        tty = Terminal(self.command('pass'))
        tty.until(lambda: tty.poll_exit() is not None)
        with patch('terminal_pty.os.killpg', side_effect=PermissionError('signal fault')) as sent:
            with self.assertRaisesRegex(PermissionError, 'signal fault'): tty.close()
            tty.close()
            self.assertEqual(sent.call_count, 1)
        self.assertEqual(tty.child.returncode, 0)
        self.assertIsNone(tty.master)
        self.assertIsNone(tty.slave)
