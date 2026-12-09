# Zenflow

Linux performance profile controller for CPUs and NVIDIA/AMD GPUs, with a terminal dashboard, workload-based Auto
selection, a foreground daemon, and Waybar/Hyprland integration. New installations
generate profiles from the CPU governors/EPP shared by all policies and the
GPU's supported power range. Existing profiles are preserved on upgrade.

## Release installation

The development prerelease is `v0.1.0-dev.2` in
[`erskrayy/zenflow`](https://github.com/erskrayy/zenflow/releases/tag/v0.1.0-dev.2).
Use the pinned tag below: GitHub's `releases/latest` endpoint excludes prereleases.
This is an early development build; review the hardware support and limitations below.

```sh
curl -fsSL https://github.com/erskrayy/zenflow/releases/download/v0.1.0-dev.2/install.sh | bash
```

The installer starts immediately in the terminal, downloads and verifies the
package, then requests administrator authorization for installation. The repository
and dev version are already set; no additional arguments or text viewer are needed.
Use `--repo` and `--version` only to override those defaults.

The bootstrap downloads a ready-made `x86_64-unknown-linux-musl` package and checks
its SHA-256 against the manifest from the same HTTPS release before extraction.
The manifest detects corruption; it is not an independent publisher signature.
Archive paths, file types, required contents and size are checked before use.
Only the final system installation requests normal polkit administrator approval.
No profile is applied, no service is enabled, and no user shell configuration is
edited during installation. Replaced installed payloads are saved under
`/var/backups/zenflow`; existing system profiles are kept.

Requirements: Linux x86_64, bash, curl, tar, sha256sum, Python 3.11+ with `tomllib`,
polkit (`pkexec`) and util-linux (`flock`). AMD GPUs use the kernel `amdgpu`
driver's sysfs/hwmon interfaces, without `nvidia-smi` or ROCm. A working cpufreq interface is required
to generate tunable CPU profiles. NVIDIA tuning requires its working driver and
`nvidia-smi`; a CPU-only system does not require NVIDIA tools. The optional desktop
panel launcher uses Kitty. The static release target avoids a dependency on the
glibc version used by the developer's local GNU build.

```sh
zenflow status
zenflow chill                 # normal polkit authorization
zenflow active
zenflow turbo
zenflow auto                  # applies one recommendation
zenflow tui                   # continuous Auto while its panel is open and Auto selected
zenflow auto-panel            # one authorization: choose Auto and keep its panel open
zenflow unlock                # authorize profile changes until this login session ends
```

`zenflow unlock` requests administrator approval once for the active local login
session. Later Zenflow profile changes in that session do not prompt again. The
grant is tied to logind's session identity and expires on logout or reboot. Programs
running as that user, including desktop user services, can use the grant while the
authorized local session is active; other users cannot. Add `zenflow unlock` to your
desktop's login autostart to receive the prompt when you sign in. It does not
grant permission to run arbitrary commands as root.

`zenflow generate-config` prints a new hardware-adapted TOML configuration without
writing files or applying settings. GPU power profiles use the allowed integer
minimum, midpoint and maximum. Clock locks and persistence are unchanged in new
profiles. Old TOML files with explicit persistence booleans retain their historical
GPU clock-reset behavior; new files explicitly set `gpu_reset_clocks = false`.
GPU selection targets NVIDIA index 0 when an NVIDIA GPU is present, otherwise the
first AMD card exposed by `amdgpu`. Intel GPU control and multi-GPU selection are
not implemented. Unsupported sensors or driver capabilities may
prevent telemetry or an explicit profile setting; this is reported as an error.

AMD support uses the kernel's `amdgpu` sysfs/hwmon interfaces for telemetry and
bounded power-cap control. It currently requires GPU/VRAM utilization, VRAM size,
temperature, power/cap and clock sensors, typically exposed by supported discrete
Radeon cards. Missing readings are reported as unavailable and pause Auto.
Cards/APUs without these interfaces are not fully supported. NVIDIA clock-lock,
reset and persistence options are rejected on AMD before changing CPU settings;
generated AMD profiles request power caps only. Existing NVIDIA-specific profiles
must be regenerated or adapted when moving to AMD. Fan control and overclocking
are not implemented. Units and fixtures follow the
[kernel AMDGPU documentation](https://docs.kernel.org/gpu/amdgpu/thermal.html).
AMD is tested with synthetic sysfs devices, not physical Radeon hardware.

Optional NVIDIA core offsets use the system NVML library. Set
`gpu_core_offset_mhz = 30` in `[turbo]` and `gpu_core_offset_mhz = 0` in both
`[active]` and `[chill]`. This is an actual clock offset, separate from a power
limit or clock cap. Values are restricted to 0..30 MHz; no voltage or memory
overclocking is performed. The driver must support the offset API and permit
writes. Generated profiles leave offsets unset, including on AMD. A small offset
is not a stability guarantee; the performance gain may be negligible.

Auto now requires 85% GPU or 75% total CPU utilization for metric-driven Turbo
by default; configured thresholds remain respected. A recognized heavy process
at idle requests Active until measurable load appears. Sustained-load upgrade
and delayed-downshift checks remain in place. Auto immediately limits the mode
to Active at GPU 75°C or CPU 85°C, and Chill at GPU 83°C or CPU 95°C. It permits
Turbo again only after cooling to GPU 68°C and CPU 78°C. Positive offsets are
also rejected when applying a profile at GPU 75°C or above. These are policy
thresholds, not damage limits. Temperature-based downshifts require a running
privileged Auto panel/daemon; manual Turbo is not continuously regulated, and
closing the panel does not reset its last hardware settings. Use Active/Chill
to explicitly remove an offset. Missing telemetry pauses normal Auto operation.

### Optional DarkShadow control-center card

The release installs `zenflow-shell` in `/usr/local/bin` and the reusable card at
`/usr/local/share/zenflow/darkshadow/ZenflowCard.qml`. The card uses DarkShadow's
native `Look`, `Fonts`, `MIcon`, `Sfx` and the containing panel's color properties.
It is an optional component, not a complete shell replacement. Copy it beside the
shell's other QML components and add a `ZenflowCard` using that panel's palette:

```qml
ZenflowCard {
    width: parent.width
    tones: yourPanelPalette
    active: yourControlCenterIsOpen
}
```

Replace the two QML names above with the existing control center's palette and
open-state objects. Close the shell's exclusive keyboard overlay on
`actionRequested` so polkit can receive input. The installer does not patch
desktop configuration or key bindings. CPU-only telemetry and missing EPP are supported; ambiguous measured
profiles are left unidentified rather than guessed from the selected mode.

### Building a release locally

```sh
rustup target add x86_64-unknown-linux-musl
# Install the distribution's musl C compiler/toolchain first.
cargo build --release --locked --target x86_64-unknown-linux-musl
python3 -I -B scripts/package-release.py \
  --binary target/x86_64-unknown-linux-musl/release/zenflow \
  --version v0.1.0-dev.2 --output dist
(cd dist && sha256sum -c SHA256SUMS)
```

The CI workflow runs Rust and Python checks. The release workflow runs them again,
builds the static target and uploads `install.sh`, `SHA256SUMS` and the package
when an explicitly pushed version tag matches `Cargo.toml`. Local HTTP-fixture
tests cover downloading, checksum rejection, unsafe archives and staged repeated
installation without root or changes to real hardware.
Tags with a prerelease suffix, such as `-dev.1`, are published as GitHub prereleases
and are not marked as the latest stable release.

**Changing profiles changes system hardware settings.** This project does not
guarantee performance, temperature, noise, fan-stop behavior, or freedom from
throttling. It does not directly control fans. Drivers and firmware can reject
individual operations; a failed profile can leave some settings changed. There is
no automatic hardware rollback or restoration on exit.

## Build and local checks

Use a Rust toolchain supporting edition 2024 and the dependency versions in
`Cargo.lock`. No installation or privileged operation is part of a build.

```sh
CARGO_BUILD_JOBS=2 cargo check --locked
CARGO_BUILD_JOBS=2 cargo test --locked
CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -- -D warnings
cargo fmt --check
CARGO_BUILD_JOBS=2 cargo build --locked --release
python3 -m unittest discover -s tests -p test_desktop_widget.py
```

Use `--offline` when dependencies are cached. To preserve an existing build used by
an installation, set `CARGO_TARGET_DIR` to a separate directory for every command.
The executable is then `$CARGO_TARGET_DIR/release/zenflow`.

Tests use synthetic state, in-memory hardware doubles and temporary local fixtures.
They must not run real profile commands, GPU mutations, cache operations, service
changes or privilege escalation. Passing these checks is **not hardware acceptance**.

## Commands

```sh
zenflow --help
zenflow status          # Read sensors and show configured selection
zenflow waybar          # One JSON object for a Waybar custom module
zenflow waybar --watch  # Continuous JSON, sampled CPU, stable Auto history
zenflow select auto    # Save a user monitor preference; no hardware application
zenflow hyprland        # Print integration examples
zenflow setup           # Print installation/security guidance; changes nothing
zenflow tui             # Interactive dashboard (also the default on a terminal)
```

Profile-changing commands are `chill`, `active`, `turbo`, `auto`, and
`set <chill|active|turbo|auto>`. They require an administrator-approved privileged
installation. Zenflow does not invoke sudo, prompt for credentials, generate sudoers
rules, or bypass `no-new-privileges`. An unprivileged dashboard/daemon can monitor
and recommend profiles, but cannot apply them.

`select <chill|active|turbo|auto>` is a separate, unprivileged monitor preference:
it saves only the user's selection, never applies hardware settings, and refuses
root use. The unprivileged TUI uses this same behavior for its profile keys.
This does not change a root daemon's `/etc/zenflow/config.toml` selection.

`auto` preserves Auto as the configured selection and evaluates one concrete
profile. Continued automatic application requires a running privileged daemon or
TUI using the same protected configuration. `daemon` runs in the foreground; it
does not install a service. It reloads configuration between polls, only tunes while
Auto is selected, and leaves hardware settings unchanged when it stops. Applying
entry points use a nonblocking lock beside the configuration to serialize reload,
application and persistence. Still use one Auto controller: independent controllers
have separate workload histories and hysteresis timers.

`service install|start|stop|status|uninstall` manages a **user** systemd service.
Install writes a user unit and enables/starts it. These are explicit lifecycle
operations, not part of a build/test or `setup`. A user service does not grant
hardware access; without root it remains a monitor. It is not a privileged
installation mechanism. Service errors produce a failing exit status.

## Configuration and profiles

Unprivileged configuration: `$XDG_CONFIG_HOME/zenflow/config.toml`, or
`~/.config/zenflow/config.toml` if XDG_CONFIG_HOME is unset. Privileged execution
uses `/etc/zenflow/config.toml`, not a user's home configuration. Information-only
commands do not create configuration. Missing configuration uses built-in defaults;
invalid/unreadable configuration is reported rather than replaced. Saving a
selection validates the configuration and uses an atomic file replacement.

| Profile | CPU governor / EPP | CPU maximum | GPU power requests |
| --- | --- | --- | --- |
| Chill | available power-saving governor / `power` if supported | unchanged | device-supported integer minimum |
| Active | available balanced governor / `balance_performance` if supported | unchanged | midpoint of the device-supported integer range |
| Turbo | available performance governor / `performance` if supported | unchanged | device-supported integer maximum |

These profiles are generated from the detected hardware during a new installation.
GPU clocks and persistence remain unchanged. If no supported NVIDIA power range is
available, generated profiles omit GPU settings. Existing configurations are preserved.

Availability depends on cpufreq interfaces, governor/EPP support, NVIDIA driver and
device limits. Unsupported operations are reported. CPU-only profiles leave GPU
settings unchanged; explicit GPU requests require a supported device. Failed NVIDIA
queries or missing/invalid AMD telemetry produce an error and pause Auto. GPU
monitoring/application targets one GPU; multi-GPU
policy is not implemented. Unknown sensor readings must not be treated as measured
zero values. CPU topology and telemetry remain best-effort on unusual systems.

Automatic memory trimming is disabled in all built-in profiles. An explicitly
enabled `trim_memory` requests kernel compaction and cache dropping; this is
disruptive and is not a performance recommendation. No such operation is run by
tests or local verification.

The Auto engine recognizes active games, AI runners and compiler processes using
executable names and activity thresholds. Launchers such as gamescope, Proton and
Wine helpers alone are not workload signals. CPU load requires two spaced samples;
an unsampled first reading cannot trigger application. GPU utilization is evaluated
independently of wattage so an existing power/clock cap cannot trap Auto in Chill.
A known process must not mask higher measured load. Upgrades require 600 ms for
process signals or 5 s for metric-only signals;
downscaling requires at least 20 s (or a larger configured delay). The
downscale interval tolerates alternating lower load levels and selects the highest
level seen during that interval; load returning to the current level cancels it. The initial
decision is immediate. Load thresholds and poll/downscale intervals are validated;
recommendations are acknowledged as applied only after a successful application.
Telemetry interruptions restart stabilization. Short-lived process detection and
process activity thresholds remain estimates rather than per-application GPU accounting.

The optional AI configuration (`auto.ai_base_url`, `auto.ai_model`, `auto.ai_key_env`,
or corresponding `ZENFLOW_AI_*` environment variables) provides daemon log notes
only. It cannot replace the offline target, bypass hysteresis, or acknowledge an
application. Requests run in a background thread at most once per 60 seconds,
including failed requests, outside the application lock. Config changes reload
the advisor. No remote request is made without opt-in configuration and a key;
the widget and TUI do not call AI.

Status/Waybar show the **configured** selection and an Auto **recommendation**;
they are not proof of a successful application by another process. Verify actual
governor, limits and clocks separately during administrator-supervised acceptance.

TUI keys: `1`/`c` Chill, `2`/`a` Active, `3`/`t` Turbo, `4`/Space Auto,
`r` refresh, `s` installation guidance, `q`/Esc quit. Terminal state is restored
on normal exit and recoverable errors. A fatal process kill cannot run cleanup.

## Waybar widget for Hyprland

`zenflow hyprland` prints the module and hotkeys. Add `custom/zenflow` to the
existing Waybar `modules-right` array and configure:

```jsonc
"custom/zenflow": {
  "exec": "zenflow waybar --watch",
  "return-type": "json",
  "restart-interval": 5,
  "exec-on-event": false,
  "format": "{}",
  "tooltip": true,
  "on-click": "kitty -e zenflow tui",
  "on-click-right": "kitty --class zenflow -e zenflow auto-panel"
}
```

Use your terminal in place of kitty if needed. Do not add `interval` or `signal`
to this continuously running module. Every line is explicitly flushed JSON.
The panel shows `Auto→Chill` (or another stable recommendation) and GPU watts;
the tooltip includes CPU load/temperature/frequency, GPU telemetry, RAM, config
path, and monitoring status. Missing sensors remain unknown. Class arrays expose
`auto`, `recommended-chill|active|turbo`, `monitor-only`, `warming`, and `error`.
All dynamic tooltip text is escaped for Pango markup.

This widget samples the current user's configuration and workload history. It
does **not** receive confirmations from another daemon. JSON `configured_mode`
and `recommended_mode` are separate; `application` is `monitor-only` for a user
or `unconfirmed` for root, never `applied`. Malformed live configuration produces
an error indicator and recovers after correction without replacing the file.
Left-click opens the TUI; right-click selects Auto monitoring. Super+F1/F2/F3/F4
in the generated Hyprland example select Chill/Active/Turbo/Auto monitoring;
Super+F5 opens the dashboard. Hardware application keeps the separate privileged
installation boundary described below.

### Show only on the empty desktop

For a separate widget beside an existing panel, use
`scripts/zenflow-desktop-widget.py`. It uses Python's standard library and the
current Hyprland session. Create `~/.config/waybar/zenflow.jsonc` with one
`custom/zenflow` module, using the module configuration above, and these bar
settings:

```jsonc
{
  "name": "zenflow-widget",
  "output": "DP-2",
  "layer": "bottom",
  "position": "bottom",
  "exclusive": false,
  "start_hidden": true,
  "on-sigusr1": "toggle",
  "modules-left": [],
  "modules-center": [],
  "modules-right": ["custom/zenflow"],
  "custom/zenflow": {
    "exec": "zenflow waybar --watch",
    "return-type": "json",
    "restart-interval": 5,
    "exec-on-event": false,
    "format": "{}",
    "tooltip": true,
    "on-click": "kitty --class zenflow -e zenflow tui",
    "on-click-right": "kitty --class zenflow -e zenflow auto-panel"
  }
}
```

Replace `DP-2` with the desired monitor name and provide your existing Waybar
stylesheet as `~/.config/waybar/zenflow.css`. Start the controller instead of
launching that bar directly:

```sh
python3 scripts/zenflow-desktop-widget.py
```

The controller shows the widget only when the monitor's current workspace has
no visible application windows. Pinned windows and an open special workspace
also hide it; windows on other workspaces or monitors do not. Opening the TUI
hides the widget until the window closes. A session lock prevents duplicate
controllers, and unavailable compositor state keeps the widget hidden. For
autostart, launch this controller from the existing Hyprland startup hook.
`--config` and `--style` accept alternative file paths.

The watch producer ignores Waybar's `SIGRTMIN+8` workspace-refresh signal:
desktop helpers that also match its `waybar` subcommand must not terminate the
continuous stream or reset its recommendation history.

## Administrator-reviewed installation design

The old suggestion to authorize the development binary with passwordless sudo was
unsafe. **Never authorize a binary under a user-writable project, home, build,
symlink target or parent directory.** A user who can replace that executable can
replace what runs as root. Existing authorization rules must be reviewed and
removed by an administrator; this program does not change them.

A safer deployment boundary requires all of the following administrator work:

1. Review this source and the built artifact. Deploy a fixed copy such as
   `/usr/local/libexec/zenflow`, owned by root, executable but not writable by other
   users. Every parent directory, dependency and resolved executable must be
   protected from replacement. Do not point the installation at `target/release`.
2. Prepare `/etc/zenflow/config.toml` and its directories as root-owned and not
   group/world writable. Review every profile against the actual machine's supported
   governors, frequency and power limits. Do not load a user's TOML into root tuning.
3. Review trusted NVIDIA executable resolution and the launch environment. Do not
   run privileged commands through a user-controlled PATH, shell, plugin or script.
4. Review the installed fixed-action `zenflow-apply` helper and `org.zenflow` polkit
   policy. Optional `zenflow unlock` grants only those actions to the current active
   local login session. It does not authorize arbitrary commands or user binaries.
5. Perform supervised hardware acceptance and decide an explicit rollback profile
   before enabling unattended application. Review service ordering, single-instance
   ownership, shutdown behavior and logging. Preserve the previous executable and
   configuration so an administrator can stop the new controller and restore them.

Production authorization, service installation, performance, thermals, hardware writes and
hardware rollback require separate review and testing. Build and automated test
commands do not modify an existing installation or any system authorization.
