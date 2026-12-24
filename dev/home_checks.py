"""Independent wire, retained-order and frame checks for synthetic home peers."""
from layout_oracle import validated_reading_offset
from layout_oracle import FEED_HELP
HOME_HELP = {**FEED_HELP, 120: FEED_HELP[120] + ' · u author · r refresh',
             80: FEED_HELP[80] + ' u author r refresh'}
import json
import re
from terminal_vt import require
from scroll_checks import reverse_selected


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':'), allow_nan=False)


def request_role(message, owner, authors, roots, *, source=None, author=None, author_root=None):
    require(type(message) is list and len(message) == 3 and message[0] == 'REQ',
            'one filter per home request')
    require(type(message[1]) is str and 1 <= len(message[1]) <= 64,
            'bounded home subscription ID')
    query = message[2]
    require(type(query) is dict, 'home filter object')
    require(type(query.get('limit')) is int, 'integer home request limit')
    require(type(query.get('kinds')) is list and len(query['kinds']) == 1
            and type(query['kinds'][0]) is int, 'integer home request kind')
    if '#e' in query:
        require(set(query) == {'#e', 'kinds', 'limit'}, 'home thread fields')
        require(query['kinds'] == [1] and query['limit'] == 50, 'home thread kind/bound')
        require(type(query['#e']) is list and len(query['#e']) == 1
                and type(query['#e'][0]) is str, 'one verified thread root')
        root = query['#e'][0]
        if author is not None and author_root is not None and root == author_root:
            require(source == 0, 'author thread only on first home source')
            return 'author-thread:' + root
        require(root in roots, 'selected verified home root')
        return 'thread:' + root
    require(set(query) == {'authors', 'kinds', 'limit'}, 'home list/feed fields')
    require(type(query.get('authors')) is list
            and all(type(key) is str for key in query['authors']), 'home author vector')
    if canonical(query) == canonical(dict(authors=[owner], kinds=[3], limit=1)):
        return 'list'
    if author is not None and canonical(query) == canonical(dict(authors=[author], kinds=[1], limit=50)):
        require(source == 0, 'author follow only on first home source')
        return 'author'
    require(bool(authors), 'empty home list cannot grant note interest')
    require(canonical(query) == canonical(dict(authors=authors, kinds=[1], limit=50)),
            'exact frozen home feed scope')
    return 'feed'


def refresh_request_role(message, owner, authors, replacement_authors, roots, *,
                         expected, enabled, both_eose):
    scope = replacement_authors if expected == 'replacement' else authors
    actual = request_role(message, owner, scope, roots)
    if actual == 'list':
        require(expected in ('list', 'refused-list', 'retry-list') and enabled,
                'unsolicited home refresh list REQ')
    elif actual == 'feed':
        require(expected in ('feed', 'replacement') and enabled, 'unsolicited home feed REQ')
        require(expected != 'replacement' or both_eose, 'replacement REQ before both list EOSE')
    else:
        require(actual == expected and enabled, 'unsolicited home child REQ')
    return expected


REFRESH_CONNECTIONS = {'list': 1, 'feed': 2, 'thread': 2, 'refused-list': 3,
                       'retry-list': 4, 'replacement': 5}
REFRESH_FAILURE = re.compile(rb'\brefresh (?:failed|refused|expired)\b', re.I)


def check_refresh_connection(role, connection):
    require(connection == REFRESH_CONNECTIONS[role.split(':', 1)[0]],
            'wrong home refresh connection for ' + role)


def require_refresh_total(screen, count):
    summary = screen.row_text(screen.grid[1]).rstrip()
    match = re.fullmatch(
        r'(\d+) notes · \d+ new · \d+/(\d+) · selected [0-9a-f]{12}'
        r'(?: · retained (\d+)-(\d+) / (\d+))?', summary)
    require(match is not None, 'missing exact home refresh summary')
    require(tuple(map(int, match.groups()[:2])) == (count, count)
            and (match[3] is None or tuple(map(int, match.groups()[2:])) == (1, count, count)),
            'home refresh retained total differs')
    position = re.search(r' · (\d+)/(\d+) · selected ', summary)
    require(position is not None and 1 <= int(position[1]) <= count,
            'home refresh selected position differs')


def require_refresh_progress(screen, raw, anchor, new_count, *, body_row=None, position=None):
    completed_selection(screen, raw, anchor)
    summary = screen.row_text(screen.grid[1]).rstrip()
    match = re.match(r'^\d+ notes · (\d+) new · ', summary)
    require(match is not None and int(match[1]) == new_count,
            'refresh arrival count differs')
    if position is not None:
        observed = re.search(r' · (\d+)/\d+ · selected ', summary)
        require(observed is not None and int(observed[1]) == position, 'refresh selected position differs')
    if body_row is not None:
        require(screen.token(anchor['content'])[0] == body_row,
                'refresh moved the anchored selected row')


def require_no_refresh_failure(raw, after):
    require(not REFRESH_FAILURE.search(raw, after), 'refresh failed before held list refusal')


def refresh_failure_row(screen, raw, after=0):
    frame = raw.rfind(b'\x1b[H\x1b[2J')
    if frame < after:
        return False
    for row in range(screen.rows - 3, screen.rows - 1):
        text = screen.row_text(screen.grid[row]).rstrip().encode()
        rendered = f'\x1b[{row + 1};1H'.encode() + text + b'\x1b[0m'
        if REFRESH_FAILURE.search(text) and raw.find(rendered, frame) != -1:
            return True
    return False


def check_author_connection(role, connection, primary_connection, author_connection):
    if role == 'author':
        require(author_connection is not None and connection == author_connection
                and connection != primary_connection, 'author requires its fresh first-source connection')
    elif role.startswith('author-thread:'):
        require(primary_connection is not None and connection == primary_connection,
                'author thread requires the original first home feed connection')


def close_subscription(message, connection, roles, closes):
    require(type(message) is list and len(message) == 2 and message[0] == 'CLOSE'
            and type(message[1]) is str, 'malformed home CLOSE')
    key = (connection, message[1])
    require(key in roles, 'CLOSE without REQ on this home connection')
    require(key not in closes, 'duplicate CLOSE on this home connection')
    return key


def ordered(rows, authors):
    retained = {}
    for row in rows:
        require(type(row) is dict, 'fixture event object')
        if row.get('pubkey') not in authors or row.get('kind') != 1:
            continue
        require(type(row['kind']) is int and type(row.get('created_at')) is int
                and row['created_at'] >= 0, 'strict fixture note kind/time')
        identity = row.get('id')
        require(type(identity) is str and len(identity) == 64
                and all(ch in '0123456789abcdef' for ch in identity), 'fixture event ID')
        if identity in retained:
            require(canonical(retained[identity]) == canonical(row), 'conflicting duplicate fixture ID')
        retained[identity] = row
    return sorted(retained.values(), key=lambda event: (-event['created_at'], event['id']))


def selected(screen, event, narrow=False):
    offset = validated_reading_offset(screen)
    row, _ = screen.token(event['content'])
    require(row > 0 and dict(screen.grid[row - 1][offset].style).get('7')
            and screen.row_text(screen.grid[row - 1])[offset:].startswith('>'),
            'selected note lost its own reverse metadata row')
    if not narrow:
        require('selected ' + event['id'][:12] in screen.row_text(screen.grid[1]),
                'selected home ID differs')
    reverse_selected(screen)


def completed_selection(screen, raw, event):
    footer = screen.row_text(screen.grid[-1]).rstrip()
    end = f'\x1b[{screen.rows};1H{footer}\x1b[0m'.encode()
    require(not screen.pending and not screen.style and raw.endswith(end),
            'selected note frame is incomplete')
    selected(screen, event)


def visible_rows(screen, rows):
    require(len({event['content'] for event in rows}) == len(rows), 'unique fixture content')
    by_content = {event['content']: event for event in rows}
    visible = []
    offset = validated_reading_offset(screen)
    for index, cells in enumerate(screen.grid):
        metadata = screen.row_text(cells)[offset:].rstrip()
        if not re.match(r'^[ >]*by ', metadata):
            continue
        match = re.fullmatch(r'[ >]*by ([0-9a-f]{12})\s+·\s+unix ([0-9]+)', metadata)
        require(match is not None, 'complete exact metadata')
        require(index + 1 < len(screen.grid), 'metadata without content')
        content = screen.row_text(screen.grid[index + 1])[offset:].strip()
        require(content in by_content, 'ungranted or unknown visible note')
        event = by_content[content]
        require(match[1] == event['pubkey'][:12], 'home row author differs')
        require(match[2] == str(event['created_at']), 'home row timestamp differs')
        visible.append(event)
    require(bool(visible), 'no synthetic home content visible')
    require(len({event['id'] for event in visible}) == len(visible), 'duplicate visible note')
    expected = [event for event in rows if event['id'] in {row['id'] for row in visible}]
    require(visible == expected, 'visible home order differs')
    return visible
