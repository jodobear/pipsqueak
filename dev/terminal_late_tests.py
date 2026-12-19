"""Queued protocol shutdown regressions. Real asyncio Server/protocol, inert transport."""
import asyncio
import inspect
import unittest
from unittest.mock import patch
from terminal_relay import Relay


class LateCallbackTests(unittest.IsolatedAsyncioTestCase):
    async def test_shutdown_during_handler_retirement_keeps_close_waiter(self):
        relay = Relay('author')
        relay.gate.set()
        waiting = asyncio.Event()
        closed = asyncio.get_running_loop().create_future()

        class Writer:
            def close(self): pass
            def is_closing(self): return True
            async def wait_closed(self):
                waiting.set()
                await closed

        with patch('terminal_relay.WebSocket.handshake', side_effect=ConnectionResetError):
            relay.connected(None, Writer())
            await asyncio.wait_for(waiting.wait(), 1)
            shutdown = asyncio.create_task(relay.close())
            # Let cleanup cancel any remaining handler before transport retirement.
            await asyncio.sleep(0)
            await asyncio.sleep(0)
            if not closed.done():
                closed.set_result(None)
            await asyncio.wait_for(shutdown, 3)
        self.assertFalse(closed.cancelled())
        self.assertFalse(relay.active or relay.tasks or relay.retiring)

    async def test_queued_connection_made_first_close_retires(self):
        loop = asyncio.get_running_loop()
        relay = Relay('author')
        relay.server = asyncio.base_events.Server(loop, [], None, None, 100, None)
        reader = asyncio.StreamReader()
        protocol = asyncio.StreamReaderProtocol(reader, relay.connected)
        class Transport(asyncio.Transport):
            closed = False
            def get_extra_info(self, name, default=None): return default
            def is_closing(self): return self.closed
            def close(self):
                if self.closed: return
                self.closed = True
                def retire():
                    protocol.connection_lost(None)
                    relay.server._detach(*args)
                loop.call_soon(retire)
        transport = Transport()
        # Python 3.12 tracks a count. 3.13 tracks individual transports.
        args = (transport,) if inspect.signature(relay.server._attach).parameters else ()
        relay.server._attach(*args)
        loop.call_soon(protocol.connection_made, transport)
        with patch.object(relay, 'accept', side_effect=AssertionError('late normal handler started')) as accept:
            # Exactly one close. No rescue, retries, sleeps or second teardown call.
            await asyncio.wait_for(relay.close(), 3)
            accept.assert_not_called()
        self.assertTrue(transport.closed)
        self.assertFalse(relay.server.is_serving())
        self.assertFalse(relay.server.sockets)
        self.assertFalse(relay.active)
        self.assertFalse(relay.tasks)
        self.assertFalse(relay.retiring)
        self.assertEqual(1, relay.contacts)

    async def test_listener_close_itself_dispatches_late_writer(self):
        relay = Relay('author')
        class Writer:
            closed = waited = False
            def close(self): self.closed = True
            def is_closing(self): return self.closed
            async def wait_closed(self): self.waited = True
        writer = Writer()
        class Server:
            stopped = waited = False
            def close(self):
                self.stopped = True
                relay.connected(None, writer)
            async def wait_closed(self): self.waited = True
        server = Server(); relay.server = server
        with patch.object(relay, 'accept', side_effect=AssertionError('late normal handler started')):
            await asyncio.wait_for(relay.close(), 3)
        self.assertTrue(server.stopped and server.waited and writer.closed and writer.waited)
        self.assertFalse(relay.active or relay.tasks or relay.retiring)

    async def test_late_close_error_keeps_other_resource_attempts(self):
        relay = Relay('author')
        class Writer:
            closed = waited = False
            def close(self): self.closed = True; raise OSError('late close fault')
            def is_closing(self): return self.closed
            async def wait_closed(self): self.waited = True
        writer = Writer()
        class Server:
            waited = False
            def close(self): relay.connected(None, writer)
            async def wait_closed(self): self.waited = True
        server = Server(); relay.server = server
        with self.assertRaises(OSError): await relay.close()
        self.assertTrue(server.waited and writer.closed and writer.waited)
        self.assertFalse(relay.tasks or relay.retiring)
