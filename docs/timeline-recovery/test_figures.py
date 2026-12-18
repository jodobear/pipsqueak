"""Deterministic extract checks. Run normally and under python -O."""
import copy
import json
import unittest
import figures


class RecoveryEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.data = figures.load()
        self.provenance = json.loads((figures.HERE / 'provenance.json').read_text())

    def check(self):
        return figures.validate(self.data, self.provenance)

    def test_positive(self):
        self.assertEqual(len(self.check()['pauses']), 12)

    def test_missing_or_duplicate_case(self):
        for duplicate in [False, True]:
            data = copy.deepcopy(self.data)
            if duplicate:
                data['pauses'][0] = copy.deepcopy(data['pauses'][1])
            else:
                data['pauses'].pop()
            with self.assertRaisesRegex(ValueError, 'matrix'):
                figures.validate(data, self.provenance)

    def test_wrong_size(self):
        self.data['diagnostics'][0]['N'] = 512
        with self.assertRaisesRegex(ValueError, 'matrix'):
            self.check()

    def test_nonzero_exit(self):
        self.provenance['readerExitStatuses']['8192']['audit-time.log'] = 1
        with self.assertRaisesRegex(ValueError, 'exit'):
            self.check()

    def test_visibility_overflow(self):
        self.data['pauses'][0]['neverVisible'] = 383
        with self.assertRaisesRegex(ValueError, 'denominator'):
            self.check()

    def test_unproved_pause(self):
        self.data['pauses'][0]['pressure']['pauseProven'] = False
        with self.assertRaisesRegex(ValueError, 'pause'):
            self.check()

    def test_lost_schedule_exclusion(self):
        self.data['pauses'][3]['exclusions'].remove('offer schedule compromised')
        with self.assertRaisesRegex(ValueError, 'exclusion'):
            self.check()

    def test_missing_crypto_path(self):
        self.data['diagnostics'][0]['counts']['hash_success'] -= 1
        with self.assertRaisesRegex(ValueError, 'verifier path'):
            self.check()

    def test_unavailable_queue_scope(self):
        self.data['diagnostics'][0]['post_final_admission_measurement']['available'] = False
        with self.assertRaisesRegex(ValueError, 'unavailable'):
            self.check()

    def test_inverted_queue_bounds(self):
        for key in ['min_ns', 'p95_ns', 'max_ns']:
            with self.subTest(key=key):
                data = copy.deepcopy(self.data)
                stats = data['diagnostics'][0]['foreground']
                stats['queue_wait_lower'][key] = stats['queue_wait_upper'][key] + 1
                with self.assertRaisesRegex(ValueError, 'queue bounds reversed'):
                    figures.validate(data, self.provenance)

    def test_equal_queue_bounds(self):
        for key in ['min_ns', 'p95_ns', 'max_ns']:
            with self.subTest(key=key):
                data = copy.deepcopy(self.data)
                stats = data['diagnostics'][0]['foreground']
                stats['queue_wait_lower'][key] = stats['queue_wait_upper'][key]
                self.assertIs(figures.validate(data, self.provenance), data)

    def test_bad_cache_sample(self):
        self.data['cachedPage'][0]['cacheFirstMs'] = float('nan')
        with self.assertRaisesRegex(ValueError, 'number'):
            self.check()


if __name__ == '__main__':
    unittest.main()
