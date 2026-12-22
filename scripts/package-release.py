#!/usr/bin/env python3
"""Create the fixed-layout release payload and its SHA-256 manifest."""
from pathlib import Path
import argparse
import gzip
import hashlib
import io
import os
import re
import struct
import tarfile


MACHINES = {'x86_64': 62, 'aarch64': 183}


def verify_static_elf(data, arch):
    """Reject native GNU builds accidentally labelled as portable release assets."""
    if len(data) < 64 or data[:6] != b'\x7fELF\x02\x01':
        raise ValueError('Expected a Linux 64-bit static ELF executable')
    header = struct.unpack_from('<16sHHIQQQIHHHHHH', data)
    if header[1] not in (2, 3) or header[2] != MACHINES[arch] or not header[4]:
        raise ValueError(f'Expected a valid {arch} ELF executable entry point')
    offset, size, count = header[5], header[9], header[10]
    if size != 56 or not count or offset + size * count > len(data):
        raise ValueError('Invalid ELF program headers')
    for index in range(count):
        part = struct.unpack_from('<IIQQQQQQ', data, offset + index * size)
        if part[0] == 3:
            raise ValueError(f'Dynamic interpreter found; build {arch}-unknown-linux-musl')
        if part[0] == 2:
            start, length = part[2], part[5]
            if start + length > len(data) or length % 16:
                raise ValueError('Invalid ELF dynamic section')
            if any(struct.unpack_from('<qQ', data, pos)[0] == 1 for pos in range(start, start + length, 16)):
                raise ValueError('Shared-library dependency found in portable binary')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--arch', choices=MACHINES, default=os.uname().machine)
    parser.add_argument('--version', required=True)
    parser.add_argument('--allow-test-fixture', action='store_true', help=argparse.SUPPRESS)
    args = parser.parse_args()
    if not re.fullmatch(r'v\d+\.\d+\.\d+(?:[.-][A-Za-z0-9.-]+)?', args.version):
        parser.error('Expected a release tag such as v0.1.0')
    root = Path(__file__).resolve().parents[1]
    sources = {
        'zenflow': args.binary,
        'zenflow-wrapper': root / 'packaging/zenflow',
        'zenflow-apply': root / 'packaging/zenflow-apply',
        'zenflow-shell': root / 'integrations/darkshadow/zenflow-shell',
        'zenflow-session': root / 'packaging/zenflow-session',
        'org.zenflow.policy': root / 'packaging/org.zenflow.policy',
        '50-zenflow-session.rules': root / 'packaging/50-zenflow-session.rules',
        'ZenflowCard.qml': root / 'integrations/darkshadow/ZenflowCard.qml',
        'install-system.py': root / 'packaging/install-system.py',
    }
    files = {name: path.read_bytes() for name, path in sources.items()}
    try:
        if not (args.allow_test_fixture and files['zenflow'].startswith(b'#!/bin/sh\n')):
            verify_static_elf(files['zenflow'], args.arch)
    except (ValueError, struct.error) as error:
        parser.error(str(error))
    files['VERSION'] = (args.version + '\n').encode()
    args.output.mkdir(parents=True, exist_ok=True)
    archive = args.output / f'zenflow-{args.arch}-unknown-linux-musl.tar.gz'
    epoch = int(os.environ.get('SOURCE_DATE_EPOCH', '0'))
    with archive.open('wb') as output, gzip.GzipFile(filename='', mode='wb', fileobj=output, mtime=epoch) as compressed, tarfile.open(fileobj=compressed, mode='w') as tar:
        for name, data in sorted(files.items()):
            info = tarfile.TarInfo(name)
            info.size = len(data)
            info.mtime = epoch
            info.mode = 0o644 if name in {'VERSION', 'ZenflowCard.qml'} else 0o755
            tar.addfile(info, io.BytesIO(data))
    installer = args.output / 'install.sh'
    installer.write_bytes((root / 'install.sh').read_bytes())
    installer.chmod(0o755)
    (args.output / 'SHA256SUMS').write_text(''.join(hashlib.sha256(p.read_bytes()).hexdigest() + '  ' + p.name + '\n' for p in [archive, installer]))
    print(archive)


if __name__ == '__main__':
    main()
