"""Fixed-size visible-row acceptance, independent of the Rust renderer."""
from terminal_vt import require

FEED_HELP = {
    120: 'j/k ↑/↓ move · Enter replies · n nested · g newest · q quit · v full · [/] pages',
    80: 'q quit j/k move [/] pages t replies n nested g newest v full',
    20: 'q quit · j/k move',
    13: 'q quit · j/k',
    8: 'q quit',
    2: 'q',
}


THREAD_HELP = 'j/k ↑/↓ move · b/Esc back · g newest · q quit · v full'
SECONDARY_HELP = 'j/k ↑/↓ move · b/Esc back · Enter replies · n nested · g newest · q quit · v full · [/] pages'
AUTHOR_HELP = FEED_HELP[120] + ' · a author'
MANUAL_HELP = FEED_HELP[120] + ' · h history'


def last_row_ready(screen, expected=None):
    return screen.row_text(screen.grid[-1]).rstrip() == (expected or FEED_HELP.get(screen.cols))


def full_note_ready(screen):
    footer = 'Full note' if screen.cols == 13 else 'Full note · J/K scroll · v/b/Esc back · q quit'
    return screen.row_text(screen.grid[-1]).rstrip() == footer


def status_ready(screen, status, expected=None):
    return last_row_ready(screen, expected) and ('Status: ' + status) in screen.text()


def warning_ready(screen, prefix):
    return last_row_ready(screen) and any(line.startswith(prefix) for line in screen.text().splitlines())


def feed_rows(event, relay, cols, rows):
    return [
        'Applecider / verified feed',
        f"1 notes  ·  0 new  ·  1/1 · selected {event['id'][:12]}",
        f"> by {event['pubkey'][:12]}  ·  unix {event['created_at']}",
        '  ' + event['content'],
        '',
        *([''] * (rows - 7)),
        f'Status: live eose {relay}',
        FEED_HELP[cols],
    ]


def verified_feed(screen, event, relay, size=(120, 28)):
    require((screen.cols, screen.rows) == size, f'layout requires {size}')
    actual = [screen.row_text(row).rstrip() for row in screen.grid]
    require(actual == feed_rows(event, relay, *size), 'complete visible feed rows differ')
    require(dict(screen.grid[2][0].style).get('7'), 'selected row lacks reverse style')


def narrow_root(screen, event):
    require((screen.cols, screen.rows) == (13, 8), 'layout requires 13x8')
    require(event['content'] == 'I1_THREAD_ROOT selected thread', 'unexpected narrow fixture')
    expected = ['Applecider /', '1 notes  ·', f"> by {event['pubkey'][:7]}",
                '  I1_THREAD_', '  ROOT selec', '! unresolved', 'Retry limit',
                FEED_HELP[13]]
    require([screen.row_text(row).rstrip() for row in screen.grid] == expected,
            'complete narrow rows differ')
    require(dict(screen.grid[2][0].style).get('7'), 'narrow selection lacks reverse style')
