"""Bridge tests never authorize or mutate hardware; external commands are fixtures."""
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import TestCase, mock
import os
import json
import shlex
import subprocess
import time

SOURCE = Path(os.environ.get("ZENFLOW_BRIDGE_SOURCE", Path(__file__).parents[1] / "integrations/darkshadow/zenflow-shell"))


class BridgeTests(TestCase):
    def setUp(self):
        loader = SourceFileLoader("release_bridge", str(SOURCE))
        spec = spec_from_loader(loader.name, loader)
        self.bridge = module_from_spec(spec)
        loader.exec_module(self.bridge)
        self.tmp = TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.bridge.CACHE = self.root / "cache"
        self.bridge.STATUS_BINARY = "/nonexistent/zenflow-test-status"
        self.bridge.NOTIFY = "/nonexistent/zenflow-test-notifier"
        self.bridge.PROC = self.root / "proc"
        self.bridge.PROC.mkdir()

    def test_cpu_policies_remain_available_without_epp(self):
        policy = self.root / "cpu/cpufreq/policy0"
        policy.mkdir(parents=True)
        for name, value in {"scaling_governor": "performance", "scaling_max_freq": "4100000", "cpuinfo_max_freq": "4100000"}.items():
            (policy / name).write_text(value)
        policies, temperature = self.bridge.cpu_state(self.root / "cpu", self.root / "hwmon")
        self.assertEqual(len(policies), 1)
        self.assertIsNone(policies[0]["epp"])
        self.assertIsNone(temperature)

    def test_amd_card_telemetry_without_nvidia(self):
        self.bridge.DRM = self.root / 'drm'
        self.bridge.PCI = self.root / 'pci'
        device = self.bridge.DRM / 'card1/device'
        hwmon = device / 'hwmon/hwmon0'
        hwmon.mkdir(parents=True)
        (device / 'vendor').write_text('0x1002')
        (device / 'driver').symlink_to('/sys/bus/pci/drivers/amdgpu')
        for name, value in {'name': 'amdgpu', 'temp1_input': '65000', 'power1_input': '125000000', 'power1_cap': '200000000'}.items():
            (hwmon / name).write_text(value)
        gpu = self.bridge.gpu_state()
        self.assertEqual(gpu['temp_c'], 65)
        self.assertEqual(gpu['power_w'], 125)
        self.assertEqual(gpu['limit_w'], 200)
        self.assertIsNone(gpu['persistence'])
        (hwmon / 'power1_cap').write_text('NaN')
        with self.assertRaises(ValueError):
            self.bridge.gpu_state()

    def test_cpu_only_profile_can_be_confirmed_without_gpu_or_epp(self):
        config = {"turbo": {"cpu_governor": "performance"}}
        policies = [{"governor": "performance", "max_khz": 4100000, "hardware_max_khz": 4100000, "epp": None}]
        self.assertEqual(self.bridge.observed_mode(config, policies, None), "turbo")

    def test_ambiguous_profiles_do_not_invent_a_hardware_mode(self):
        profile = {"cpu_governor": "powersave", "gpu_power_limit_w": 100, "gpu_persistence": False}
        config = {"chill": dict(profile), "active": dict(profile)}
        policies = [{"governor": "powersave", "max_khz": 4100000, "hardware_max_khz": 4100000}]
        gpu = {"limit_w": 100, "persistence": False}
        self.assertEqual(self.bridge.observed_mode(config, policies, gpu), "")

    def test_missing_gpu_does_not_confirm_explicit_gpu_settings(self):
        config = {"turbo": {"cpu_governor": "performance", "gpu_power_limit_w": 250}}
        policies = [{"governor": "performance", "max_khz": 4100000, "hardware_max_khz": 4100000}]
        self.assertEqual(self.bridge.observed_mode(config, policies, None), "")

    def test_unmeasured_gpu_clock_settings_do_not_confirm_profile(self):
        config = {"turbo": {"cpu_governor": "performance", "gpu_lock_max_clock_mhz": 1500}}
        policies = [{"governor": "performance", "max_khz": 4100000, "hardware_max_khz": 4100000}]
        self.assertEqual(self.bridge.observed_mode(config, policies, {"limit_w": 100}), "")

    def test_gpu_telemetry_failure_never_confirms_selected_profile(self):
        self.bridge.WRAPPER = self.command("wrapper", "exit 0")
        self.bridge.CONFIG = self.root / "config.toml"
        self.bridge.CONFIG.write_text("fixture")
        config = {"active_mode": "turbo", "turbo": {"cpu_governor": "performance", "gpu_power_limit_w": 200}}
        policies = [{"governor": "performance", "max_khz": 4100000, "hardware_max_khz": 4100000}]
        with mock.patch.object(self.bridge, "read_config", return_value=config), mock.patch.object(self.bridge, "cpu_state", return_value=(policies, 40)), mock.patch.object(self.bridge, "gpu_state", side_effect=ValueError("NVIDIA sensors unavailable")):
            result = self.bridge.state()
        self.assertEqual(result["configured_mode"], "turbo")
        self.assertEqual(result["observed_mode"], "")
        self.assertIsNone(result["gpu_limit_w"])
        self.assertIn("sensors unavailable", result["error"])

    def test_unreadable_config_does_not_hide_working_sensors(self):
        self.bridge.WRAPPER = self.command("wrapper", "exit 0")
        self.bridge.CONFIG = self.root / "config.toml"
        self.bridge.CONFIG.touch()
        with mock.patch.object(self.bridge, "read_config", side_effect=PermissionError("config unreadable")), mock.patch.object(self.bridge, "cpu_state", return_value=([], 45)), mock.patch.object(self.bridge, "gpu_state", return_value={"temp_c": 60, "power_w": 80, "limit_w": 145}):
            result = self.bridge.state()
        self.assertEqual(result["cpu_temp_c"], 45)
        self.assertEqual(result["gpu_temp_c"], 60)
        self.assertEqual(result["observed_mode"], "")
        self.assertIn("config unreadable", result["error"])

    def command(self, name, body):
        path = self.root / name
        path.write_text("#!/bin/sh\n" + body + "\n")
        path.chmod(0o755)
        return str(path)

    def test_cancelled_authorization_reports_failure(self):
        self.bridge.WRAPPER = self.command("wrapper", "echo 'Authorization cancelled' >&2; exit 126")
        with mock.patch.object(self.bridge, "turbo_status", return_value={"turbo_available": True, "turbo_reason": "Measured gain confirmed"}):
            result = self.bridge.apply_profile("turbo")
        self.assertFalse(result["ok"])
        self.assertIn("cancelled", result["error"])
        self.assertFalse(self.bridge.action_state()["busy"])

    def test_turbo_status_uses_fixed_read_only_command(self):
        status = {"turbo_available": True, "turbo_reason": "Measured gain confirmed"}
        with mock.patch.object(self.bridge.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, json.dumps(status))) as run:
            self.assertEqual(self.bridge.turbo_status(), status)
        run.assert_called_once_with([self.bridge.STATUS_BINARY, "calibrate", "--status", "--json"],
                                    capture_output=True, text=True, timeout=3)

    def test_missing_old_malformed_and_rejected_status_prevent_authorization(self):
        marker = self.root / "called"
        self.bridge.WRAPPER = self.command("wrapper", f"touch '{marker}'")
        statuses = [None, "{}", "not json", "[]",
                    json.dumps({"turbo_available": "true", "turbo_reason": "bad type"}),
                    json.dumps({"turbo_available": True}),
                    json.dumps({"turbo_available": True, "turbo_reason": ""}),
                    json.dumps({"turbo_available": True, "turbo_reason": "unsafe\ntext"}),
                    json.dumps({"turbo_available": False, "turbo_reason": "Repeat calibration"})]
        for content in statuses:
            with self.subTest(content=content):
                self.bridge.STATUS_BINARY = ("/nonexistent/zenflow-test-status" if content is None else
                    self.command("status", "printf '%s' " + shlex.quote(content)))
                status = self.bridge.turbo_status()
                self.assertFalse(status["turbo_available"])
                result = self.bridge.apply_profile("turbo")
                self.assertFalse(result["ok"])
                self.assertFalse(marker.exists(), "unverified Turbo must never launch polkit")
        self.bridge.STATUS_BINARY = self.command("status", "echo failure >&2; exit 1")
        self.assertFalse(self.bridge.apply_profile("turbo")["ok"])
        self.assertFalse(marker.exists())

    def test_status_timeout_fails_closed(self):
        with mock.patch.object(self.bridge.subprocess, "run", side_effect=subprocess.TimeoutExpired("status", 3)):
            self.assertFalse(self.bridge.turbo_status()["turbo_available"])

    def test_invalid_mode_never_executes_wrapper(self):
        marker = self.root / "called"
        self.bridge.WRAPPER = self.command("wrapper", f"touch '{marker}'")
        self.assertFalse(self.bridge.apply_profile("turbo; touch injected")["ok"])
        self.assertFalse(marker.exists())

    def test_auto_launches_one_authorization_path_without_applying_first(self):
        marker = self.root / "applied"
        args = self.root / "terminal-args"
        self.bridge.WRAPPER = self.command("wrapper", f"touch '{marker}'")
        self.bridge.TERMINAL = self.command("terminal", f"printf '%s\\n' \"$@\" > '{args}'")
        result = self.bridge.apply_profile("auto")
        deadline = time.monotonic() + 2
        while not args.exists() and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertTrue(result["ok"], result)
        self.assertFalse(marker.exists(), "Auto must not apply a profile before panel authorization")
        self.assertIn("auto-panel", args.read_text().splitlines())
        self.assertFalse(self.bridge.auto_running())

    def test_auto_selects_mode_in_an_existing_manual_tuning_panel(self):
        calls = self.root / "calls"
        self.bridge.WRAPPER = self.command("wrapper", f"printf '%s\\n' \"$@\" > '{calls}'")
        with mock.patch.object(self.bridge, "auto_running", return_value=True), mock.patch.object(self.bridge, "open_panel") as launch:
            result = self.bridge.apply_profile("auto")
        self.assertTrue(result["ok"], result)
        self.assertTrue(calls.exists(), "existing panel must receive an authorized Auto selection")
        self.assertEqual(calls.read_text(), "auto\n")
        launch.assert_not_called()

    def test_cancelled_auto_selection_in_existing_panel_is_reported(self):
        self.bridge.WRAPPER = self.command("wrapper", "echo 'Authorization cancelled' >&2; exit 126")
        with mock.patch.object(self.bridge, "auto_running", return_value=True):
            result = self.bridge.apply_profile("auto")
        self.assertFalse(result["ok"])
        self.assertIn("cancelled", result["error"])

    def test_terminal_launch_error_is_not_reported_as_running_auto(self):
        self.bridge.TERMINAL = "/nonexistent/zenflow-test-terminal"
        self.bridge.WRAPPER = self.command("wrapper", "exit 0")
        result = self.bridge.apply_profile("auto")
        self.assertFalse(result["ok"])
        self.assertFalse(self.bridge.action_state()["busy"])

    def test_terminal_authorization_failure_is_reported_after_launch(self):
        self.bridge.TERMINAL = self.command("terminal", "exit 126")
        result = self.bridge.apply_profile("auto")
        self.assertTrue(result["ok"])
        deadline = time.monotonic() + 2
        while not self.bridge.action_state().get("error") and time.monotonic() < deadline:
            time.sleep(0.01)
        self.assertTrue(self.bridge.action_state().get("error"), "panel exit failure must become a visible error")
