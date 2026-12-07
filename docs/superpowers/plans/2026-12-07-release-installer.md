# Portable Zenflow Release Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox syntax for tracking.

**Goal:** Ship tested portable profile generation and an installable GitHub Release payload without publishing it.

**Architecture:** Read CPU policies and NVIDIA capabilities to generate new profiles; retain legacy configuration behavior. A release package carries the protected executable, restricted launcher and optional DarkShadow components. A curl bootstrap checks the package before a separately authorized fixed-path system installation.

**Tech Stack:** Rust, Python 3.11 standard library, bash, GitHub Actions.

**Spec:** docs/superpowers/specs/2026-12-07-release-installer-design.md

## Global Constraints

- User clarification: do not modify Super+G or GamePanel.qml.
- Linux x86_64 release target: x86_64-unknown-linux-musl.
- Preserve existing system/user configuration and unrelated working-tree changes.
- Ordinary polkit authorization; no passwordless policy, background root service, commits or publication.
- New profiles use supported CPU policies and NVIDIA minimum/midpoint/maximum power limits.

## Review Focus

- Missing EPP and absent NVIDIA must permit CPU-only observation and application.
- Malformed or unsupported explicit settings must fail before hardware writes.
- Reinstallation must preserve both existing configuration files byte for byte.
- Corrupt downloads, unsafe archives and missing dependencies must fail before system changes.
- Opening Auto must not claim active regulation before an authorized tuning process exists.

### Task 1: Portable profile generation

**Files:** src/config.rs, src/main.rs, src/hardware/cpu.rs, src/hardware/gpu.rs, src/hardware/mod.rs, tests/cli.rs.
**Interfaces:** `Config::for_hardware(cpu_root: &Path, gpu_limits: Option<(f32, f32)>) -> Result<Config, String>` and read-only `zenflow generate-config` TOML output; existing commands remain compatible.

- [x] Add failing fixture tests for intersected governors/EPP, absent EPP, unsupported CPU policies, fractional GPU bounds, arbitrary GPU power ranges and non-mutating default configuration.
- [x] Run these tests and save expected failures.
- [x] Implement discovery/generation and optional GPU clock/persistence writes, preserving legacy explicit settings.
- [x] Run all Rust tests, CLI tests, fmt and Clippy.

### Task 2: Release payload and bridge

**Files:** packaging/zenflow, packaging/zenflow-apply, integrations/darkshadow/zenflow-shell, integrations/darkshadow/ZenflowCard.qml, tests/test_shell_bridge.py.
**Interfaces:** existing `state`, `apply MODE`, `panel`; new protected `auto-panel` action applies Auto and opens one TUI within one authorization.

- [x] Add failing tests for CPU-only mode comparison, missing EPP, ambiguous profile matches, telemetry failure, authorization cancellation, invalid arguments and Auto launch behavior.
- [x] Implement the bridge and restricted scripts; copy the current card without touching GamePanel.
- [x] Run Python tests and shell syntax checks; verify the installed desktop files remain unchanged.

### Task 3: Package and installer

**Files:** install.sh, packaging/install-system.py, scripts/package-release.py, tests/test_installer.py, .github/workflows/ci.yml, .github/workflows/release.yml, README.md.
**Interfaces:** `install.sh --repo OWNER/REPO [--version TAG] [--download-only DIRECTORY]`; `install-system.py PAYLOAD [--destdir DIRECTORY]` with non-root staging only; fixed archive name `zenflow-x86_64-unknown-linux-musl.tar.gz`, SHA256SUMS.

- [x] Add HTTP-fixture installer tests for valid download, bad checksum, unsafe archive, incompatible architecture, dependency failure, and repeated installation preserving configuration.
- [x] Implement checked download/extraction, root installation and deterministic package creation; generate config only when absent and never apply a profile during installation.
- [x] Add CI test/build/release workflows and precise install/support documentation. Keep source builds available; do not invent a public repository URL.
- [x] Run all checks and exercise the real package through the local HTTP fixture. Build/check musl where tooling permits; report any unverified CI/publication steps explicitly.

### Task 4: Final verification and handover

- [x] Review the task diff against the preservation checkpoint; correct substantive issues.
- [x] Repeat affected tests and check local installed protected executable/configuration hashes and unchanged GamePanel.
- [x] Save results and report support boundaries, installation usage, test counts and remaining publication prerequisites.

Results: [release readiness](../../release-readiness-2026-12-07.md). GNU and musl targets each pass 56 unit + 9 CLI tests; Python passes 33 tests. Actual static package downloaded over a local HTTP fixture and installed/upgraded in staging. Production installation and Super+G unchanged; no commits or publishing.

Execution: native in this session under the user's instruction «остальное делай». No checkpoint commits; the dirty source tree was archived before implementation.
