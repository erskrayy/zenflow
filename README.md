# Zenflow

Linux CPU/NVIDIA profile controller with a terminal dashboard, workload-based Auto
selection, a foreground daemon, and Waybar/Hyprland integration. The initial profile
values were chosen for a Ryzen 5 5600 with `amd-pstate-epp` and an RTX 5060; they are
examples to review for your machine, not portable hardware specifications.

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
zenflow hyprland        # Print integration examples
zenflow setup           # Print installation/security guidance; changes nothing
zenflow tui             # Interactive dashboard (also the default on a terminal)
```

Profile-changing commands are `chill`, `active`, `turbo`, `auto`, and
`set <chill|active|turbo|auto>`. They require an administrator-approved privileged
installation. Zenflow does not invoke sudo, prompt for credentials, generate sudoers
rules, or bypass `no-new-privileges`. An unprivileged dashboard/daemon can monitor
and recommend profiles, but cannot apply them.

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

| Profile | CPU governor / EPP | CPU maximum | NVIDIA requests |
| --- | --- | --- | --- |
| Chill | `powersave` / `power` | 2800 MHz | 123 W, graphics clock cap 1500 MHz, persistence off |
| Active | `powersave` / `balance_performance` | driver-reported maximum | 130 W, reset graphics clock lock, persistence off |
| Turbo | `performance` / `performance` | driver-reported maximum | 145 W, reset graphics clock lock, persistence on |

Availability depends on cpufreq interfaces, governor/EPP support, NVIDIA driver and
device limits. Unsupported operations are reported. If the NVIDIA utility is absent,
GPU application is skipped for CPU-only use; a present utility that fails to query a
device or returns invalid telemetry produces an error and pauses Auto. GPU
monitoring/application targets the first GPU; multi-GPU
policy is not implemented. Unknown sensor readings must not be treated as measured
zero values. CPU topology and telemetry remain best-effort on unusual systems.

Automatic memory trimming is disabled in all built-in profiles. An explicitly
enabled `trim_memory` requests kernel compaction and cache dropping; this is
disruptive and is not a performance recommendation. No such operation is run by
tests or local verification.

The Auto engine recognizes selected game, active AI and compiler processes and
combines them with CPU/GPU metrics. A known process must not mask higher measured
load. Upgrades require 600 ms for process signals or 5 s for metric-only signals;
downscaling requires at least 20 s (or a larger configured delay). The initial
decision is immediate. Load thresholds and poll/downscale intervals are validated;
recommendations are acknowledged as applied only after a successful application.
First-sample CPU utilization and short-lived process detection remain estimates.

Status/Waybar show the **configured** selection and an Auto **recommendation**;
they are not proof of a successful application by another process. Verify actual
governor, limits and clocks separately during administrator-supervised acceptance.

TUI keys: `1`/`c` Chill, `2`/`a` Active, `3`/`t` Turbo, `4`/Space Auto,
`r` refresh, `s` installation guidance, `q`/Esc quit. Terminal state is restored
on normal exit and recoverable errors. A fatal process kill cannot run cleanup.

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
4. Choose a narrow authorization boundary. A separately audited helper accepting
   only fixed profile identifiers and a root-owned system unit are possible designs;
   neither a privilege-granting helper nor polkit policy is shipped here. Avoid
   generic root access to the whole CLI and never grant blanket passwordless access.
5. Perform supervised hardware acceptance and decide an explicit rollback profile
   before enabling unattended application. Review service ordering, single-instance
   ownership, shutdown behavior and logging. Preserve the previous executable and
   configuration so an administrator can stop the new controller and restore them.

This is a deployment design, not a ready-to-install privilege policy. Production
authorization, service installation, performance, thermals, hardware writes and
hardware rollback require separate review and testing. Local development verification
does not modify the existing installation or any system authorization.
