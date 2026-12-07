# Zenflow: Waybar widget and reliable Auto mode

## Intent

Make Zenflow practical in a Hyprland desktop: expose a compact Waybar status
widget and make Auto choose profiles from stable, relevant workload signals
instead of reacting to stale process names or an optional remote AI response.

## Goals

- Keep the existing `zenflow waybar` one-shot JSON interface.
- Show configured mode, effective Auto recommendation, CPU/GPU telemetry, and
  a useful tooltip in Waybar.
- Keep the existing Hyprland hotkey and Waybar example, updating them for the
  final widget behavior.
- Make deterministic Auto the authority for profile application.
- Preserve hysteresis and retry behavior when application fails.
- Treat optional AI as advisory only; it must not bypass Auto's safety delays
  or directly change the selected mode.
- Add focused tests for process matching, telemetry decisions, and widget JSON.

## Non-goals and anti-goals

- No standalone GUI window or new GUI toolkit.
- No automatic sudo, polkit rule, service privilege change, or hardware rollback.
- No persistence of a transient Auto recommendation as the configured mode.
- No remote AI request on every Waybar refresh or every daemon poll.
- Do not treat a launcher, sleeping helper, or unrelated process with a broad
  matching name as proof of an active heavy workload.

## Constraints

- Existing uncommitted changes in `Cargo.toml`, `Cargo.lock`, `src/auto.rs`,
  `src/config.rs`, `src/main.rs`, and `src/ai.rs` are user work and must be
  preserved.
- The current Rust CLI, `sysinfo` telemetry, and Waybar JSON output remain the
  integration boundaries.
- Unprivileged sessions may monitor and recommend but may not apply profiles.

## Approaches

1. **Waybar custom module (selected)** — extend the existing JSON output and
   Hyprland example. This is low-risk, dependency-free, and matches the
   current architecture.
2. **Standalone floating widget** — would provide richer controls but requires
   a GUI runtime, lifecycle management, and more privilege-related edge cases.
3. **Both** — useful later, but unnecessary until the status contract and Auto
   behavior are reliable.

## Design

### Waybar status

`src/waybar.rs` will continue to emit one JSON object. The text remains short
and stable for the panel. The tooltip will distinguish:

- configured selection (`Chill`, `Active`, `Turbo`, or `Auto`);
- transient effective recommendation when configured mode is `Auto`;
- CPU load/temperature and GPU load/power/temperature when available;
- monitor-only or telemetry-unavailable state where relevant.

The Hyprland output will include the existing profile hotkeys and a Waybar
`custom/zenflow` example using `return-type: json`. Clicking opens the TUI;
right-click selects Auto, subject to the existing privilege policy. The widget
will never claim that a recommendation was successfully applied.

### Auto decision pipeline

The pipeline remains deterministic and ordered:

1. Read current telemetry.
2. Refresh and inspect processes on the existing bounded cadence.
3. Accept explicit process signals only when the process is a relevant active
   workload, not merely a long-lived launcher or helper.
4. Combine the strongest valid process signal with CPU/GPU telemetry.
5. Apply the existing upgrade/downscale hysteresis.
6. Apply the profile only after the decision is stable; acknowledge it only
   after the hardware operation succeeds.

Process matching will use narrower names/arguments and an activity threshold
for game, AI, and compiler signals. Measured telemetry remains able to request
a higher mode and cannot be hidden by a weak process match. Thresholds and
delays stay configurable and continue to be validated.

### Optional AI advisor

The existing AI configuration remains opt-in. If enabled, the advisor may be
queried at a bounded, non-blocking-enough cadence for a supplementary note, but
its result is not allowed to overwrite the deterministic target, shorten
hysteresis, or trigger an application. Invalid, unavailable, or contradictory
AI output is ignored. Auto must work fully offline.

## Verification

- `cargo fmt --check`
- `CARGO_BUILD_JOBS=2 cargo check --locked`
- `CARGO_BUILD_JOBS=2 cargo test --locked`
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -- -D warnings`
- Run `zenflow waybar` against fixture/config paths where possible and inspect
  the JSON fields without applying hardware changes.

## Builder decisions left

- Choose exact process allowlists and activity thresholds from the existing
  process scanner and tests.
- Keep the public JSON compact while making tooltip text sufficiently useful.
- Preserve the current CLI and config format unless a narrowly scoped,
  backwards-compatible Auto setting is required by the tests.

## Resumed implementation decisions, 2026-12-06

- Waybar monitors the current user's configuration, identified in its tooltip.
  No privileged daemon IPC is introduced. Applied hardware state is explicitly
  unconfirmed; a recommendation is never presented as an application.
- `zenflow waybar --watch` maintains an in-process recommendation history and
  reloads configuration. One-shot output remains available.
- `zenflow select <mode>` saves a monitor preference without hardware writes.
  Right-click selects Auto using this command; existing applying commands keep
  their privilege boundary. An unprivileged TUI uses the same monitor selection.
- CPU counters are sampled over an interval; a first unsampled reading is
  unknown and cannot trigger tuning. The watch stream exposes warm-up status.
- Optional AI feedback is rate-limited and advisory only, outside the application
  lock. No AI request runs while telemetry is unavailable.
- Preserve existing desktop style; add only scoped widget colors/classes and
  update the user's existing module rather than duplicating it.

## Desktop visibility clarification, 2026-12-06

- The user requested the widget only on the wallpaper after closing all windows
  on that workspace. An open application hides it; closing the last window
  restores it. Other workspaces and monitors do not affect this decision.
- The active desktop uses Quickshell and Lua Hyprland configuration. A separate
  compact Waybar on `DP-2`, on the bottom layer without reserved space, reuses
  the existing custom module and visual style. It starts hidden.
- A Python standard-library controller subscribes to Hyprland events, checks
  visible/pinned/special-workspace windows, and toggles only its own Waybar.
  A session lock prevents duplicate instances. Missing compositor state hides
  the widget. The active `user.lua` startup hook launches the controller.
- Live acceptance must cover empty/open/closed states, hover tooltip, actual
  left/right clicks, and Super+F1 through Super+F5. Restore the original monitor
  selection, workspace, focus and cursor after the checks.
