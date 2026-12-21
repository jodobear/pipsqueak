"""Run an inert PTY fixture over a private socket, including the frozen controls."""
import asyncio
import runpy
import sys
from unittest.mock import patch


if __name__ == '__main__':
    socket_path = sys.argv[1]
    sys.argv = sys.argv[2:]

    async def connect(host, port):
        if (host, port) != ('127.0.0.1', 0):
            raise ValueError('unexpected inert peer endpoint')
        return await asyncio.open_unix_connection(socket_path)

    with patch.object(asyncio, 'open_connection', connect):
        runpy.run_path(sys.argv[0], run_name='__main__')
