"""Small arithmetic/CLI fixtures only; never run a benchmark or load CUDA."""
import importlib.util
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

SOURCE = Path(__file__).resolve().parents[1] / 'src/builtin_benchmark.py'


class BuiltinBenchmarkTests(unittest.TestCase):
    def setUp(self):
        self.assertTrue(SOURCE.exists(), 'Built-in workload is missing')
        spec = importlib.util.spec_from_file_location('builtin_benchmark', SOURCE)
        self.bench = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.bench)

    def test_gpu_result_validation_rejects_corruption_and_nan(self):
        # Two column-major rank-one matrices yield [6, 12, -2, -4].
        self.bench.verify_matrix([6.0, 12.0, -2.0, -4.0], [1.0, 2.0], [3.0, -1.0])
        for output in ([6.0, 12.0, -2.0, -3.0], [float('nan'), 12.0, -2.0, -4.0]):
            with self.assertRaisesRegex(ValueError, 'GPU result'):
                self.bench.verify_matrix(output, [1.0, 2.0], [3.0, -1.0])

    def test_missing_component_never_produces_a_score(self):
        self.assertEqual(self.bench.score(100, 20.0, None), {'score': 5.0, 'unit': 'builtin-v1'})
        self.assertEqual(self.bench.score(80, 20.0, 20), {'score': 2.0, 'unit': 'builtin-v1'})
        for cpu, elapsed, gpu in [(0, 20, None), (100, 0, 1), (100, 20, 0)]:
            with self.assertRaises(ValueError):
                self.bench.score(cpu, elapsed, gpu)

    def test_invalid_duration_fails_without_a_score_or_workload(self):
        result = subprocess.run([sys.executable, '-I', str(SOURCE), '--seconds', '0'],
                                capture_output=True, timeout=5)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, b'')

    def test_root_is_rejected_before_cpu_or_gpu_work(self):
        with patch.object(self.bench.os, 'getuid', return_value=0):
            with self.assertRaisesRegex(RuntimeError, 'never run as root'):
                self.bench.run(20, True)


if __name__ == '__main__':
    unittest.main()
