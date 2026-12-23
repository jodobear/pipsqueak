#!/usr/bin/env python3
"""Challenge the complete-row checker without launching an application."""
import unittest
from layout_oracle import THREAD_HELP, last_row_ready, narrow_root, verified_feed, status_ready, warning_ready, full_note_ready
from terminal_vt import Cell, Failure, Screen


class LayoutTests(unittest.TestCase):
    def screen(self, cols=120, height=28):
        screen = Screen(height, cols)
        rows = {
            0: 'Pipsqueak / verified feed',
            1: '1 notes  ·  0 new  ·  1/1 · selected aaaaaaaaaaaa',
            2: '> by bbbbbbbbbbbb  ·  unix 1700003200',
            3: '  Signed fixture',
            height - 2: 'Status: live eose ws://127.0.0.1:12345',
            height - 1: ('q quit j/k move [/] pages t replies n nested g newest v full'
                         if cols == 80 else
                         'j/k ↑/↓ move · Enter replies · n nested · g newest · q quit · v full · [/] pages'),
        }
        if cols >= 120 and height >= 12:
            for row in range(2, height - 2):
                label = {2: 'FEEDS', 4: 'g newest'}.get(row, '')
                rows[row] = label.ljust(18) + '│ ' + rows.get(row, '')
        for row, text in rows.items():
            for column, char in enumerate(text):
                screen.grid[row][column] = Cell(char, (('7', True),) if row == 2 and column >= (20 if cols >= 120 and height >= 12 else 0) else ())
        return screen

    def check(self, screen, size=(120, 28)):
        verified_feed(screen, {'id': 'a' * 64, 'pubkey': 'b' * 64,
                              'created_at': 1700003200, 'content': 'Signed fixture'},
                      'ws://127.0.0.1:12345', size)

    def test_exact_rows(self):
        self.check(self.screen())

    def test_stale_blank_row(self):
        screen = self.screen()
        screen.grid[10][0] = Cell('X')
        with self.assertRaises(Failure): self.check(screen)

    def test_reordered_content(self):
        screen = self.screen()
        screen.grid[3], screen.grid[4] = screen.grid[4], screen.grid[3]
        with self.assertRaises(Failure): self.check(screen)

    def test_missing_selection_style(self):
        screen = self.screen()
        screen.grid[2][20] = Cell('>')
        with self.assertRaises(Failure): self.check(screen)

    def test_sidebar_cannot_borrow_selection(self):
        screen = self.screen()
        screen.grid[2][0] = Cell('F', (('7', True),))
        with self.assertRaises(Failure): self.check(screen)

    def test_wrong_author_timestamp_and_route(self):
        for row, column, char in [(2, 25, 'c'), (2, 57, '9'), (4, 0, 'x')]:
            with self.subTest(row=row, column=column):
                screen = self.screen()
                screen.grid[row][column] = Cell(char, screen.grid[row][column].style)
                with self.assertRaises(Failure): self.check(screen)

    def test_wrong_selected_id_and_pane_offset(self):
        screen = self.screen()
        screen.grid[1][screen.row_text(screen.grid[1]).index('a' * 12)] = Cell('f')
        with self.assertRaises(Failure): self.check(screen)
        screen = self.screen()
        screen.grid[2][20] = Cell('>')
        screen.grid[2][0] = Cell('F', (('7', True),))
        with self.assertRaises(Failure): self.check(screen)

    def test_wrong_dimensions(self):
        screen = self.screen()
        screen.cols = 121
        for row in screen.grid: row.append(Cell())
        with self.assertRaises(Failure): self.check(screen)

    def narrow(self):
        screen = Screen(8, 13)
        rows = ['Pipsqueak /', '1 notes  ·', '> by bbbbbbb', '  I1_THREAD_',
                '  ROOT selec', '! unresolved', 'Retry limit', 'q quit · j/k']
        for row, text in enumerate(rows):
            for column, char in enumerate(text):
                screen.grid[row][column] = Cell(char, (('7', True),) if row == 2 else ())
        return screen

    def check_narrow(self, screen):
        narrow_root(screen, {'pubkey': 'b' * 64, 'content': 'I1_THREAD_ROOT selected thread'})

    def test_narrow_exact_rows(self):
        self.check_narrow(self.narrow())

    def test_narrow_lost_warning(self):
        screen = self.narrow()
        screen.grid[5][0] = Cell('>')
        with self.assertRaises(Failure): self.check_narrow(screen)

    def test_narrow_missing_reverse_style(self):
        screen = self.narrow()
        screen.grid[2][0] = Cell('>')
        with self.assertRaises(Failure): self.check_narrow(screen)

    def split_frame(self, source, marker, ready, check):
        raw = b'\x1b[H\x1b[2J'
        for index, row in enumerate(source.grid):
            raw += f'\x1b[{index + 1};1H'.encode()
            # Preserve the synthetic cell styles, including an unselected sidebar.
            previous = False
            for cell in row[:len(source.row_text(row).rstrip())]:
                selected = bool(dict(cell.style).get('7'))
                if selected != previous:
                    raw += b'\x1b[7m' if selected else b'\x1b[0m'
                    previous = selected
                raw += cell.text.encode()
            raw += b'\x1b[0m'
        split = raw.index(marker) + len(marker)
        screen = Screen(source.rows, source.cols)
        screen.feed(raw[:split])
        self.assertFalse(ready(screen), 'prefix must not admit a partial frame')
        footer = raw.rindex(f'\x1b[{source.rows};1H'.encode())
        screen.feed(raw[split:footer + 8])
        self.assertFalse(ready(screen), 'partial final row must still wait')
        last = raw.rindex(b'\x1b[0m') - 1
        screen.feed(raw[footer + 8:last])
        self.assertFalse(ready(screen), 'missing last character must still wait')
        screen.feed(raw[last:])
        self.assertTrue(ready(screen))
        check(screen)

    def full_note(self, screen):
        screen.grid[-1] = [Cell() for _ in range(screen.cols)]
        text = 'Full note' if screen.cols == 13 else 'Full note · J/K scroll · v/b/Esc back · q quit'
        for column, char in enumerate(text):
            screen.grid[-1][column] = Cell(char)
        return screen

    def test_full_note_rejects_summary_and_split_final_row(self):
        self.assertFalse(full_note_ready(self.screen()))
        screen = self.full_note(self.screen())
        self.split_frame(screen, b'Status: live eose', full_note_ready,
                         lambda s: self.assertTrue(full_note_ready(s)))

    def test_narrow_full_note_rejects_summary_and_split_final_row(self):
        self.assertFalse(full_note_ready(self.narrow()))
        screen = self.full_note(self.narrow())
        self.split_frame(screen, b'! unresolved', full_note_ready,
                         lambda s: self.assertTrue(full_note_ready(s)))

    def test_split_after_live_status_waits_for_final_row(self):
        self.split_frame(self.screen(), b'Status: live eose',
                         lambda s: status_ready(s, 'live eose'), self.check)

    def test_thread_waits_for_its_own_complete_shortcuts(self):
        screen = self.screen()
        self.assertFalse(last_row_ready(screen, THREAD_HELP))
        screen.grid[-1] = [Cell() for _ in range(screen.cols)]
        for column, char in enumerate('j/k ↑/↓ move · b/Esc back · g newest · q quit · v full'):
            screen.grid[-1][column] = Cell(char)
        self.split_frame(screen, b'Status: live eose',
                         lambda s: last_row_ready(s, THREAD_HELP),
                         lambda s: self.assertFalse(last_row_ready(s)))

    def test_compact_feed_waits_for_complete_shortcuts(self):
        screen = self.screen(80, 24)
        self.split_frame(screen, b'Status: live eose',
                         lambda s: status_ready(s, 'live eose'), lambda s: self.check(s, (80, 24)))
        screen.grid[-1][-2] = Cell('X')
        self.assertFalse(status_ready(screen, 'live eose'))
        with self.assertRaises(Failure): self.check(screen, (80, 24))

    def test_split_after_narrow_warning_waits_for_final_row(self):
        self.split_frame(self.narrow(), b'! unresolved',
                         lambda s: warning_ready(s, '! unresolved'), self.check_narrow)


if __name__ == '__main__':
    unittest.main()
