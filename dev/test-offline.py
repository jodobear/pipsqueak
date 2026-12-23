#!/usr/bin/env python3
"""Portable controls for independent offline process observations."""
import os
from pathlib import Path
import tempfile
import unittest
from offline_checks import files, ordered, selected
from terminal_vt import Cell, Screen
OWNER = 'a' * 64
EVENT = dict(id='b' * 64, pubkey=OWNER, kind=1, created_at=1700000000, content='OFFLINE_NOTE')


class OfflineChecks(unittest.TestCase):
    def test_timestamp_id_order_and_conflicting_duplicate(self):
        second = dict(EVENT, id='c' * 64, content='SECOND')
        third = dict(EVENT, id='d' * 64, created_at=1700000001, content='THIRD')
        expected = [third, EVENT, second]
        for rows in [[EVENT, second, third], [third, second, EVENT]]:
            self.assertEqual(ordered(rows + [EVENT], OWNER), expected)
        with self.assertRaises(Exception):
            ordered([EVENT, dict(EVENT, content='wrong')], OWNER)
        for field, value in [('kind', True), ('created_at', 1700000000.0), ('id', 'short')]:
            with self.assertRaises(Exception):
                ordered([dict(EVENT, **{field: value})], OWNER)

    def screen(self):
        screen = Screen(12, 120)
        self.row(screen, 1, 'selected ' + EVENT['id'][:12])
        self.row(screen, 2, '> by ' + OWNER[:12] + '  ·  unix 1700000000', (('7', True),))
        self.row(screen, 3, EVENT['content'])
        return screen

    def row(self, screen, index, text, style=()):
        screen.grid[index] = [Cell(ch, style) for ch in text.ljust(120)]

    def test_positive_selected_identity_and_own_reverse_row(self):
        selected(self.screen(), EVENT)

    def test_shifted_reverse_selection_is_rejected(self):
        screen = self.screen()
        self.row(screen, 2, '> by ' + OWNER[:12] + '  ·  unix 1700000000')
        self.row(screen, 5, '> other selection', (('7', True),))
        with self.assertRaises(Exception):
            selected(screen, EVENT)

    def test_timestamp_suffix_and_wrong_author_are_rejected(self):
        for metadata in ['> by ' + OWNER[:12] + '  ·  unix 17000000001',
                         '> by ' + 'f' * 12 + '  ·  unix 1700000000']:
            screen = self.screen()
            self.row(screen, 2, metadata, (('7', True),))
            with self.assertRaises(Exception):
                selected(screen, EVENT)

    def test_header_identity_cannot_be_substituted(self):
        screen = self.screen()
        self.row(screen, 1, 'selected ' + 'c' * 12)
        with self.assertRaises(Exception):
            selected(screen, EVENT)

    def test_read_only_observer_detects_new_file_and_content_change(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'state'
            path.write_bytes(b'first')
            before = files(folder)
            self.assertEqual(files(folder), before)
            path.write_bytes(b'other')
            self.assertNotEqual(files(folder), before)
            path.write_bytes(b'first')
            (Path(folder) / 'new-output').write_bytes(b'new')
            self.assertNotEqual(files(folder), before)

    def test_observer_does_not_open_fifo_or_follow_symlink(self):
        with tempfile.TemporaryDirectory() as folder:
            os.mkfifo(Path(folder) / 'fifo', 0o600)
            (Path(folder) / 'link').symlink_to('missing')
            observed = files(folder)
            self.assertIsNone(observed['fifo']['sha256'])
            self.assertIsNone(observed['link']['sha256'])


if __name__ == '__main__':
    unittest.main()
