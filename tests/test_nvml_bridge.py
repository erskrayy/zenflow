import importlib.util
from pathlib import Path
from unittest import TestCase


class Device:
    def __init__(self, readback):
        self.readback = readback
        self.writes = []

    def get(self):
        return self.readback

    def set(self, offset):
        self.writes.append(offset)


class NvmlTests(TestCase):
    def setUp(self):
        path = Path(__file__).parents[1] / 'src/hardware/nvml_bridge.py'
        self.assertTrue(path.exists(), 'No dynamic NVML bridge for the static build')
        spec = importlib.util.spec_from_file_location('bridge', path)
        assert spec is not None and spec.loader is not None
        self.bridge = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.bridge)

    def test_telemetry_never_sets_an_offset(self):
        gpu = Device(12)
        self.assertEqual(self.bridge.operate(gpu, None), 12)
        self.assertEqual(gpu.writes, [])

    def test_mismatch_resets_to_stock(self):
        gpu = Device(11)
        with self.assertRaises(RuntimeError):
            self.bridge.operate(gpu, 30)
        self.assertEqual(gpu.writes, [30, 0])

    def test_out_of_range_requested_offset_never_written(self):
        gpu = Device(0)
        for value in [-1, 31]:
            with self.assertRaises(ValueError):
                self.bridge.operate(gpu, value)
        self.assertFalse(gpu.writes)

    def test_readback_confirms_requested_value(self):
        gpu = Device(30)
        self.assertEqual(self.bridge.operate(gpu, 30), 30)
        self.assertEqual(gpu.writes, [30])
