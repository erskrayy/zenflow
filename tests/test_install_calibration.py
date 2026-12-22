import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


class InstallCalibrationTests(unittest.TestCase):
    def run_calibration(self, available=False, failure=False):
        source = (ROOT / 'install.sh').read_text()
        function = source[source.index('calibrate_install() {'):source.index('finish_setup() {')]
        # Authorization itself belongs to polkit; test installer orchestration.
        function = function.replace('/usr/bin/pkexec', 'authorize')
        with tempfile.TemporaryDirectory() as directory:
            binary = Path(directory) / 'zenflow'
            log = Path(directory) / 'calls'
            binary.write_text('''#!/bin/bash
printf '%s\\n' "$*" >> "$CALL_LOG"
if [[ $2 == --status ]]; then
    printf '{"turbo_available":%s}\\n' "$AVAILABLE"
else
    exit "$FAILURE"
fi
''')
            binary.chmod(0o755)
            result = subprocess.run(
                ['bash', '-c', function + '\nauthorize() { "$@"; }\ncalibrate_install "$1" 1000', 'test', str(binary)],
                env=dict(os.environ, CALL_LOG=str(log), AVAILABLE=str(available).lower(), FAILURE='1' if failure else '0'),
                capture_output=True, text=True, timeout=5,
            )
            return result, log.read_text()

    def test_existing_evidence_skips_load(self):
        result, calls = self.run_calibration(available=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn('--builtin', calls)

    def test_missing_evidence_runs_as_nonroot_user(self):
        result, calls = self.run_calibration()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('calibrate --builtin --as-user 1000', calls)

    def test_failed_calibration_keeps_installation_usable(self):
        result, calls = self.run_calibration(failure=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('Turbo остаётся недоступен', result.stderr)
        self.assertEqual(calls.count('--status'), 2)
