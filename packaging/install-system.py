#!/usr/bin/python3 -I
"""Install a verified payload; never apply hardware settings or edit user files."""
from pathlib import Path
import argparse
import os
import stat
import subprocess
import sys
import tempfile
import tomllib

FILES = {
    'zenflow': 'usr/local/libexec/zenflow',
    'zenflow-wrapper': 'usr/local/bin/zenflow',
    'zenflow-apply': 'usr/local/libexec/zenflow-apply',
    'zenflow-shell': 'usr/local/bin/zenflow-shell',
    'zenflow-session': 'usr/local/libexec/zenflow-session',
    'org.zenflow.policy': 'usr/share/polkit-1/actions/org.zenflow.policy',
    '50-zenflow-session.rules': 'etc/polkit-1/rules.d/50-zenflow-session.rules',
    'ZenflowCard.qml': 'usr/local/share/zenflow/darkshadow/ZenflowCard.qml',
    'VERSION': 'usr/local/share/zenflow/VERSION',
}


def check_path(path, protected):
    for part in (path, *path.parents):
        try:
            info = part.lstat()
        except FileNotFoundError:
            continue
        if stat.S_ISLNK(info.st_mode):
            raise ValueError(f'Refusing symlink destination: {part}')
        if protected and (info.st_uid != 0 or info.st_mode & 0o022):
            raise ValueError(f'Unprotected system destination: {part}')


def replace_file(path, content, executable=False):
    path.parent.mkdir(mode=0o755, parents=True, exist_ok=True)
    descriptor, temporary = tempfile.mkstemp(prefix='.zenflow-install-', dir=path.parent)
    try:
        with os.fdopen(descriptor, 'wb') as stream:
            stream.write(content)
            stream.flush()
            os.fsync(stream.fileno())
            os.fchmod(stream.fileno(), 0o755 if executable else 0o644)
        os.replace(temporary, path)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)


def install(payload, root, initial_mode=None):
    protected = root == Path('/')
    if protected and os.geteuid() != 0:
        raise ValueError('System installation requires administrator authorization')
    if not protected and os.geteuid() == 0:
        raise ValueError('Run --destdir staging as an ordinary user')
    if protected:
        for dependency in ['/usr/bin/pkexec', '/usr/bin/flock', '/usr/bin/python3']:
            if not os.access(dependency, os.X_OK):
                raise ValueError(f'Missing runtime dependency: {dependency}')
    for source in FILES:
        path = payload / source
        if not stat.S_ISREG(path.lstat().st_mode):
            raise ValueError(f'Invalid payload file: {source}')
    config = root / 'etc/zenflow/config.toml'
    for destination in [config, *(root / relative for relative in FILES.values())]:
        check_path(destination, protected)
    generated = None
    if not config.exists():
        result = subprocess.run([str(payload / 'zenflow'), 'generate-config'], capture_output=True, text=True,
                                timeout=30, env={'PATH': '/usr/bin:/bin', 'LC_ALL': 'C', 'HOME': '/root' if protected else str(root)})
        if result.returncode:
            raise ValueError('Hardware profile detection failed: ' + result.stderr.strip()[:500])
        parsed = tomllib.loads(result.stdout)
        if not all(isinstance(parsed.get(key), dict) for key in ['chill', 'active', 'turbo']):
            raise ValueError('Invalid generated hardware profiles')
        text = result.stdout
        if initial_mode:
            import re
            text = re.sub(r'^active_mode\s*=.*$', f'active_mode = "{initial_mode}"',
                          text, count=1, flags=re.MULTILINE)
            if tomllib.loads(text).get('active_mode') != initial_mode:
                raise ValueError('Could not set the initial profile')
        generated = text.encode()
    else:
        tomllib.loads(config.read_text())  # Refuse malformed configuration; never overwrite it.
    # Back up only files this installation replaces. Existing profiles stay byte-for-byte intact.
    existing = [(source, root / relative) for source, relative in FILES.items() if (root / relative).is_file()]
    if existing:
        backup_root = root / 'var/backups/zenflow'
        check_path(backup_root, protected)
        backup_root.mkdir(mode=0o755, parents=True, exist_ok=True)
        backup = Path(tempfile.mkdtemp(prefix='upgrade-', dir=backup_root))
        for source, destination in existing:
            (backup / source).write_bytes(destination.read_bytes())
        print(f'Previous installed payload saved to {backup}')
    for source, relative in FILES.items():
        check_path(root / relative, protected)
        replace_file(root / relative, (payload / source).read_bytes(), source not in {'VERSION', 'ZenflowCard.qml', 'org.zenflow.policy', '50-zenflow-session.rules'})
    if generated is not None:
        replace_file(config, generated)
    else:
        # Older builds saved this root-owned, non-secret configuration as 0600.
        # Desktop status readers need access after upgrades as well as fresh installs.
        config.chmod(0o644)
    print(f'Installed Zenflow under {root}; existing configuration preserved. No hardware settings applied.')
    print('Use zenflow status; zenflow chill|active|turbo|auto; zenflow tui. Continuous Auto requires an open tuning panel.')
    print('The installer will calibrate Turbo next when a user terminal is available. AI credentials are not required.')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('payload', type=Path)
    parser.add_argument('--destdir', type=Path, default=Path('/'), help='Unprivileged packaging test destination')
    parser.add_argument('--unlock-session', help='Authorize the installing local login session')
    parser.add_argument('--initial-mode', choices=['auto', 'active', 'chill'])
    args = parser.parse_args()
    previous_umask = os.umask(0o022)
    try:
        # Do not resolve destination symlinks before check_path can reject them.
        root = Path(os.path.abspath(args.destdir))
        install(args.payload.absolute(), root, args.initial_mode)
        if args.unlock_session:
            if root != Path('/') or os.geteuid() != 0:
                raise ValueError('Session unlock requires system installation')
            subprocess.run(['/usr/local/libexec/zenflow-session', 'unlock', args.unlock_session], check=True)
        return 0
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f'Zenflow: {error}', file=sys.stderr)
        return 1
    finally:
        os.umask(previous_umask)


if __name__ == '__main__':
    raise SystemExit(main())
