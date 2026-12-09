#!/usr/bin/env python3
"""Show only the Zenflow Waybar on an empty Hyprland desktop."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import select
import signal
import socket
import subprocess
import sys


def desktop_visible(monitors, clients, output):
    monitor = next((m for m in monitors if m["name"] == output), None)
    if monitor is None or monitor.get("disabled", False) or not monitor.get("dpmsStatus", True):
        return False
    workspaces = {monitor["activeWorkspace"]["id"]}
    special = monitor.get("specialWorkspace", {}).get("id", 0)
    if special:
        workspaces.add(special)
    return not any(
        client.get("mapped", True) and not client.get("hidden", False)
        and (client.get("workspace", {}).get("id") in workspaces
             or (client.get("pinned", False) and client.get("monitor") == monitor["id"]))
        for client in clients
    )


def query(name):
    return json.loads(subprocess.check_output(
        ["hyprctl", "-j", name], text=True, stderr=subprocess.DEVNULL, timeout=2))


def signal_ready(pid):
    try:
        status = Path(f"/proc/{pid}/status").read_text()
        mask = next(line.split()[1] for line in status.splitlines() if line.startswith("SigCgt:"))
        return bool(int(mask, 16) & (1 << (signal.SIGUSR1 - 1)))
    except (OSError, StopIteration):
        return False


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--config", type=Path, default=Path.home() / ".config/waybar/zenflow.jsonc")
    parser.add_argument("--style", type=Path, default=Path.home() / ".config/waybar/zenflow.css")
    args = parser.parse_args()
    config = json.loads(args.config.read_text())
    if config.get("start_hidden") is not True or not isinstance(config.get("output"), str):
        raise ValueError("The widget needs start_hidden=true and one output name")
    if config.get("on-sigusr1", "toggle") != "toggle":
        raise ValueError("The widget needs on-sigusr1=toggle")
    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}"))
    signature = os.environ["HYPRLAND_INSTANCE_SIGNATURE"]
    with (runtime / f"zenflow-widget-{signature}.lock").open("w") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return 0
        with socket.socket(socket.AF_UNIX) as events:
            events.connect(str(runtime / "hypr" / signature / ".socket2.sock"))
            child = subprocess.Popen(["waybar", "-c", str(args.config), "-s", str(args.style)])
            running = True

            def stop(_signal, _frame):
                nonlocal running
                running = False

            signal.signal(signal.SIGTERM, stop)
            signal.signal(signal.SIGINT, stop)
            visible = False
            print("Zenflow desktop widget: hidden until the desktop is empty", flush=True)
            try:
                while running and child.poll() is None:
                    try:
                        desired = desktop_visible(query("monitors"), query("clients"), config["output"])
                    except (OSError, ValueError, KeyError, subprocess.SubprocessError):
                        desired = False  # Unavailable compositor state must hide the widget.
                    ready = signal_ready(child.pid)
                    if ready and desired != visible:
                        child.send_signal(signal.SIGUSR1)
                        visible = desired
                        print(json.dumps({"visible": visible, "output": config["output"]}), flush=True)
                    readable, _, _ = select.select([events], [], [], 2 if ready else 0.1)
                    if readable and not events.recv(65536):
                        break
            finally:
                if child.poll() is None:
                    child.terminate()
                try:
                    child.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    child.kill()
                    child.wait()
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError) as error:
        print(f"Zenflow widget: {error}", file=sys.stderr)
        sys.exit(1)
