"""Pure visibility policy tests; no compositor, processes or user files touched."""
import importlib.util
from pathlib import Path
import unittest


class DesktopVisibilityTests(unittest.TestCase):
    def setUp(self):
        script = Path(__file__).resolve().parents[1] / "scripts/zenflow-desktop-widget.py"
        self.assertTrue(script.is_file(), "desktop visibility controller is missing")
        spec = importlib.util.spec_from_file_location("desktop_widget", script)
        self.module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.module)
        self.monitors = [{"name": "DP-2", "id": 0, "activeWorkspace": {"id": 4},
                          "specialWorkspace": {"id": 0}}]

    def client(self, workspace=4, monitor=0, **extra):
        return {"workspace": {"id": workspace}, "monitor": monitor,
                "mapped": True, "hidden": False, "pinned": False, **extra}

    def test_empty_desktop_shows_widget(self):
        self.assertTrue(self.module.desktop_visible(self.monitors, [], "DP-2"))

    def test_visible_application_hides_widget(self):
        self.assertFalse(self.module.desktop_visible(self.monitors, [self.client()], "DP-2"))

    def test_other_workspaces_and_monitors_do_not_hide_widget(self):
        clients = [self.client(5), self.client(1, monitor=1)]
        self.assertTrue(self.module.desktop_visible(self.monitors, clients, "DP-2"))

    def test_pinned_window_on_target_monitor_hides_widget(self):
        self.assertFalse(self.module.desktop_visible(self.monitors,
                         [self.client(5, pinned=True)], "DP-2"))
        self.assertTrue(self.module.desktop_visible(self.monitors,
                        [self.client(1, monitor=1, pinned=True)], "DP-2"))

    def test_hidden_and_unmapped_windows_do_not_hide_widget(self):
        clients = [self.client(hidden=True), self.client(mapped=False)]
        self.assertTrue(self.module.desktop_visible(self.monitors, clients, "DP-2"))

    def test_visible_special_workspace_hides_widget(self):
        self.monitors[0]["specialWorkspace"]["id"] = -99
        self.assertFalse(self.module.desktop_visible(self.monitors,
                         [self.client(-99)], "DP-2"))

    def test_missing_or_disabled_monitor_hides_widget(self):
        self.assertFalse(self.module.desktop_visible([], [], "DP-2"))
        self.monitors[0]["disabled"] = True
        self.assertFalse(self.module.desktop_visible(self.monitors, [], "DP-2"))

    def test_sleeping_monitor_hides_widget(self):
        self.monitors[0]["dpmsStatus"] = False
        self.assertFalse(self.module.desktop_visible(self.monitors, [], "DP-2"))


if __name__ == "__main__":
    unittest.main()
