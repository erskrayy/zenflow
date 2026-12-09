#!/usr/bin/env bash
# Download as the ordinary user. Only the final fixed-path install needs root.
set -euo pipefail
repo=${ZENFLOW_REPO:-erskrayy/zenflow}
version=${ZENFLOW_VERSION:-v0.1.0-dev.2}
base=https://github.com
destination=
allow_http=false
die() { printf 'Zenflow: %s\n' "$*" >&2; exit 1; }
while (($#)); do
    case "$1" in
        --repo|--version|--base-url|--download-only)
            (($# >= 2)) || die "Missing value for $1"
            case "$1" in
                --repo) repo=$2 ;; --version) version=$2 ;;
                --base-url) base=$2 ;; --download-only) destination=$2 ;;
            esac
            shift 2 ;;
        --allow-http) allow_http=true; shift ;;
        --help)
            printf '%s\n' 'Usage: install.sh [--repo OWNER/REPO] [--version vX.Y.Z] [--download-only DIRECTORY]' "Defaults: $repo $version" 'No profile is applied during installation.'
            exit 0 ;;
        *) die "Unknown argument: $1" ;;
    esac
done
[[ $repo =~ ^[A-Za-z0-9][A-Za-z0-9_-]*/[A-Za-z0-9][A-Za-z0-9_.-]*$ ]] || die 'Invalid repository; provide --repo OWNER/REPO'
[[ $version == latest || $version =~ ^v[0-9]+\.[0-9]+\.[0-9]+([.-][A-Za-z0-9.-]+)?$ ]] || die 'Invalid release version'
[[ $(uname -s) == Linux ]] || die 'Unsupported operating system (Linux required)'
[[ $(uname -m) == x86_64 ]] || die 'Unsupported architecture (x86_64 required)'
printf 'Zenflow installer | %s\n' "$version"
printf 'Checking requirements...\n'
for tool in curl python3 sha256sum tar mktemp; do command -v "$tool" >/dev/null || die "Missing dependency: $tool"; done
python3 -I -c 'import sys,tomllib; assert sys.version_info >= (3,11)' || die 'Python 3.11+ with tomllib is required'
protocol='=https'
if $allow_http; then
    [[ -n $destination && $base =~ ^http://(127\.0\.0\.1|localhost)(:[0-9]+)?$ ]] || die 'HTTP is allowed only for a loopback download-only fixture'
    protocol='=http,https'
else
    [[ $base == https://* && $base != *'?'* && $base != *'#'* ]] || die 'HTTPS release base URL required'
fi
if [[ -z $destination && $EUID -ne 0 ]]; then
    [[ -x /usr/bin/pkexec ]] || die 'Missing dependency: pkexec (polkit)'
fi
if [[ $version == latest ]]; then release="$base/$repo/releases/latest/download"; else release="$base/$repo/releases/download/$version"; fi
asset=zenflow-x86_64-unknown-linux-musl.tar.gz
temporary=$(mktemp -d)
trap 'rm -rf -- "$temporary"' EXIT
download() { curl -q --fail --silent --show-error --location --retry 2 --connect-timeout 15 --max-time 120 --max-filesize 268435456 --proto "$protocol" "$1" --output "$2"; }
printf 'Downloading Zenflow for Linux x86_64...\n'
download "$release/SHA256SUMS" "$temporary/SHA256SUMS"
download "$release/$asset" "$temporary/$asset"
python3 -I - "$temporary" "$asset" <<'PY'
from pathlib import Path
import hashlib,re,sys,tarfile
root=Path(sys.argv[1]); name=sys.argv[2]
entries=[]
for line in (root/'SHA256SUMS').read_text().splitlines():
    match=re.fullmatch(r'([0-9a-fA-F]{64})  (.+)',line)
    if match and match[2]==name: entries.append(match[1].lower())
if len(entries)!=1 or hashlib.sha256((root/name).read_bytes()).hexdigest()!=entries[0]:
    sys.exit('Zenflow: release checksum verification failed')
allowed={'zenflow','zenflow-wrapper','zenflow-apply','zenflow-shell','zenflow-session','org.zenflow.policy','50-zenflow-session.rules','ZenflowCard.qml','VERSION','install-system.py'}
with tarfile.open(root/name,'r:gz') as archive:
    members=archive.getmembers()
    if len(members)!=len(allowed) or {m.name for m in members}!=allowed or any(not m.isfile() or m.size>268435456 for m in members) or sum(m.size for m in members)>268435456:
        sys.exit('Zenflow: unsafe or incomplete release archive')
    output=root/'package'; output.mkdir(mode=0o700)
    for member in members:
        data=archive.extractfile(member).read()
        path=output/member.name
        path.write_bytes(data)
        path.chmod(0o755 if member.name in {'zenflow','zenflow-wrapper','zenflow-apply','zenflow-shell','zenflow-session','install-system.py'} else 0o644)
print('Release checksum and archive contents verified.')
PY
if [[ -n $destination ]]; then
    [[ ! -e $destination && ! -L $destination ]] || die 'Download destination already exists'
    mkdir -p -- "$(dirname -- "$destination")"
    mv -- "$temporary/package" "$destination"
    printf 'Verified payload: %s\n' "$destination"
elif [[ $EUID -eq 0 ]]; then
    printf 'Installing Zenflow...\n'
    /usr/bin/python3 -I "$temporary/package/install-system.py" "$temporary/package"
else
    printf 'Installing Zenflow; administrator authorization may be requested...\n'
    /usr/bin/pkexec /usr/bin/python3 -I "$temporary/package/install-system.py" "$temporary/package"
fi
