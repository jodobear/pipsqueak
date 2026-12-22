#!/usr/bin/env python3
"""Offline controls for independent interactive selectors and frame witnesses."""
import unittest
from types import SimpleNamespace
from terminal_vt import Failure, Screen
from interactive_checks import controls, role, ordered, secondary_identity
from interactive_acceptance import primary_frame


class InteractiveChecks(unittest.TestCase):
    def test_primary_progress_requires_complete_content_and_exact_header_count(self):
        event = dict(content='NEW_SIGNED_CONTENT')
        footer = 'j/k ↑/↓ move · Enter replies · Esc feed · g newest · q quit · v full · [/] pages · a author · h history'

        def case(count=1, content=event['content'], complete=True):
            screen = Screen(28, 120)
            screen.feed(('\x1b[H\x1b[2JApplecider / verified feed\x1b[2;1H50 notes · ' +
                         str(count) + ' new · selected abc\x1b[4;1H' + content +
                         '\x1b[28;1H' + (footer if complete else footer[:-1])).encode())
            return SimpleNamespace(tty=SimpleNamespace(screen=screen))

        self.assertTrue(primary_frame(case(), event, 1))
        for changed in (case(count=11), case(content='OLD_CONTENT'), case(complete=False)):
            self.assertFalse(primary_frame(changed, event, 1))

    def test_selector_types_and_scope_controls(self):
        self.assertEqual(controls(), 51)

    def test_secondary_identity_requires_content_metadata_and_selection(self):
        event = dict(id='c' * 64, pubkey='b' * 64, created_at=1700000000,
                     kind=1, content='SECONDARY_SIGNED_CONTENT')

        def screen(title=None, author=None, stamp=None, reverse=True,
                   marker='>', content=None, primary=False):
            value = Screen(28, 120)
            title = title if title is not None else 'secondary author ' + event['pubkey'][:12]
            author = author if author is not None else event['pubkey'][:12]
            stamp = stamp if stamp is not None else str(event['created_at'])
            content = event['content'] if content is None else content
            raw = ('\x1b[H\x1b[2J' + title + '\x1b[3;1H' +
                   ('\x1b[7m' if reverse else '') + marker + ' by ' + author +
                   ' unix ' + stamp + '\x1b[0m\x1b[4;1H' + content)
            if primary:
                raw += '\x1b[5;1HX6_PROFILE_NEW'
            value.feed(raw.encode())
            return value

        secondary_identity(screen(), [event], event['pubkey'])
        for changed in (screen(title='verified feed'), screen(author='a' * 12),
                        screen(stamp='1700000001'), screen(reverse=False),
                        screen(marker='!'), screen(content='no signed content'),
                        screen(primary=True)):
            with self.subTest(frame=changed.text()):
                with self.assertRaises(Failure):
                    secondary_identity(changed, [event], event['pubkey'])

    def test_independent_rank_keeps_ties_and_author_scope(self):
        rows = [dict(id='b', pubkey='a', kind=1, created_at=2),
                dict(id='c', pubkey='a', kind=1, created_at=1),
                dict(id='a', pubkey='a', kind=1, created_at=2),
                dict(id='d', pubkey='other', kind=1, created_at=3)]
        self.assertEqual([event['id'] for event in ordered(rows, 'a')], ['a', 'b', 'c'])
        with self.assertRaises(ValueError):
            ordered(rows + [rows[0]], 'a')

    def test_unconfigured_author_and_extra_filter_rejected(self):
        query = dict(authors=['z' * 64], kinds=[1], limit=50)
        with self.assertRaises(ValueError):
            role(['REQ', 'unknown', query], 'a' * 64, None, set(), 1, 2, 1)
        query = dict(authors=['a' * 64], kinds=[1], limit=50)
        with self.assertRaises(ValueError):
            role(['REQ', 'extra', query, query], 'a' * 64, None, set(), 1, 2, 1)


if __name__ == '__main__':
    unittest.main()
