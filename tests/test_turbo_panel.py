"""Exercise the installed panel loop without root, benchmarks or hardware writes."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


class PanelTest(unittest.TestCase):
    def simulate(self, uid='1000', calibration=0, first=73, action='tui'):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary = root / 'fake'
            binary.write_text(f'''#!/bin/sh
printf '%s\\n' "$*" >> '{root}/calls'
case "$1" in
    tui|auto-panel) if [ ! -f '{root}/back' ]; then touch '{root}/back'; exit {first}; fi ;;
    calibrate) exit {calibration} ;;
esac
''')
            binary.chmod(0o755)
            script = (Path(__file__).parents[1] / 'packaging/zenflow-apply').read_text()
            script = (script.replace('$(/usr/bin/id -u)', '0')
                      .replace('/usr/local/libexec/zenflow', str(binary))
                      .replace('/run/zenflow-panel.lock', str(root / 'panel.lock'))
                      .replace('/etc/zenflow/config.toml', str(root / 'missing')))
            result = subprocess.run(['/bin/sh', '-c', script, 'panel', action],
                                    env=dict(os.environ, PKEXEC_UID=uid),
                                    capture_output=True, text=True, timeout=5)
            return result.returncode, (root / 'calls').read_text().splitlines()

    def test_update_tag_is_display_only_on_panel_actions(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fake = root / 'binary'
            fake.write_text('#!/bin/sh\nprintf "%s:%s" "$*" "$ZENFLOW_PANEL_UPDATE"\n')
            fake.chmod(0o755)
            script = (Path(__file__).parents[1] / 'packaging/zenflow-apply').read_text()
            script = (script.replace('$(/usr/bin/id -u)', '0')
                      .replace('/usr/local/libexec/zenflow', str(fake))
                      .replace('/run/zenflow-panel.lock', str(root / 'panel.lock'))
                      .replace('/etc/zenflow/config.toml', str(root / 'missing')))
            for action, tag, expected in [('tui', 'v0.1.0-dev.10', 'tui:v0.1.0-dev.10'),
                                          ('auto-panel', 'v1.0.0', 'auto-panel:v1.0.0'),
                                          ('tui', 'v1.0.0\nbad', ''), ('active', 'v1.0.0', '')]:
                result = subprocess.run(['/bin/sh', '-c', script, 'panel', action, tag],
                                        capture_output=True, text=True, timeout=5)
                self.assertEqual(result.stdout, expected)
                self.assertEqual(result.returncode, 0 if expected else 2)

    def test_calibrate_then_apply_then_reopen_without_reselecting_auto(self):
        self.assertEqual(self.simulate(action='auto-panel'), (0, [
            'auto-panel', 'calibrate --builtin --as-user 1000', 'set turbo', 'tui']))

    def test_failed_calibration_never_applies_or_retries(self):
        self.assertEqual(self.simulate(calibration=1), (0, [
            'tui', 'calibrate --builtin --as-user 1000', 'tui']))

    def test_normal_exit_never_benchmarks(self):
        self.assertEqual(self.simulate(first=0), (0, ['tui']))

    def test_missing_or_invalid_login_never_benchmarks(self):
        for uid in ['', '0', '000', '-1', '1;id', 'alice']:
            code, calls = self.simulate(uid=uid)
            self.assertNotEqual(code, 0)
            self.assertEqual(calls, ['tui'])
