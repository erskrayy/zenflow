# Zenflow Waybar and Auto Implementation Plan

> **For agentic workers:** Use executing-plans inline. Existing dirty state is
> backed up under `/home/erskrayy/Backups/zenflow-before-waybar-20261206-083449.tar.gz`.

**Goal:** Deliver a useful Hyprland Waybar widget and reliable offline Auto.
**Architecture:** Keep the Rust CLI and privilege boundary. Share deterministic
Auto decisions between daemon, TUI and a persistent, monitor-only Waybar stream.
**Tech Stack:** Existing Rust, sysinfo, serde_json, Waybar and Hyprland.
**Spec:** `docs/superpowers/specs/2026-12-05-zenflow-waybar-auto-design.md`.

## Global constraints

- Preserve user changes; do not reset, stash, commit, or change authorization.
- No new dependency or GUI toolkit. No hardware mutation during verification.
- Configured, recommended and successfully applied are separate concepts.

## Review focus

- GPU load at low wattage must not get stuck in Chill.
- Idle launchers and similarly named processes must not force Turbo.
- CPU warm-up, transient load and telemetry loss must preserve hysteresis.
- Monitor selection and widget refresh must not grant tuning privileges.
- Watch reloads, JSON escaping and missing sensors must remain valid output.

## Tasks

### 1. Auto signals and sampling

Files: `src/auto.rs`, `src/main.rs`, `src/tui/app.rs`.
Interfaces: `AutoEngine::evaluate`, `recommend`, `cpu_usage`, `warm_up`;
private process classifier accepts executable name, argv and process CPU usage.

- [x] Add regression cases for GPU load independent of watts, CPU warm-up,
  process allowlist/activity, telemetry recovery and monitor hysteresis.
- [x] Run failing tests, then implement sampled CPU input, narrower workload
  classification, monitor history and proper stabilization resets.
- [x] Route daemon and TUI monitors through recommendation history; retain
  root-only application acknowledgement and retry behavior.

### 2. Widget and monitor controls

Files: `src/waybar.rs`, `src/main.rs`, `src/config.rs`, `tests/cli.rs`.
Interfaces: `waybar --watch`, `select <mode>`, JSON with configured/recommended
mode, telemetry, source path and application status.

- [x] Add failing CLI tests for selecting monitor preference, streaming JSON,
  malformed live reload recovery, no configuration writes from read-only output.
- [x] Implement persistent sampling, escaped tooltips, scoped CSS classes and
  visible monitoring status. Keep existing one-shot JSON and root-only commands.
- [x] Make Hyprland examples use kitty and monitor-select hotkeys.

### 3. AI advisory and desktop delivery

Files: `src/ai.rs`, `src/main.rs`, `README.md`; existing Waybar/Hyprland config.

- [x] Test AI note cannot mutate deterministic decisions and requests are
  rate-limited even after failure; implement advisory calls outside the lock.
- [x] Run fmt, locked offline check/test/clippy and release build in separate
  target directory. Validate CLI and two or more real watch messages.
- [x] Install verified user binary, update existing Zenflow desktop entries,
  validate configuration, and refresh only Zenflow/Waybar if running.
- [x] Inspect actual output/rendering where the current graphical session permits.
- [x] Report test results and limits of unprivileged monitoring.

### 4. Desktop-only behavior and review follow-up

- [x] Preserve stabilization for a continuous target when metric/process evidence
  alternates; give the 600 ms process shortcut its own uninterrupted evidence.
- [x] Preserve the 60-second AI request deadline across configuration reloads;
  discard unhealthy, stale-configuration or contradictory advice.
- [x] Reproduce the desktop workspace helper's refresh signal terminating the
  watch producer, fix it, and verify the real signal in the CLI regression.
- [x] Add seven pure desktop-visibility tests and a session-scoped controller.
- [x] Verify empty desktop → open application → close application in Hyprland.
- [x] Verify hover tooltip, native left/right mouse clicks and Super+F1–F5.

## Completion record, 2026-12-06

The final source passed `cargo fmt --check`, locked offline check, Clippy with
`--all-targets -- -D warnings`, 45 Rust unit tests and 8 CLI tests, and an
optimized release build. All seven Python visibility tests and Python compilation
also passed. Build output stayed in `/tmp/opencode/zenflow-build`; final command
logs are `/tmp/opencode/zenflow-desktop-final-{0..7}.log`.

Focused review confirmed the three reported hysteresis/AI findings resolved.
The previous CLI test failures were observed before the corresponding fixes.
Live telemetry emitted multiple valid flushed frames with sampled CPU and
monitor-only status. The installed executable was atomically replaced from the
verified build, and the existing unprivileged `zenflow.service` was restarted.
The original executable and active `user.lua` are backed up under
`/home/erskrayy/Backups/zenflow-before-waybar-20261206-083449/`.

Active desktop files:

- `~/.config/hypr/user.lua`: monitor-selection bindings and widget startup.
- `~/.config/waybar/zenflow.jsonc` and `zenflow.css`: compact desktop-only widget.
- `~/.local/bin/zenflow-widget`: installed standard-library controller.

The existing main Waybar module/style and legacy Hyprland example were updated
earlier; Quickshell remains the primary panel. Lua validation, Hyprland reload
and `hyprctl configerrors` succeeded with no configuration errors.

Native acceptance used an unused temporary workspace on `DP-2`. It confirmed:

- The widget renders on the empty desktop and hides while a real TUI window is
  visible, then returns when that window closes.
- The hover tooltip is readable and states monitoring-only status.
- Right-click selects Auto monitoring; left-click opens the TUI and hides the
  widget while that window is open.
- Super+F1/F2/F3/F4 select Chill/Active/Turbo/Auto; Super+F5 opens the TUI.
- The original Turbo selection and configuration bytes were preserved after
  testing, and the original workspace, monitor focus and cursor were restored.

Native acceptance output is `/tmp/opencode/zenflow-desktop-acceptance.json`;
screenshots are `zenflow-desktop-visible.png`, `zenflow-desktop-hidden.png` and
`zenflow-tooltip-final.png` in the same directory. The temporary input helper
was terminated after verification.

No commit or push was made. No hardware settings or authorization rules were
changed. Privileged application, performance, thermals and remote AI answer
quality remain unverified; the installed user daemon and widget only monitor.
