"""Independent full-note selection and final process transcript acceptance."""
import copy
import json
from terminal_vt import Cell, Failure, Screen, require
from layout_oracle import reading_offset


def reverse_selected(screen):
    offset = reading_offset(screen)
    rows = [row for row in screen.grid if dict(row[offset].style).get('7')]
    require(not any(dict(cell.style).get('7') for row in screen.grid for cell in row[:offset]),
            'sidebar borrowed selected style')
    require(len(rows) == 1 and screen.row_text(rows[0])[offset:].startswith('>'),
            'selected metadata lacks independent reverse marker')


def final_capture(peer, sentinel, author, raw, forbidden):
    for record, count in ((peer, 1), (sentinel, 0)):
        require(type(record['contacts']) is int and record['contacts'] == count,
                'final scroll contact count')
        require(all(type(record[key]) is int and record[key] == 0
                    for key in ('active', 'tasks', 'retiring')), 'final scroll retirement')
        require(record.get('errors', []) == [], 'late scroll peer errors')
    requests = []
    ids, closes = set(), set()
    for direction, message in peer['events']:
        if direction != 'in': continue
        require(type(message) is list and len(message) >= 2, 'final scroll traffic shape')
        if message[0] == 'REQ':
            require(len(message) == 3 and type(message[1]) is str and message[1]
                    and message[1] not in ids, 'final scroll request shape')
            ids.add(message[1])
            requests.append(message[2])
        else:
            require(message[0] == 'CLOSE' and len(message) == 2 and message[1] in ids
                    and message[1] not in closes, 'final scroll unexpected command')
            closes.add(message[1])
    expected = [dict(authors=[author], kinds=[kind], limit=limit)
                for kind, limit in ((0, 1), (1, 50))]
    canonical = lambda queries: sorted(json.dumps(query, sort_keys=True, allow_nan=False)
                                       for query in queries)
    require(canonical(requests) == canonical(expected), 'final scroll request scope')
    require(not any(token.encode() in raw for token in forbidden), 'late scroll forbidden capture')


def controls():
    author = 'a' * 64
    peer = dict(contacts=1, active=0, tasks=0, retiring=0, errors=[], events=[
        ('in', ['REQ', 'feed', dict(authors=[author], kinds=[1], limit=50)]),
        ('in', ['REQ', 'profile', dict(authors=[author], kinds=[0], limit=1)])])
    sentinel = dict(contacts=0, active=0, tasks=0, retiring=0, errors=[])
    final_capture(peer, sentinel, author, b'healthy', ('FORBIDDEN',))
    count = 0
    def reject(p, s, raw=b'healthy'):
        nonlocal count
        try: final_capture(p, s, author, raw, ('FORBIDDEN',))
        except Failure: count += 1
        else: require(False, 'scroll checker accepted altered final evidence')
    for index in (0, 1):
        for field, value in [('contacts', 2), ('active', 1), ('tasks', 1), ('retiring', 1), ('errors', ['late'])]:
            changed = copy.deepcopy([peer, sentinel]);changed[index][field] = value
            reject(*changed)
    for query in (dict(authors=['b' * 64], kinds=[1], limit=50),
                  dict(authors=[author], kinds=[True], limit=50),
                  dict(authors=[author], kinds=[1], limit=50.0)):
        changed = copy.deepcopy(peer);changed['events'][0][1][2] = query
        reject(changed, sentinel)
    changed = copy.deepcopy(peer);changed['events'][0][1].append({});reject(changed, sentinel)
    changed = copy.deepcopy(peer);changed['events'].append(('in', ['EVENT', {}]));reject(changed, sentinel)
    reject(peer, sentinel, b'healthyFORBIDDEN')
    screen = Screen(8, 13)
    screen.grid[2][0] = Cell('>', (('7', True),))
    reverse_selected(screen)
    for cell in (Cell('>'), Cell('!', (('7', True),))):
        screen.grid[2][0] = cell
        try: reverse_selected(screen)
        except Failure: count += 1
        else: require(False, 'scroll checker accepted wrong selection style')
    return count
