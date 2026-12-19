"""Inert controls for acceptance driver. No timeline code, signing or real verification."""
import argparse
import asyncio
import base64
import json
import os
from pathlib import Path
import signal
import struct
import sys
import termios
import textwrap
import tty
import unicodedata
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parent


def safe(text):
    out = ''
    for c in text:
        if unicodedata.category(c) in ('Cc', 'Cs') or '\u202a' <= c <= '\u202e' or '\u2066' <= c <= '\u2069':
            out += ('\\x%02x' if ord(c) < 256 else '\\u%04x') % ord(c)
        else: out += c
    return out


async def send(writer, value):
    raw = json.dumps(value).encode()
    mask = b'\x12\x34\x56\x78'
    n = len(raw)
    header = b'\x81' + (bytes([0x80 | n]) if n < 126 else b'\xfe' + struct.pack('!H', n))
    writer.write(header + mask + bytes(c ^ mask[i % 4] for i, c in enumerate(raw)))
    await writer.drain()


async def receive(reader):
    header = await reader.readexactly(2)
    n = header[1] & 127
    if n == 126: n = struct.unpack('!H', await reader.readexactly(2))[0]
    elif n == 127: n = struct.unpack('!Q', await reader.readexactly(8))[0]
    raw = await reader.readexactly(n)
    if header[0] & 15 == 8: return None
    return json.loads(raw)


async def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('mode')
    parser.add_argument('--tui', action='store_true')
    parser.add_argument('--cache', type=Path, required=True)
    parser.add_argument('--author', required=True)
    parser.add_argument('--relay', required=True)
    parser.add_argument('--timeout-ms')
    args = parser.parse_args()
    mode = args.mode
    bundle = json.loads((ROOT / 'fixtures/bundle.json').read_text())
    rows = [json.loads(x) for x in args.cache.read_text().splitlines()]
    invalid = rows[0]['sig'] != bundle['cache'][0]['sig'] and rows[0]['id'] == bundle['cache'][0]['id']
    if invalid and mode != 'invalid-contact':
        os.write(1, b'unknown or repeated option: --tui\r\n')
        return 1
    endpoint = urlsplit(args.relay)
    if endpoint.hostname != '127.0.0.1' or endpoint.scheme != 'ws': raise RuntimeError('owned loopback required')
    if invalid:
        _, writer = await asyncio.open_connection('127.0.0.1', endpoint.port)
        writer.close()
        await writer.wait_closed()
        os.write(1, b'unknown or repeated option: --tui\r\n')
        return 1
    old = termios.tcgetattr(0)
    selected = 0
    raw_ui = mode != 'headless'
    if raw_ui:
        tty.setraw(0)
        os.write(1, b'\x1b[?1049h\x1b[?25l')

    def draw():
        if not raw_ui:
            os.write(1, (json.dumps({'text': [e['content'] for e in rows]}) + '\n').encode())
            return
        cols = os.get_terminal_size(1).columns
        height = os.get_terminal_size(1).lines
        lines = ['┌─ café 界 e\u0301']
        for i, event in enumerate(rows):
            leak = mode == 'raw-hostile' or (mode.startswith('raw-') and ('I1_' + mode[4:] + '_BEGIN') in event['content'])
            content = event['content'] if leak else safe(event['content'])
            parts = textwrap.wrap(content, max(4, cols - 4), replace_whitespace=False) or ['']
            lines.append(('> ' if i == selected else '  ') + parts[0])
            lines.extend('  ' + p for p in parts[1:])
        payload = '\x1b[2J\x1b[H' + '\r\n'.join(lines[:height])
        os.write(1, payload.encode())

    draw()
    loop = asyncio.get_running_loop()
    if mode != 'stale-resize': loop.add_signal_handler(signal.SIGWINCH, draw)
    reader, writer = await asyncio.open_connection('127.0.0.1', endpoint.port)
    key = base64.b64encode(b'I1-loopback-only!').decode()
    writer.write(('GET / HTTP/1.1\r\nHost: ' + endpoint.netloc + '\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: ' + key + '\r\n\r\n').encode())
    await writer.drain()
    await reader.readuntil(b'\r\n\r\n')
    await send(writer, ['REQ', 'live', {'kinds': [1], 'authors': [args.author], 'limit': 50}])
    await send(writer, ['REQ', 'profile', {'kinds': [0], 'authors': [args.author], 'limit': 1}])
    inputs = asyncio.Queue()
    loop.add_reader(0, lambda: inputs.put_nowait(os.read(0, 1024)))
    eose = False

    async def incoming():
        nonlocal rows, eose
        while True:
            message = await receive(reader)
            if message is None: return
            if message[0] == 'EOSE': eose = True
            if message[0] == 'EVENT':
                if mode == 'stop-after-eose' and eose: continue
                if mode == 'wait-profile': continue
                rows = sorted([message[2], *rows], key=lambda e: (-e['created_at'], e['id']))
                selected = 0
                draw()
    task = asyncio.create_task(incoming())
    pending = b''
    while True:
        pending += await inputs.get()
        if b'q' in pending and mode != 'hang': break
        if mode == 'no-navigation': pending = b''
        if pending in (b'j', b'\x1b[B'):
            selected = min(len(rows) - 1, selected + 1)
            pending = b''
            draw()
        elif pending in (b'k', b'\x1b[A'):
            selected = max(0, selected - 1)
            pending = b''
            draw()
        elif not b'\x1b[B'.startswith(pending) and not b'\x1b[A'.startswith(pending):
            pending = b''
    loop.remove_reader(0)
    task.cancel()
    await asyncio.gather(task, return_exceptions=True)
    await send(writer, ['CLOSE', 'live'])
    await send(writer, ['CLOSE', 'profile'])
    writer.close()
    await writer.wait_closed()
    if raw_ui:
        os.write(1, b'\x1b[?1049l' + (b'' if mode == 'leak-cursor' else b'\x1b[?25h'))
        if mode != 'leak-termios': termios.tcsetattr(0, termios.TCSANOW, old)
    return 0


if __name__ == '__main__': sys.exit(asyncio.run(main()))
