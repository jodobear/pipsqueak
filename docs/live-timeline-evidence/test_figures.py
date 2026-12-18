"""Deterministic checks of sample validation. No clients or benchmarks."""
import contextlib
import copy
import io
import subprocess
import sys
import unittest

import figures


class EvidenceValidationTests(unittest.TestCase):
    def setUp(self):
        self.pairs = figures.load('sdk-pairs.json')
        self.observations = figures.load('sdk-observations.json')
        self.reads = figures.load('rust-read-batches.json')

    def verify(self):
        with contextlib.redirect_stdout(io.StringIO()) as output:
            figures.verify(self.pairs, self.observations, self.reads)
        return output.getvalue()

    def test_committed_positive(self):
        output = self.verify()
        self.assertIn('0/12 hit 100x for p95; 0/12 for paced rate.', output)
        self.assertIn('42 Rust read batches verified. 5172 timestamp pairs checked.', output)

    def test_missing_last_size(self):
        self.reads.pop()
        with self.assertRaisesRegex(ValueError, 'three Rust read sizes'):
            self.verify()

    def test_repeated_pair(self):
        self.pairs[0] = copy.deepcopy(self.pairs[1])
        with self.assertRaisesRegex(ValueError, 'pair identities'):
            self.verify()

    def test_bad_ratio_under_optimized_python(self):
        code = ("import figures; pairs = figures.load('sdk-pairs.json'); "
                "pairs[0]['p95Ratio'] = 9999; figures.verify(pairs=pairs)")
        result = subprocess.run([sys.executable, '-B', '-O', '-c', code],
                                cwd=figures.HERE, capture_output=True, text=True, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('ValueError: p95 ratio mismatch', result.stderr)
        self.assertNotIn('batches verified', result.stdout)

    def test_missing_runtime(self):
        del self.pairs[0]['runs']['ts']
        with self.assertRaisesRegex(ValueError, 'both runtimes'):
            self.verify()

    def test_extra_observation_key(self):
        self.observations['extra'] = []
        with self.assertRaisesRegex(ValueError, 'observation keys'):
            self.verify()

    def test_missing_phase(self):
        del self.reads[0]['phases']['final']
        with self.assertRaisesRegex(ValueError, 'read phases'):
            self.verify()

    def test_round_and_index_sets(self):
        batch = self.reads[0]['phases']['prefill']['raw'][0]
        batch['rounds'] = 299
        with self.assertRaisesRegex(ValueError, '300 rounds'):
            self.verify()
        batch['rounds'] = 300
        batch['pair'] = 1
        with self.assertRaisesRegex(ValueError, 'batch indices'):
            self.verify()

    def test_nonfinite_or_negative_latency(self):
        samples = next(iter(self.observations.values()))
        for value in (float('nan'), float('inf'), samples[0][0] - 1):
            with self.subTest(value=value):
                samples[0][1] = value
                with self.assertRaises(ValueError):
                    self.verify()


if __name__ == '__main__':
    unittest.main()
