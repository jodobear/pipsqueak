"""Final transcript checks and teardown faults for combined history acceptance."""
import copy
import json
from terminal_vt import require, Failure


def receipt(peer):
    return dict(events=peer.events, contacts=peer.contacts, errors=peer.errors,
                active=len(peer.active), tasks=len(peer.tasks))


async def close_peers(entries, body=None, write=None):
    """Attempt all closes before any evidence write; retain every failure."""
    errors = []
    for peer, _ in entries:
        try:
            await peer.close()
        except BaseException as error:
            errors.append(error)
    for peer, path in entries:
        try:
            text = json.dumps(receipt(peer), indent=2) + '\n'
            if write is None:
                path.write_text(text)
            else:
                write(path, text)
        except BaseException as error:
            errors.append(error)
    if errors:
        raise BaseExceptionGroup('history body and cleanup failures',
                                 ([body] if body is not None else []) + errors)


async def controls():
    for close_fail in (False, True):
        for write_fail in (False, True):
            for body_fail in (False, True):
                calls = []
                close_error, write_error = RuntimeError('close'), OSError('write')
                body = RuntimeError('body') if body_fail else None
                class Peer:
                    events, errors, active, tasks = [], [], set(), set()
                    contacts = 1
                    def __init__(self, index): self.index = index
                    async def close(self):
                        calls.append(('close', self.index))
                        if close_fail and self.index == 0: raise close_error
                def write(path, text):
                    calls.append(('write', path))
                    if write_fail and path == 0: raise write_error
                expected = ([body] if body is not None else []) + ([close_error] if close_fail else []) + ([write_error] if write_fail else [])
                try:
                    try:
                        if body is not None: raise body
                    finally:
                        await close_peers([(Peer(i), i) for i in range(3)], body, write)
                except BaseExceptionGroup as error:
                    require(list(error.exceptions) == expected, 'lost body/teardown failure')
                except RuntimeError as error:
                    require(not close_fail and not write_fail and error is body, 'lost body failure')
                else:
                    require(not expected, 'cleanup failure suppressed')
                require(calls == [('close', i) for i in range(3)] + [('write', i) for i in range(3)],
                        'cleanup skipped peer or wrote before all closes')


def check(peers, terminal, bundle):
    for peer, count in zip(peers, (2, 1, 0), strict=True):
        require(peer['contacts'] == count and not peer['active'] and not peer.get('errors')
                and not peer.get('tasks') and not peer.get('retiring'), 'final contact or cleanup')
    root = bundle['root']
    t = root['created_at']
    for peer, bounds in zip(peers[:2], (((t-5, t+5), (t-5, t)), ((t, t),)), strict=True):
        history = []
        for direction, row in peer['events']:
            if direction != 'in' or row[0] != 'REQ': continue
            require(len(row) == 3, 'extra final filter')
            if 'since' in row[2]: history.append(row[2])
        expected = [dict(authors=[bundle['author']], kinds=[1], limit=1, since=a, until=b)
                    for a, b in bounds]
        require(json.dumps(history, sort_keys=True, allow_nan=False) ==
                json.dumps(expected, sort_keys=True, allow_nan=False), 'incorrect final history scope')
    bad = [b'I2_STALE_CLOSED_MUST_NOT_RENDER', b'I2_INVALID_REPLY_MUST_NOT_RENDER',
           bundle['thread']['events']['late']['content'].encode()]
    bad += [b'X6_PROFILE_' + word + b'_MUST_NOT_RENDER' for word in (b'STALE', b'INVALID', b'LATE')]
    require(b'X6_PROFILE_FIRST' in terminal and b'profile metadata unreadable' in terminal
            and not any(token in terminal for token in bad), 'stale or incomplete final capture')


def postdrain(out, bundle):
    peers = [json.loads((out / path).read_text()) for path in
             ('sibling.json', 'pty/relay.json', 'pty/sentinel.json')]
    terminal = (out / 'pty/terminal.bin').read_bytes()
    check(peers, terminal, bundle)
    def reject(changed, raw, reason):
        try: check(changed, raw, bundle)
        except Failure as error:
            require(str(error) == reason, 'unexpected final checker rejection')
        else: require(False, 'final checker accepted altered evidence')
    for index in range(3):
        for field, value in [('contacts', peers[index]['contacts'] + 1), ('active', 1),
                             ('tasks', 1), ('errors', ['fault'])]:
            changed = copy.deepcopy(peers)
            changed[index][field] = value
            reject(changed, terminal, 'final contact or cleanup')
    for index in range(2):
        for extra in (False, True):
            changed = copy.deepcopy(peers)
            row = next(row for direction, row in changed[index]['events']
                       if direction == 'in' and row[0] == 'REQ' and 'since' in row[2])
            if extra: row.append({})
            else: row[2]['until'] += 1
            reject(changed, terminal, 'extra final filter' if extra else 'incorrect final history scope')
    for index in range(2):
        for field in ('kinds', 'limit', 'since', 'until'):
            for scalar in (True, '1', 1.0):
                changed = copy.deepcopy(peers)
                row = next(row for direction, row in changed[index]['events']
                           if direction == 'in' and row[0] == 'REQ' and 'since' in row[2])
                value = row[2][field]
                if isinstance(scalar, float):
                    scalar = float(value[0] if field == 'kinds' else value)
                row[2][field] = [scalar] if field == 'kinds' else scalar
                reject(changed, terminal, 'incorrect final history scope')
    bad = [b'I2_STALE_CLOSED_MUST_NOT_RENDER', b'I2_INVALID_REPLY_MUST_NOT_RENDER',
           bundle['thread']['events']['late']['content'].encode()]
    bad += [b'X6_PROFILE_' + word + b'_MUST_NOT_RENDER' for word in (b'STALE', b'INVALID', b'LATE')]
    for token in bad: reject(peers, terminal + token, 'stale or incomplete final capture')
    reject(peers, terminal.replace(b'X6_PROFILE_FIRST', b''), 'stale or incomplete final capture')
