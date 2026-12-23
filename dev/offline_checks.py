"""Independent saved-note order, selection and read-only process checks."""
import hashlib
from layout_oracle import reading_offset
import json
import os
import stat
from pathlib import Path
from scroll_checks import reverse_selected
from terminal_vt import require


def ordered(events, owner):
    rows = {}
    for event in events:
        require(type(event['kind']) is int and type(event['created_at']) is int
                and event['created_at'] >= 0, 'strict signed fixture scalar types')
        if event['kind'] != 1 or event['pubkey'] != owner:
            continue
        identity = event['id']
        require(type(identity) is str and len(identity) == 64
                and all(ch in '0123456789abcdef' for ch in identity), 'fixture identity')
        if identity in rows:
            require(json.dumps(event, sort_keys=True) == json.dumps(rows[identity], sort_keys=True),
                    'conflicting duplicate signed fixture')
        rows[identity] = event
    return sorted(rows.values(), key=lambda event: (-event['created_at'], event['id']))


def selected(screen, event):
    require('selected ' + event['id'][:12] in screen.row_text(screen.grid[1]),
            'offline selected identity differs')
    offset = reading_offset(screen)
    row, _ = screen.token(event['content'])
    require(row > 1 and dict(screen.grid[row - 1][offset].style).get('7')
            and screen.row_text(screen.grid[row - 1])[offset:].startswith('>'),
            'offline selection borrowed another row')
    metadata = screen.row_text(screen.grid[row - 1])[offset:].rstrip()
    require(metadata == '> by ' + event['pubkey'][:12] + '  ·  unix ' + str(event['created_at']),
            'offline selected author or timestamp differs')
    reverse_selected(screen)


def files(directory):
    result = {}
    for path in sorted(Path(directory).iterdir()):
        before = path.lstat()
        digest = None
        if stat.S_ISREG(before.st_mode):
            fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
            with os.fdopen(fd, 'rb') as stream:
                opened = os.fstat(stream.fileno())
                require(stat.S_ISREG(opened.st_mode)
                        and (opened.st_dev, opened.st_ino) == (before.st_dev, before.st_ino),
                        'fixture changed while opening observer')
                data = stream.read(16 * 1024 * 1024 + 1)
                require(len(data) <= 16 * 1024 * 1024, 'fixture observer byte bound')
                digest = hashlib.sha256(data).hexdigest()
        after = path.lstat()
        identity = lambda value: (value.st_dev, value.st_ino, value.st_mode, value.st_size,
                                  value.st_mtime_ns, value.st_ctime_ns)
        require(identity(before) == identity(after), 'fixture changed while observing')
        result[path.name] = dict(device=before.st_dev, inode=before.st_ino,
                                 mode=before.st_mode, size=before.st_size,
                                 modified=before.st_mtime_ns, changed=before.st_ctime_ns,
                                 sha256=digest)
    return result
