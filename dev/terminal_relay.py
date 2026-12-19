"""Bounded owned-loopback fixture peer. RFC6455 framing reused from e1_helper.py."""
import asyncio
import base64
import hashlib
import json
import struct
from terminal_vt import Failure, require


class WebSocket:
    """Minimal RFC 6455 server. Masked text, continuation, ping, close support."""
    def __init__(self, reader, writer):
        self.reader, self.writer = reader, writer

    async def handshake(self):
        request = await self.reader.readuntil(b'\r\n\r\n')
        lines = request.decode('ascii').split('\r\n')
        headers = dict(line.split(':', 1) for line in lines[1:] if ':' in line)
        headers = {key.lower(): value.strip() for key, value in headers.items()}
        key = headers['sec-websocket-key']
        # RFC 6455 handshake, hashlib implementation. No Nostr crypto here.
        accept = base64.b64encode(hashlib.sha1((key + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').encode()).digest())
        self.writer.write(b'HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ' + accept + b'\r\n\r\n')
        await self.writer.drain()

    async def frame(self, payload, opcode=1):
        payload = payload.encode() if isinstance(payload, str) else payload
        n = len(payload)
        header = bytes([0x80 | opcode])
        header += bytes([n]) if n < 126 else (b'\x7e' + struct.pack('!H', n) if n < 65536 else b'\x7f' + struct.pack('!Q', n))
        self.writer.write(header + payload)
        await self.writer.drain()

    async def send(self, value):
        await self.frame(json.dumps(value, separators=(',', ':')))

    async def receive(self):
        pieces = bytearray()
        while True:
            h = await self.reader.readexactly(2)
            fin, opcode, masked, n = bool(h[0] & 128), h[0] & 15, bool(h[1] & 128), h[1] & 127
            require(not h[0] & 0x70, 'WS reserved bits set without negotiated extension')
            require(masked, 'client WS frame lacks mask')
            if n == 126:
                n = struct.unpack('!H', await self.reader.readexactly(2))[0]
            elif n == 127:
                n = struct.unpack('!Q', await self.reader.readexactly(8))[0]
            require(n <= 1048576, 'WS frame exceeds evaluator bound')
            mask = await self.reader.readexactly(4)
            data = await self.reader.readexactly(n)
            data = bytes(value ^ mask[i % 4] for i, value in enumerate(data))
            if opcode == 8:
                await self.frame(data, 8)
                return None
            if opcode == 9:
                await self.frame(data, 10)
                continue
            if opcode == 10:
                continue
            require(opcode in (0, 1), f'unexpected WS opcode {opcode}')
            pieces.extend(data)
            require(len(pieces) <= 1048576, 'WS message exceeds evaluator bound')
            if fin:
                return pieces.decode('utf-8')



def validate_request(message, author):
    """One exact public baseline filter; bool/float never stand in for JSON integers."""
    require(type(message) is list and len(message) == 3 and message[0] == 'REQ',
            'REQ must contain one filter')
    ident, query = message[1:]
    require(type(ident) is str and 1 <= len(ident) <= 64, 'invalid subscription ID')
    require(type(query) is dict and set(query) == {'authors', 'kinds', 'limit'},
            'filter fields must be exactly authors/kinds/limit')
    authors, kinds, limit = query['authors'], query['kinds'], query['limit']
    require(type(authors) is list and len(authors) == 1 and
            type(authors[0]) is str and authors[0] == author, 'author scope/type differs')
    require(type(kinds) is list and len(kinds) == 1 and
            type(kinds[0]) is int and kinds[0] in (0, 1), 'kind scope/type differs')
    kind = kinds[0]
    require(type(limit) is int and limit == {0: 1, 1: 50}[kind], 'filter limit/type differs')
    return ident, kind


def strict_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, 'duplicate JSON object key')
        result[key] = value
    return result

class Relay:
    def __init__(self, author):
        self.author = author
        self.server = None
        self.tasks = set()
        self.retiring = {}
        self.closing = False
        self.active = set()
        self.contacts = 0
        self.contacted = asyncio.Event()
        self.requests = []
        self.closes = []
        self.errors = []
        self.events = []
        self.gate = asyncio.Event()

    async def start(self):
        self.server = await asyncio.start_server(self.connected, '127.0.0.1', 0)
        self.url = 'ws://127.0.0.1:' + str(self.server.sockets[0].getsockname()[1])
        return self

    def connected(self, reader, writer):
        # Own transport before scheduling handler. Cleanup may precede its first turn.
        self.active.add(writer)
        self.contacts += 1
        self.contacted.set()
        if self.closing:
            errors = []
            try: writer.close()
            except BaseException as error: errors.append(error)
            task = asyncio.create_task(self.retire_late(writer, errors))
            self.retiring[task] = writer
            return
        task = asyncio.create_task(self.accept(reader, writer))
        self.tasks.add(task)
        task.add_done_callback(self.tasks.discard)

    async def retire_late(self, writer, errors):
        # Keep completed tasks owned until close() observes their result.
        try: await asyncio.wait_for(writer.wait_closed(), 2)
        except ConnectionError: pass
        except BaseException as error: errors.append(error)
        if writer.is_closing(): self.active.discard(writer)
        else: errors.append(Failure('late writer did not close'))
        if len(errors) == 1: raise errors[0]
        if errors: raise BaseExceptionGroup('late writer cleanup failed', errors)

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
                require(isinstance(msg, list) and len(msg) >= 2, 'bad relay message')
                self.events.append(('in', msg))
                if msg[0] == 'REQ':
                    ident, kind = validate_request(msg, self.author)
                    require(all(previous[1] != ident for _, previous in self.requests),
                            'subscription ID reused')
                    require(all(previous[2]['kinds'][0] != kind for _, previous in self.requests),
                            'duplicate subscription kind')
                    self.requests.append((ws, msg))
                elif msg[0] == 'CLOSE':
                    require(len(msg) == 2 and type(msg[1]) is str and
                            any(previous[1] == msg[1] for _, previous in self.requests),
                            'CLOSE for invalid/unknown subscription')
                    self.closes.append(msg[1])
                else: require(False, 'unexpected relay command')
        except (asyncio.IncompleteReadError, ConnectionError):
            pass
        except asyncio.CancelledError:
            raise
        except Exception as exc:
            self.errors.append(str(exc) if isinstance(exc, Failure) else type(exc).__name__)
        finally:
            writer.close()
            try: await writer.wait_closed()
            except ConnectionError: pass
            self.active.discard(writer)
            self.tasks.discard(task)

    def subscription(self, kind):
        values = [(ws, msg[1]) for ws, msg in self.requests if msg[2].get('kinds') == [kind]]
        return values[0] if values else None

    def ready(self):
        return all(self.subscription(kind) for kind in (0, 1))

    async def send(self, kind, command, *args):
        require(self.subscription(kind) is not None, 'missing exact subscription')
        ws, ident = self.subscription(kind)
        msg = [command, ident, *args]
        self.events.append(('out', msg))
        await asyncio.wait_for(ws.send(msg), 2)

    def audit(self, author):
        require(not self.errors, 'relay handler failure')
        require(self.contacts == 1, 'unexpected connection/reconnect count')
        require(len(self.requests) == 2, 'expected independent live/profile requests')
        require(author == self.author, 'audit author differs')
        validated = [validate_request(msg, author) for _, msg in self.requests]
        require(len({ident for ident, _ in validated}) == 2, 'subscription ID reused')
        require({kind for _, kind in validated} == {0, 1}, 'missing independent live/profile requests')
        require(not self.active, 'connection survives app exit')

    async def close(self):
        self.closing = True
        errors = []
        if self.server is not None:
            try: self.server.close()
            except BaseException as error: errors.append(error)
        writers = list(self.active.difference(self.retiring.values()))
        for writer in writers:
            try: writer.close()
            except BaseException as error: errors.append(error)
        tasks = list(self.tasks)
        for task in tasks:
            try: task.cancel()
            except BaseException as error: errors.append(error)
        if tasks:
            try: await asyncio.wait_for(asyncio.gather(*tasks, return_exceptions=True), 2)
            except BaseException as error: errors.append(error)
        for writer in writers:
            if not hasattr(writer, 'wait_closed'): continue
            try: await asyncio.wait_for(writer.wait_closed(), 2)
            except ConnectionError: pass  # Peer reset still retires transport, as in accept().
            except BaseException as error: errors.append(error)
            else: self.active.discard(writer)
            if writer.is_closing(): self.active.discard(writer)
        if self.server is not None:
            try: await asyncio.wait_for(self.server.wait_closed(), 2)
            except BaseException as error: errors.append(error)
        # Listener shutdown can dispatch connection_made after the earlier snapshots.
        # Such callbacks close synchronously, never start accept(), and join here.
        try:
            async with asyncio.timeout(2):
                while self.retiring:
                    batch = list(self.retiring)
                    results = await asyncio.gather(*batch, return_exceptions=True)
                    for task in batch: self.retiring.pop(task, None)
                    errors.extend(result for result in results if isinstance(result, BaseException))
        except BaseException as error:
            errors.append(error)
            pending = list(self.retiring)
            for task in pending:
                try: task.cancel()
                except BaseException as cancel_error: errors.append(cancel_error)
            if pending:
                try: await asyncio.wait_for(asyncio.gather(*pending, return_exceptions=True), 2)
                except BaseException as join_error: errors.append(join_error)
            for task in pending:
                if task.done(): self.retiring.pop(task, None)
        if len(errors) == 1: raise errors[0]
        if errors: raise BaseExceptionGroup('relay cleanup failed', errors)
