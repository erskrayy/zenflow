"""Exercise the real download/extraction/install path with a local HTTP release."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread
from unittest import TestCase
import hashlib
import io
import os
import subprocess
import tarfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
ARCH = {"arm64": "aarch64", "amd64": "x86_64"}.get(os.uname().machine, os.uname().machine)
ASSET = f"zenflow-{ARCH}-unknown-linux-musl.tar.gz"
CONFIG = 'active_mode = "active"\nrefresh_interval_ms = 1000\n[chill]\ncpu_governor = "powersave"\n[active]\ncpu_governor = "powersave"\n[turbo]\ncpu_governor = "performance"\n'


class QuietHandler(SimpleHTTPRequestHandler):
    def log_message(self, format, *args):
        pass


class InstallerTests(TestCase):
    def setUp(self):
        self.tmp = TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.base = Path(self.tmp.name)
        self.release = self.base / "web/test/zenflow/releases/download/v0.1.0"
        self.release.mkdir(parents=True)
        self.dest = self.base / "download"
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), partial(QuietHandler, directory=str(self.base / "web")))
        self.thread = Thread(target=self.server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True)
        self.thread.start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)

    def package(self, version="v0.1.0", arch=ARCH, probe=None):
        self.assertTrue((ROOT / "scripts/package-release.py").is_file(), "release packager is missing")
        binary = self.base / "zenflow"
        binary.write_text("#!/bin/sh\nif [ \"$1\" = generate-config ]; then\ncat <<'CONFIG'\n" + CONFIG + "CONFIG\nelse echo 'zenflow 0.1.0'; fi\n")
        binary.chmod(0o755)
        if probe is not None:
            binary.write_text('#!/bin/sh\n[ "$1" = generate-config ] || exit 42\n' + probe + '\n')
        args = ["python3", "-I", "-B", str(ROOT / "scripts/package-release.py"), "--binary", str(binary), "--output", str(self.release), "--version", version, "--allow-test-fixture"]
        if arch != ARCH:
            args.extend(["--arch", arch])
        result = subprocess.run(args, capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_release_packager_rejects_non_elf_binaries_by_default(self):
        binary = self.base / "fake-zenflow"
        binary.write_text("#!/bin/sh\necho fixture\n")
        result = subprocess.run(["python3", "-I", "-B", str(ROOT / "scripts/package-release.py"), "--binary", str(binary), "--output", str(self.release), "--version", "v0.1.0"], capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.release / ASSET).exists())

    def test_release_packager_rejects_dynamic_linux_binaries(self):
        result = subprocess.run(["python3", "-I", "-B", str(ROOT / "scripts/package-release.py"), "--binary", "/usr/bin/python3", "--output", str(self.release), "--version", "v0.1.0"], capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.release / ASSET).exists())

    def run_installer(self, extra=(), env=None):
        command = ["/bin/bash", str(ROOT / "install.sh"), "--repo", "test/zenflow", "--version", "v0.1.0", "--base-url", f"http://127.0.0.1:{self.server.server_port}", "--allow-http", "--download-only", str(self.dest), *extra]
        return subprocess.run(command, capture_output=True, text=True, timeout=15, env=env)

    def test_current_resolves_latest_complete_dev_release_not_draft(self):
        import json
        version = 'v0.1.0-dev.10'
        self.package(version)
        self.release.rename(self.release.with_name(version))
        manifest = self.base / 'web/repos/test/zenflow/releases'
        manifest.parent.mkdir(parents=True)
        assets = [{'name': name} for name in [ASSET, 'SHA256SUMS']]
        manifest.write_text(json.dumps([
            dict(tag_name='v1.0.0', draft=True, assets=assets),
            dict(tag_name='v0.1.0-dev.11', draft=False, assets=[]),
            dict(tag_name='v0.1.0-dev.9', draft=False, assets=assets),
            dict(tag_name=version, draft=False, assets=assets),
        ]))
        result = self.run_installer(['--version', 'current'])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.dest / 'VERSION').read_text().strip(), version)

    def test_first_setup_only_changes_generated_selection(self):
        self.package()
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        root = self.base / 'system'
        cmd = ['python3', '-I', '-B', str(self.dest / 'install-system.py'),
               str(self.dest), '--destdir', str(root), '--initial-mode']
        for mode in ['auto', 'chill']:
            result = subprocess.run(cmd + [mode], capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual((root / 'etc/zenflow/config.toml').read_text(),
                             CONFIG.replace('active_mode = "active"', 'active_mode = "auto"'))
        self.assertNotEqual(subprocess.run(cmd + ['turbo'], capture_output=True).returncode, 0)

    def test_download_verified_payload_over_local_http(self):
        self.package()
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertTrue((self.dest / "zenflow").is_file())
        self.assertTrue((self.dest / "install-system.py").is_file())

    def test_curl_pipe_bash_uses_published_repo_and_dev_version_without_arguments(self):
        version = "v" + tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
        self.package(version)
        published = self.base / "web/erskrayy/zenflow/releases/download" / version
        published.mkdir(parents=True)
        for source in self.release.iterdir():
            (published / source.name).write_bytes(source.read_bytes())
        base = f"http://127.0.0.1:{self.server.server_port}"
        env = dict(os.environ)
        env.pop("ZENFLOW_REPO", None)
        env.pop("ZENFLOW_VERSION", None)
        import json
        manifest = self.base / 'web/repos/erskrayy/zenflow/releases'
        manifest.parent.mkdir(parents=True)
        manifest.write_text(json.dumps([dict(tag_name=version, draft=False,
            assets=[{'name': name} for name in [ASSET, 'SHA256SUMS']])]))
        with subprocess.Popen(["curl", "-fsSL", f"{base}/erskrayy/zenflow/releases/download/{version}/install.sh"], stdout=subprocess.PIPE, stderr=subprocess.PIPE) as download:
            result = subprocess.run(["/bin/bash", "-s", "--", "--base-url", base, "--allow-http", "--download-only", str(self.dest)], stdin=download.stdout, capture_output=True, text=True, timeout=15, env=env)
            assert download.stdout is not None
            download.stdout.close()
            error = download.communicate(timeout=5)[1]
            self.assertEqual(download.returncode, 0, error.decode())
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual((self.dest / "VERSION").read_text(), version + "\n")
        system = self.base / "system"
        installed = self.staged_install(system)
        self.assertEqual(installed.returncode, 0, installed.stdout + installed.stderr)
        self.assertEqual((system / "etc/zenflow/config.toml").read_text(), CONFIG)

    def test_bad_checksum_fails_without_extracting(self):
        self.package()
        (self.release / "SHA256SUMS").write_text("0" * 64 + "  " + ASSET + "\n")
        result = self.run_installer()
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(self.dest.exists())
        self.assertIn("checksum", result.stderr.lower())

    def test_traversal_archive_is_rejected_even_with_valid_checksum(self):
        self.package()
        archive = self.release / ASSET
        with tarfile.open(archive) as tar:
            entries = []
            for member in tar.getmembers():
                stream = tar.extractfile(member)
                assert stream is not None
                entries.append((member, stream.read()))
        with tarfile.open(archive, "w:gz") as tar:
            for member, data in entries:
                tar.addfile(member, io.BytesIO(data))
            member = tarfile.TarInfo("../escape")
            member.size = 4
            tar.addfile(member, io.BytesIO(b"oops"))
        (self.release / "SHA256SUMS").write_text(hashlib.sha256(archive.read_bytes()).hexdigest() + "  " + ASSET + "\n")
        result = self.run_installer()
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(self.dest.exists())
        self.assertFalse((self.base / "escape").exists())

    def test_other_architecture_selects_its_own_package(self):
        other = "aarch64" if ARCH == "x86_64" else "x86_64"
        self.package(arch=other)
        tools = self.base / "tools"
        tools.mkdir()
        (tools / "uname").write_text(f'#!/bin/sh\ncase "$1" in -s) echo Linux ;; *) echo {other} ;; esac\n')
        (tools / "uname").chmod(0o755)
        result = self.run_installer(env=dict(os.environ, PATH=f"{tools}:{os.environ['PATH']}"))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.dest / "zenflow").is_file())

    def install_local(self, *extra):
        return subprocess.run(["/bin/bash", str(ROOT / "install.sh"), "--offline", str(self.release),
                               "--version", "v0.1.0", *extra], env=dict(os.environ, HOME=str(self.base)),
                              capture_output=True, text=True, timeout=10)

    def test_no_cpufreq_automatically_installs_unprivileged_monitor(self):
        self.package(probe='echo "No CPU frequency scaling policies found" >&2; exit 3')
        result = self.install_local()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("No CPU frequency", result.stderr)
        self.assertTrue(os.access(self.base / ".local/bin/zenflow", os.X_OK))
        self.assertFalse((self.base / ".config/zenflow").exists())

    def test_explicit_monitor_preserves_existing_launcher_and_skips_probe(self):
        self.package(probe='exit 42')
        launcher = self.base / '.local/bin/zenflow'
        launcher.parent.mkdir(parents=True)
        launcher.symlink_to('/usr/local/bin/zenflow')
        for _ in range(2):
            result = self.install_local('--monitor')
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(os.readlink(launcher), '/usr/local/bin/zenflow')
            self.assertTrue(os.access(self.base / '.local/share/zenflow/monitor/zenflow', os.X_OK))

    def test_failed_probe_does_not_install_a_broken_executable(self):
        self.package(probe='exit 42')
        result = self.install_local()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('probe', result.stderr.lower())
        self.assertFalse((self.base / '.local').exists())

    def test_local_monitor_checks_archive_before_installation(self):
        self.package()
        (self.release / ASSET).write_bytes(b'corrupt')
        result = self.install_local('--monitor')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('checksum', result.stderr.lower())
        self.assertFalse((self.base / '.local').exists())

    def test_architecture_rejected_before_network(self):
        tools = self.base / "tools"
        tools.mkdir()
        (tools / "uname").write_text('#!/bin/sh\ncase "$1" in -s) echo Linux ;; *) echo i686 ;; esac\n')
        (tools / "uname").chmod(0o755)
        env = dict(os.environ, PATH=str(tools) + os.pathsep + os.environ["PATH"])
        result = self.run_installer(env=env)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("architecture", result.stderr.lower())
        self.assertFalse(self.dest.exists())

    def test_missing_tomllib_rejected_before_network(self):
        tools = self.base / "tools"
        tools.mkdir()
        (tools / "python3").write_text("#!/bin/sh\necho 'No module named tomllib' >&2\nexit 1\n")
        (tools / "python3").chmod(0o755)
        result = self.run_installer(env=dict(os.environ, PATH=str(tools) + os.pathsep + os.environ["PATH"]))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("python", result.stderr.lower())
        self.assertFalse(self.dest.exists())

    def test_missing_curl_rejected_before_network(self):
        tools = self.base / "tools"
        tools.mkdir()
        (tools / "uname").symlink_to("/usr/bin/uname")
        result = self.run_installer(env=dict(os.environ, PATH=str(tools)))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Missing dependency: curl", result.stderr)
        self.assertFalse(self.dest.exists())

    def staged_install(self, dest, umask=-1):
        return subprocess.run(["python3", "-I", "-B", str(self.dest / "install-system.py"), str(self.dest), "--destdir", str(dest)], capture_output=True, text=True, timeout=10, umask=umask)

    def test_restrictive_umask_still_creates_readable_system_profiles(self):
        self.package()
        self.assertEqual(self.run_installer().returncode, 0)
        dest = self.base / "system"
        result = self.staged_install(dest, umask=0o077)
        self.assertEqual(result.returncode, 0, result.stderr)
        for relative in ["etc/zenflow", "usr/local/bin", "usr/local/libexec", "usr/local/share/zenflow/darkshadow"]:
            directory = dest / relative
            while directory != dest:
                self.assertEqual(directory.stat().st_mode & 0o777, 0o755, str(directory))
                directory = directory.parent
        self.assertEqual((dest / "etc/zenflow/config.toml").stat().st_mode & 0o777, 0o644)

    def test_repeat_install_preserves_existing_configuration(self):
        self.package()
        result = self.run_installer()
        self.assertEqual(result.returncode, 0, result.stderr)
        dest = self.base / "system"
        first = self.staged_install(dest)
        self.assertEqual(first.returncode, 0, first.stderr)
        config = dest / "etc/zenflow/config.toml"
        self.assertEqual(config.read_text(), CONFIG)
        original = CONFIG + "\n# keep my existing settings\n"
        config.write_text(original)
        config.chmod(0o600)  # Older privileged builds saved profiles privately.
        second = self.staged_install(dest)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(config.read_text(), original)
        self.assertEqual(config.stat().st_mode & 0o777, 0o644)
        self.assertEqual((dest / "usr/local/libexec/zenflow").stat().st_mode & 0o777, 0o755)
        self.assertFalse((dest / "home").exists())

    def test_symlink_destination_is_rejected(self):
        self.package()
        self.assertEqual(self.run_installer().returncode, 0)
        dest = self.base / "system"
        (dest / "usr").mkdir(parents=True)
        outside = self.base / "outside"
        outside.mkdir()
        (dest / "usr/local").symlink_to(outside, target_is_directory=True)
        result = self.staged_install(dest)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(list(outside.iterdir()), [])

    def test_invalid_existing_config_fails_before_payload_replacement(self):
        self.package()
        self.assertEqual(self.run_installer().returncode, 0)
        dest = self.base / "system"
        self.assertEqual(self.staged_install(dest).returncode, 0)
        config = dest / "etc/zenflow/config.toml"
        binary = dest / "usr/local/libexec/zenflow"
        config.write_text("[broken configuration\n")
        binary.write_text("preserve old installed binary\n")
        result = self.staged_install(dest)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(binary.read_text(), "preserve old installed binary\n")
        self.assertEqual(config.read_text(), "[broken configuration\n")

    def test_invalid_repository_cannot_inject_download_paths(self):
        result = self.run_installer(extra=("--repo", "../injected"))
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(self.dest.exists())
