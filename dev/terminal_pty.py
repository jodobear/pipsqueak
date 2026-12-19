"""Linux owned controlling-PTY process driver. No app imports."""
import copy
import errno
import fcntl
import os
import pty
import select
import signal
import struct
import subprocess
import termios
import time
from terminal_vt import Screen, Failure, require


class Terminal:
    def __init__(self, argv, rows=28, cols=120, output_limit=4 * 1024 * 1024, capture=None):
        self.master, self.slave = pty.openpty()
        self.child = None
        self.screen = Screen(rows, cols)
        self.output_limit = output_limit
        self.total = 0
        self.capture = capture
        self.raw = bytearray()
        self.eof = False
        self.before = copy.deepcopy(termios.tcgetattr(self.slave))
        self.resize(rows, cols)
        env = dict(os.environ, TERM='xterm-256color', LC_ALL='C.UTF-8')
        def setup():
            os.setsid()
            fcntl.ioctl(0, termios.TIOCSCTTY, 0)
        try:
            self.child = subprocess.Popen(argv, stdin=self.slave, stdout=self.slave,
                                          stderr=self.slave, env=env, preexec_fn=setup,
                                          close_fds=True)
            os.set_blocking(self.master, False)
        except BaseException:
            self.close()
            raise

    def resize(self, rows, cols):
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack('HHHH', rows, cols, 0, 0))
        self.screen.resize(rows, cols)

    def send(self, data):
        require(os.write(self.master, data) == len(data), 'short PTY input write')

    def pump(self, seconds=0.05):
        if select.select([self.master], [], [], seconds)[0]:
            try:
                data = os.read(self.master, 65536)
            except OSError as exc:
                if exc.errno != errno.EIO:
                    raise
                data = b''
            self.eof = not data
            self.total += len(data)
            require(self.total <= self.output_limit, 'output limit exceeded')
            self.raw.extend(data)
            if self.capture is not None:
                self.capture.write(data)
                self.capture.flush()
            self.screen.feed(data)

    def until(self, predicate, seconds=3):
        deadline = time.monotonic() + seconds
        while not predicate():
            require(time.monotonic() < deadline, 'observable result deadline')
            require(not self.eof, 'unexpected PTY EOF')
            self.pump(min(0.05, max(0, deadline - time.monotonic())))

    def wait_exit(self, seconds=3, expected=0):
        self.until(lambda: self.child.poll() is not None, seconds)
        # Parent retains slave to compare termios. Drain available bytes, not EOF.
        while select.select([self.master], [], [], 0)[0]:
            self.pump(0)
            if self.eof: break
        require(self.child.returncode == expected, 'unexpected exit status')
        require(termios.tcgetattr(self.slave) == self.before, 'termios not restored')
        self.screen.finish()

    def close(self):
        errors = []
        if self.child is not None:
            try: os.killpg(self.child.pid, signal.SIGKILL)
            except ProcessLookupError: pass
            except BaseException as error: errors.append(error)
            try: self.child.wait(timeout=2)
            except BaseException as error: errors.append(error)
        for name in ('master', 'slave'):
            fd = getattr(self, name, None)
            if fd is not None:
                try: os.close(fd)
                except BaseException as error: errors.append(error)
                else: setattr(self, name, None)
        if len(errors) == 1: raise errors[0]
        if errors: raise BaseExceptionGroup('PTY cleanup failed', errors)

    def __enter__(self): return self
    def __exit__(self, *_): self.close()

