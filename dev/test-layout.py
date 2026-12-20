#!/usr/bin/env python3
"""Challenge the complete-row checker without launching an application."""
import unittest
from layout_oracle import narrow_root, verified_feed
from terminal_vt import Cell, Failure, Screen


class LayoutTests(unittest.TestCase):
    def screen(self):
        screen = Screen(28, 120)
        rows = {
            0: 'Applecider / verified feed',
            1: '1 notes  ·  0 new  ·  1/1 · selected aaaaaaaaaaaa',
            2: '> by bbbbbbbbbbbb  ·  unix 1700003200',
            3: '  Signed fixture',
            26: 'Status: live eose ws://127.0.0.1:12345 Some(Eose)',
            27: 'j/k ↑/↓ move · Enter replies · Esc feed · g newest · q quit',
        }
        for row, text in rows.items():
            for column, char in enumerate(text):
                screen.grid[row][column] = Cell(char, (('7', True),) if row == 2 else ())
        return screen

    def check(self, screen):
        verified_feed(screen, {'id': 'a' * 64, 'pubkey': 'b' * 64,
                              'created_at': 1700003200, 'content': 'Signed fixture'},
                      'ws://127.0.0.1:12345')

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
        screen.grid[2][0] = Cell('>')
        with self.assertRaises(Failure): self.check(screen)

    def test_wrong_dimensions(self):
        with self.assertRaises(Failure): self.check(Screen(8, 13))

    def narrow(self):
        screen = Screen(8, 13)
        rows = ['Applecider /', '1 notes  ·', '> by bbbbbbb', '  I1_THREAD_',
                '  ROOT selec', '! unresolved', 'Small termin', 'j/k ↑/↓ move']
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


if __name__ == '__main__':
    unittest.main()
