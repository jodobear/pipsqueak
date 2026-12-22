"""Fixed-size visible-row acceptance, independent of the Rust renderer."""
from terminal_vt import require


def last_row_ready(screen):
    footer = 'j/k ↑/↓ move · Enter replies · Esc feed · g newest · q quit · v full · [/] pages · a author · h history'
    return screen.row_text(screen.grid[-1]).rstrip() == footer[:screen.cols - 1].rstrip()


def full_note_ready(screen):
    footer = 'Full note · J/K scroll · v/b/Esc back · q quit'
    return screen.row_text(screen.grid[-1]).rstrip() == footer[:screen.cols - 1].rstrip()


def status_ready(screen, status):
    return last_row_ready(screen) and ('Status: ' + status) in screen.text()


def warning_ready(screen, prefix):
    return last_row_ready(screen) and any(line.startswith(prefix) for line in screen.text().splitlines())


def feed_rows(event, relay):
    return [
        'Applecider / verified feed',
        f"1 notes  ·  0 new  ·  1/1 · selected {event['id'][:12]}",
        f"> by {event['pubkey'][:12]}  ·  unix {event['created_at']}",
        '  ' + event['content'],
        '',
        *([''] * 21),
        f'Status: live eose {relay} Some(Eose)',
        'j/k ↑/↓ move · Enter replies · Esc feed · g newest · q quit · v full · [/] pages · a author · h history',
    ]


def verified_feed(screen, event, relay):
    require((screen.cols, screen.rows) == (120, 28), 'layout requires 120x28')
    actual = [screen.row_text(row).rstrip() for row in screen.grid]
    require(actual == feed_rows(event, relay), 'complete visible feed rows differ')
    require(dict(screen.grid[2][0].style).get('7'), 'selected row lacks reverse style')


def narrow_root(screen, event):
    require((screen.cols, screen.rows) == (13, 8), 'layout requires 13x8')
    require(event['content'] == 'I1_THREAD_ROOT selected thread', 'unexpected narrow fixture')
    expected = ['Applecider /', '1 notes  ·', f"> by {event['pubkey'][:7]}",
                '  I1_THREAD_', '  ROOT selec', '! unresolved', 'Small termin',
                'j/k ↑/↓ move']
    require([screen.row_text(row).rstrip() for row in screen.grid] == expected,
            'complete narrow rows differ')
    require(dict(screen.grid[2][0].style).get('7'), 'narrow selection lacks reverse style')
