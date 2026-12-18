"""Run normally and with python -O. No collection or benchmark execution."""
import contextlib
import copy
import io
import unittest
import figures


class ScaleEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.data = figures.load()

    def test_positive(self):
        with contextlib.redirect_stdout(io.StringIO()) as output:
            groups = figures.verify(self.data)
        self.assertEqual(len(groups), 8)
        self.assertIn('64 runs verified', output.getvalue())
        self.assertEqual(output.getvalue().count('eligible pairs 12 p95 hits/misses 0 12'), 2)

    def test_missing_size(self):
        self.data.pop()
        with self.assertRaisesRegex(ValueError, 'ordered sizes'):
            figures.validate(self.data)

    def test_duplicate_or_reversed_size(self):
        for data in ([self.data[0], self.data[0]], self.data[::-1]):
            with self.assertRaisesRegex(ValueError, 'ordered sizes'):
                figures.validate(data)

    def test_missing_run(self):
        self.data[0]['runs'].pop()
        with self.assertRaisesRegex(ValueError, '32 ordered runs'):
            figures.validate(self.data)

    def test_duplicate_or_misordered_run(self):
        for duplicate in [True, False]:
            data = copy.deepcopy(self.data)
            runs = data[0]['runs']
            if duplicate:
                runs[2] = copy.deepcopy(runs[3])
            else:
                runs[2], runs[3] = runs[3], runs[2]
            with self.assertRaisesRegex(ValueError, 'run spec'):
                figures.validate(data)

    def test_wrong_size_or_runtime(self):
        for field, value in [('N', 512), ('kind', 'ts'), ('mode', 'wasm')]:
            data = copy.deepcopy(self.data)
            data[0]['runs'][0]['spec'][field] = value
            with self.assertRaisesRegex(ValueError, 'run spec'):
                figures.validate(data)

    def test_overlap(self):
        self.data[0]['runs'][2]['start'] = self.data[0]['runs'][1]['teardown']
        with self.assertRaisesRegex(ValueError, 'chronology'):
            figures.validate(self.data)

    def test_missing_or_nonfinite_latency(self):
        for value in [None, float('nan'), -1]:
            data = copy.deepcopy(self.data)
            lat = data[0]['runs'][0]['latencyMs']
            if value is None:
                lat.pop()
            else:
                lat[0] = value
            with self.assertRaises(ValueError):
                figures.validate(data)

    def test_bad_p95_and_rate(self):
        for field in ['p95Ms', 'pacedRate']:
            data = copy.deepcopy(self.data)
            data[0]['runs'][2][field] = 9999
            with self.assertRaises(ValueError):
                figures.validate(data)


if __name__ == '__main__':
    unittest.main()
