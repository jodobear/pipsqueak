"""Portable altered-wire and independent retained-order controls."""
import copy
import unittest
from home_checks import request_role, ordered, selected, visible_rows
from terminal_vt import Cell, Screen
OWNER = 'a' * 64
AUTHORS = ['b' * 64, 'c' * 64]
ROOT = 'd' * 64

class HomeChecks(unittest.TestCase):

    def test_three_explicit_roles_and_no_empty_feed(self):
        for query, name in [(dict(authors=[OWNER], kinds=[3], limit=1), 'list'), (dict(authors=AUTHORS, kinds=[1], limit=50), 'feed'), ({'#e': [ROOT], 'kinds': [1], 'limit': 50}, 'thread:' + ROOT)]:
            self.assertEqual(request_role(['REQ', 'id', query], OWNER, AUTHORS, {ROOT}), name)
        with self.assertRaises(Exception):
            request_role(['REQ', 'id', dict(authors=[], kinds=[1], limit=50)], OWNER, [], {ROOT})

    def test_unsafe_or_mistyped_filters_are_rejected(self):
        base = ['REQ', 'id', dict(authors=AUTHORS, kinds=[1], limit=50)]
        changes = []
        for field, values in [('limit', [True, 50.0, 51, '50']), ('kinds', [[True], [1.0], [0], [1, 3]]), ('authors', [[], [OWNER], AUTHORS[::-1], AUTHORS + [OWNER]])]:
            for value in values:
                changed = copy.deepcopy(base)
                changed[2][field] = value
                changes.append(changed)
        changed = copy.deepcopy(base)
        changed[2]['since'] = 0
        changes.extend([changed, base + [{}], ['REQ', '', base[2]]])
        for changed in changes:
            with self.subTest(changed=changed), self.assertRaises(Exception):
                request_role(changed, OWNER, AUTHORS, {ROOT})

    def test_thread_filter_cannot_broaden_or_relabel_the_root(self):
        for query in [{'#e': ['e' * 64], 'kinds': [1], 'limit': 50}, {'#e': [ROOT, 'e' * 64], 'kinds': [1], 'limit': 50}, {'#e': [ROOT], 'kinds': [1], 'limit': True}, {'#e': [ROOT], 'kinds': [1.0], 'limit': 50}, {'#e': [ROOT], 'kinds': [1], 'limit': 50, 'authors': AUTHORS}]:
            with self.subTest(query=query), self.assertRaises(Exception):
                request_role(['REQ', 'id', query], OWNER, AUTHORS, {ROOT})

    def test_order_scope_and_duplicate_ids_are_independent_of_offer_order(self):
        rows = [dict(id=f'{i:064x}', pubkey=AUTHORS[i % 2], kind=1, created_at=100 + i // 2, content=f'H{i}') for i in range(66)]
        wanted = sorted(rows, key=lambda event: (-event['created_at'], event['id']))
        outsider = dict(rows[0], id='f' * 64, pubkey=OWNER)
        for offered in [rows, rows[::-1]]:
            actual = ordered(offered + [rows[0], outsider], AUTHORS)
            self.assertEqual(actual, wanted)
            self.assertEqual(actual[:50], wanted[:50])
            self.assertEqual(actual[50:], wanted[50:])
        with self.assertRaises(Exception):
            ordered(rows + [dict(rows[0], content='altered same ID')], AUTHORS)
        with self.assertRaises(Exception):
            ordered([dict(rows[0], created_at=True)], AUTHORS)

    def test_narrow_selection_requires_the_note_own_reverse_metadata(self):
        screen = Screen(8, 13)

        def row(index, text, style=()):
            screen.grid[index] = [Cell(ch, style) for ch in text.ljust(13)]
        event = dict(id=ROOT, content='HC000')
        row(1, '> by owner', (('7', True),))
        row(2, event['content'])
        selected(screen, event, narrow=True)
        row(1, '> by owner')
        with self.assertRaises(Exception):
            selected(screen, event, narrow=True)
        row(4, '> different', (('7', True),))
        with self.assertRaises(Exception):
            selected(screen, event, narrow=True)

    def test_real_wide_home_rejects_a_sidebar_note(self):
        screen = Screen(28, 120)
        def put(row, column, text):
            for char in text:
                screen.grid[row][column] = Cell(char)
                column += 1
        put(0, 0, 'Pipsqueak / home owner aaaaaaaaaaaa · 1 authors · list bbbbbbbbbbbb')
        for row in range(2, 26):
            put(row, 0, {2: 'FEEDS', 4: 'g home newest'}.get(row, '').ljust(18) + '│ ')
        event = dict(id=ROOT, pubkey=AUTHORS[0], created_at=1700000000, content='HC_REAL')
        put(2, 20, '> by ' + event['pubkey'][:12] + '  ·  unix 1700000000')
        put(3, 22, event['content'])
        self.assertEqual(visible_rows(screen, [event]), [event])
        put(12, 0, 'by cccccccccccc · unix 1700000001')
        put(13, 0, 'HC_UNGRANTED')
        with self.assertRaises(Exception): visible_rows(screen, [event])
        for row in (12, 13):
            screen.grid[row] = [Cell() for _ in range(120)]
            put(row, 0, '                  │ ')
        self.assertEqual(visible_rows(screen, [event]), [event])

    def test_visible_content_needs_its_own_author_and_timestamp(self):
        screen = Screen(8, 120)
        event = dict(id=ROOT, pubkey=AUTHORS[0], created_at=1700000000, content='HC000')

        def row(index, text):
            screen.grid[index] = [Cell(ch) for ch in text.ljust(120)]
        row(2, 'by ' + AUTHORS[0][:12] + ' · unix 1700000000')
        row(3, event['content'])
        self.assertEqual(visible_rows(screen, [event]), [event])
        row(2, 'by ' + OWNER[:12] + ' · unix 1700000000')
        with self.assertRaises(Exception):
            visible_rows(screen, [event])
        row(2, 'by ' + AUTHORS[0][:12] + ' · unix 170000000')
        with self.assertRaises(Exception):
            visible_rows(screen, [event])

    def test_wide_selection_cannot_borrow_another_reverse_row(self):
        screen = Screen(12, 120)

        def row(index, text, style=()):
            screen.grid[index] = [Cell(ch, style) for ch in text.ljust(120)]
        event = dict(id=ROOT, content='HC000')
        row(1, 'selected ' + ROOT[:12])
        row(2, '> by selected', (('7', True),))
        row(3, event['content'])
        selected(screen, event)
        row(2, '> by selected')
        row(5, '> another row', (('7', True),))
        with self.assertRaises(Exception):
            selected(screen, event)

    def test_visible_order_membership_and_timestamp_suffix_are_rejected(self):
        screen = Screen(16, 120)
        events = [dict(id=f'{n:064x}', pubkey=AUTHORS[n], created_at=1700000002 - n, content=f'HC{n:03}') for n in range(2)]

        def row(index, text):
            screen.grid[index] = [Cell(ch) for ch in text.ljust(120)]

        def show(order):
            for cells in screen.grid:
                cells[:] = [Cell(' ') for _ in cells]
            for index, event in enumerate(order):
                row(2 + index * 3, 'by ' + event['pubkey'][:12] + ' · unix ' + str(event['created_at']))
                row(3 + index * 3, event['content'])
        show(events)
        self.assertEqual(visible_rows(screen, events), events)
        show(events[::-1])
        with self.assertRaises(Exception):
            visible_rows(screen, events)
        show(events)
        row(2, 'by ' + events[0]['pubkey'][:12] + ' · unix ' + str(events[0]['created_at']) + '9')
        with self.assertRaises(Exception):
            visible_rows(screen, events)
        show(events)
        row(8, 'by ' + OWNER[:12] + ' · unix 1700000000')
        row(9, 'HD_OUTSIDE')
        with self.assertRaises(Exception):
            visible_rows(screen, events)
if __name__ == '__main__':
    unittest.main()
