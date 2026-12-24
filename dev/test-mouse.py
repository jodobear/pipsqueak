#!/usr/bin/env python3
"""Controls for the independent real-PTY mouse selection witness."""
import copy
import importlib.machinery
import importlib.util
import unittest
from pathlib import Path

from layout_oracle import feed_rows
from terminal_vt import Cell, Screen

loader = importlib.machinery.SourceFileLoader('mouse_acceptance', str(Path(__file__).with_name('check-mouse')))
spec = importlib.util.spec_from_loader(loader.name, loader)
mouse = importlib.util.module_from_spec(spec)
loader.exec_module(mouse)


class SelectionTests(unittest.TestCase):
    def setUp(self):
        self.event = mouse.load_bundle()['cache'][0]
        self.screen = Screen()
        for index, text in enumerate(feed_rows(self.event, 'ws://127.0.0.1:1', 120, 28)):
            for column, char in enumerate(text):
                style = (('7', True),) if index == 2 and column >= 20 else ()
                self.screen.grid[index][column] = Cell(char, style)
        self.assertTrue(mouse.selected(self.screen, self.event))

    def test_wrong_selected_id_rejected(self):
        event = dict(self.event, id='f' * 64)
        self.assertFalse(mouse.selected(self.screen, event))

    def test_borrowed_reverse_style_rejected(self):
        row = self.screen.grid[2]
        self.screen.grid[2] = [Cell(cell.text) for cell in row]
        self.screen.grid[7][20] = Cell('>', (('7', True),))
        self.assertFalse(mouse.selected(self.screen, self.event))

    def test_wrong_timestamp_and_sidebar_rejected(self):
        for row, column in ((2, 65), (4, 0)):
            screen = copy.deepcopy(self.screen)
            screen.grid[row][column] = Cell('X')
            self.assertFalse(mouse.selected(screen, self.event))

    def test_incomplete_footer_rejected(self):
        self.screen.grid[-1][-50] = Cell('X')
        self.assertFalse(mouse.selected(self.screen, self.event))

    def test_idle_draft_requires_its_own_complete_footer(self):
        from layout_oracle import FEED_HELP
        text = 'c reply · ' + FEED_HELP[120]
        self.screen.grid[-1] = [Cell(char) for char in text.ljust(120)]
        self.assertTrue(mouse.selected(self.screen, self.event, True))
        self.assertFalse(mouse.selected(self.screen, self.event))

    def test_body_coordinate_uses_cells_not_text_offset(self):
        event = dict(self.event, content='word')
        row = [Cell(' ')] * 120
        row[20:25] = [Cell('界'), Cell(''), Cell('w'), Cell('o'), Cell('r')]
        row[25] = Cell('d')
        self.screen.grid[3] = row
        self.assertEqual(mouse.body_point(self.screen, event), (23, 4))


if __name__ == '__main__':
    unittest.main()
