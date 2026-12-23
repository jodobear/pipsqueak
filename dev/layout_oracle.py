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


def reading_offset(screen):
    header = screen.row_text(screen.grid[0])
    footer = screen.row_text(screen.grid[-1])
    feed = any(header.startswith(prefix) for prefix in (
        'Pipsqueak / verified feed', 'Pipsqueak / secondary author',
        'Pipsqueak / home owner', 'Pipsqueak / offline owner'))
    return 20 if (screen.cols >= 120 and screen.rows >= 12 and feed
                  and not footer.startswith('Full note')
                  and not footer.startswith('Draft')) else 0


def validated_reading_offset(screen):
    offset = reading_offset(screen)
    if not offset:
        return 0
    secondary = screen.row_text(screen.grid[0]).startswith('Pipsqueak / secondary author')
    home = screen.row_text(screen.grid[0]).startswith('Pipsqueak / home owner')
    for index in range(2, screen.rows - 2):
        cells = screen.grid[index]
        text = screen.row_text(cells)
        if index == screen.rows - 3 and text.startswith('coverage '):
            continue
        labels = {2: {'FEEDS'}, 4: {'g primary newest' if secondary else
                                   'g home newest' if home else 'g newest'},
                  6: {'b back'} if secondary else {'', 'a author'}}
        require(text[:18].rstrip() in labels.get(index, {''}) and text[18:20] == '│ ',
                'literal sidebar or gutter differs')
        require(not any(dict(cell.style).get('7') for cell in cells[:20]),
                'sidebar borrowed reverse style')
    return offset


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
    result = [
        'Pipsqueak / verified feed',
        f"1 notes  ·  0 new  ·  1/1 · selected {event['id'][:12]}",
        f"> by {event['pubkey'][:12]}  ·  unix {event['created_at']}",
        '  ' + event['content'],
        '',
        *([''] * (rows - 7)),
        f'Status: live eose {relay}',
        FEED_HELP[cols],
    ]
    if cols >= 120 and rows >= 12:
        # Literal pane placement, independent of renderer helpers.
        for row in range(2, rows - 2):
            label = {2: 'FEEDS', 4: 'g newest'}.get(row, '')
            result[row] = (label.ljust(18) + '│ ' + result[row]).rstrip()
    return result


def verified_feed(screen, event, relay, size=(120, 28)):
    require((screen.cols, screen.rows) == size, f'layout requires {size}')
    actual = [screen.row_text(row).rstrip() for row in screen.grid]
    require(actual == feed_rows(event, relay, *size), 'complete visible feed rows differ')
    offset = 20 if size[0] >= 120 and size[1] >= 12 else 0
    heading = f"> by {event['pubkey'][:12]}  ·  unix {event['created_at']}"
    require(all(dict(cell.style).get('7') for cell in screen.grid[2][offset:offset + len(heading)]),
            'selected heading lacks reverse style')
    require(not any(dict(cell.style).get('7') for row in screen.grid for cell in row[:offset]),
            'sidebar borrowed selected style')


def narrow_root(screen, event):
    require((screen.cols, screen.rows) == (13, 8), 'layout requires 13x8')
    require(event['content'] == 'I1_THREAD_ROOT selected thread', 'unexpected narrow fixture')
    expected = ['Pipsqueak /', '1 notes  ·', f"> by {event['pubkey'][:7]}",
                '  I1_THREAD_', '  ROOT selec', '! unresolved', 'Retry limit',
                FEED_HELP[13]]
    require([screen.row_text(row).rstrip() for row in screen.grid] == expected,
            'complete narrow rows differ')
    require(dict(screen.grid[2][0].style).get('7'), 'narrow selection lacks reverse style')
