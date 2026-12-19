"""Inert PTY child for test-driver controls. Never imports or executes app code."""
import os
import signal
import sys
import termios
import tty

mode = sys.argv[1]
if mode == 'exit-bad':
    sys.exit(7)
if mode == 'flood':
    while True:
        os.write(1, b'x' * 4096)
old = termios.tcgetattr(0)
tty.setraw(0)
os.write(1, b'\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H')

def draw(*_):
    rows, cols = os.get_terminal_size(1).lines, os.get_terminal_size(1).columns
    text = 'nothing' if mode == 'missing-text' else ('cache proof text' if cols >= 40 else 'narrow')
    os.write(1, b'\x1b[2J\x1b[H' + text.encode())

signal.signal(signal.SIGWINCH, draw)
draw()
if mode == 'osc': os.write(1, b'\x1b]52;c;dGVzdA==\x07')
if mode == 'truncated':
    os.write(1, b'\x1b[')
    termios.tcsetattr(0, termios.TCSANOW, old)
    sys.exit(0)
while True:
    key = os.read(0, 1)
    if key == b'q' and mode != 'hang':
        break
if mode != 'bad-modes': os.write(1, b'\x1b[?25h\x1b[?1049l')
if mode != 'bad-termios': termios.tcsetattr(0, termios.TCSANOW, old)
