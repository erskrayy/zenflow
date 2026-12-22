#!/usr/bin/env bash
# Download as the ordinary user. Only the final fixed-path install needs root.
set -euo pipefail
repo=${ZENFLOW_REPO:-erskrayy/zenflow}
version=${ZENFLOW_VERSION:-}
packaged_version=v0.1.0-dev.4
offline=
monitor=false
base=https://github.com
destination=
allow_http=false
die() { printf 'Zenflow: %s\n' "$*" >&2; exit 1; }
while (($#)); do
    case "$1" in
        --monitor) monitor=true; shift ;;
        --repo|--version|--base-url|--download-only|--offline)
            [[ -n ${2-} ]] || die "Missing value for $1"
            case "$1" in
                --offline) offline=$2 ;;
                --repo) repo=$2 ;; --version) version=$2 ;;
                --base-url) base=$2 ;; --download-only) destination=$2 ;;
            esac
            shift 2 ;;
        --allow-http) allow_http=true; shift ;;
        --help)
            printf '%s\n' 'Usage: install.sh [--monitor] [--offline DIRECTORY] [--repo OWNER/REPO] [--version vX.Y.Z] [--download-only DIRECTORY]' "Defaults: $repo $version" 'Full installation calibrates Turbo in a terminal; --monitor skips hardware tuning.'
            exit 0 ;;
        *) die "Unknown argument: $1" ;;
    esac
done
[[ $repo =~ ^[A-Za-z0-9][A-Za-z0-9_-]*/[A-Za-z0-9][A-Za-z0-9_.-]*$ ]] || die 'Invalid repository; provide --repo OWNER/REPO'
if [[ -z $version ]]; then
    if [[ -n $offline ]]; then version=$packaged_version; else version=current; fi
fi
[[ $version == current || $version == latest || $version =~ ^v[0-9]+\.[0-9]+\.[0-9]+([.-][A-Za-z0-9.-]+)?$ ]] || die 'Invalid release version'
[[ $(uname -s) == Linux ]] || die 'Unsupported operating system (Linux required)'
case $(uname -m) in
    x86_64|amd64) arch=x86_64 ;;
    aarch64|arm64) arch=aarch64 ;;
    *) die 'Unsupported architecture (x86_64 or ARM64 required)' ;;
esac
# os-release is provided by the system, never by the downloaded archive.
if [[ -r /etc/os-release ]]; then . /etc/os-release; fi
printf 'Zenflow %s | %s | %s\n' "$version" "${PRETTY_NAME:-Linux}" "$arch"
hint() {
    case " ${ID:-} ${ID_LIKE:-} " in
        *' debian '*|*' ubuntu '*) printf '%s\n' 'sudo apt install curl python3 pkexec util-linux' ;;
        *' fedora '*|*' rhel '*) printf '%s\n' 'sudo dnf install curl python3 polkit util-linux' ;;
        *' arch '*) printf '%s\n' 'sudo pacman -S --needed curl python polkit util-linux' ;;
        *' suse '*|*' opensuse '*) printf '%s\n' 'sudo zypper install curl python3 polkit util-linux' ;;
        *) printf '%s\n' 'Install curl, Python 3, polkit (pkexec) and util-linux (flock).' ;;
    esac >&2
}
tools=(python3 mktemp)
if [[ -z $offline ]]; then tools=(curl "${tools[@]}"); fi
for tool in "${tools[@]}"; do command -v "$tool" >/dev/null || { hint; die "Missing dependency: $tool"; }; done
python3 -I -c 'import hashlib,sys,tarfile; sys.exit(sys.version_info < (3,8))' || { hint; die 'Python 3.8+ required'; }
protocol='=https'
if $allow_http; then
    [[ -n $destination && $base =~ ^http://(127\.0\.0\.1|localhost)(:[0-9]+)?$ ]] || die 'HTTP is allowed only for a loopback download-only fixture'
    protocol='=http,https'
else
    [[ $base == https://* && $base != *'?'* && $base != *'#'* ]] || die 'HTTPS release base URL required'
fi
asset=zenflow-$arch-unknown-linux-musl.tar.gz
system_version=/usr/local/share/zenflow/VERSION
monitor_dir=${HOME:-}/.local/share/zenflow/monitor
installed=
if [[ -z $destination ]]; then
    if [[ -x $monitor_dir/zenflow && ( $monitor == true || ! -f $system_version || ${HOME:-}/.local/bin/zenflow -ef $monitor_dir/zenflow ) ]]; then
        monitor=true
        installed=$monitor_dir/VERSION
    elif ! $monitor && [[ -f $system_version ]]; then
        installed=$system_version
    fi
fi
if [[ $version == current ]]; then
    [[ -z $offline ]] || die 'Use the bundled version for offline installation'
    api=https://api.github.com
    if $allow_http; then api=$base; fi
    version=$(curl -q -fsS --proto "$protocol" --max-time 15 --max-filesize 4194304 \
        "$api/repos/$repo/releases?per_page=30" | python3 -I -c '
import json, re, sys
asset, installed = sys.argv[1:]
def key(tag):
    m = re.fullmatch(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-dev\.(0|[1-9][0-9]*))?", tag)
    if m and len(tag) <= 64:
        return (*map(int, m.groups()[:3]), m[4] is None, int(m[4] or 0))
releases = [r["tag_name"] for r in json.load(sys.stdin) if not r["draft"] and key(r["tag_name"]) and
            {asset, "SHA256SUMS"} <= {a["name"] for a in r["assets"]}]
if not releases: sys.exit("No compatible published release")
latest = max(releases, key=key)
print("installed" if key(installed) and key(installed) >= key(latest) else latest)
' "$asset" "$(if [[ -f $installed ]]; then head -c 65 -- "$installed"; fi)") || die 'Не удалось проверить выпуски ZenFlow'
    if [[ $version == installed ]]; then printf 'ZenFlow уже обновлён.\n'; exit 0; fi
fi
if [[ $version == latest ]]; then release="$base/$repo/releases/latest/download"; else release="$base/$repo/releases/download/$version"; fi
temporary=$(mktemp -d)
trap 'rm -rf -- "$temporary"' EXIT
download() { curl -q --fail --silent --show-error --location --retry 2 --connect-timeout 15 --max-time 120 --max-filesize 268435456 --proto "$protocol" "$1" --output "$2"; }
if [[ -n $offline ]]; then
    cp -- "$offline/SHA256SUMS" "$offline/$asset" "$temporary/"
else
    printf 'Downloading %s...\n' "$asset"
    download "$release/SHA256SUMS" "$temporary/SHA256SUMS"
    download "$release/$asset" "$temporary/$asset"
fi
python3 -I - "$temporary" "$asset" "$version" <<'PY'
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
if sys.argv[3] != 'latest' and (output/'VERSION').read_text().strip() != sys.argv[3]:
    sys.exit('Zenflow: release version mismatch')
print('Release checksum and archive contents verified.')
PY
if [[ -n $destination ]]; then
    [[ ! -e $destination && ! -L $destination ]] || die 'Download destination already exists'
    mkdir -p -- "$(dirname -- "$destination")"
    mv -- "$temporary/package" "$destination"
    printf 'Verified payload: %s\n' "$destination"
    exit 0
fi
package=$temporary/package
version=$(<"$package/VERSION")
printf 'ZenFlow %s\n' "$version"
initial=(--initial-mode auto)
wizard=false
# curl | bash owns stdin; calibration uses the controlling terminal.
if [[ -t 1 ]] && { exec 3<>/dev/tty; } 2>/dev/null; then
    wizard=true
fi
if ! $monitor; then
    # Exit 3 means unsupported controls, not an I/O, packaging or execution failure.
    if "$package/zenflow" generate-config >/dev/null; then
        if [[ ! -x /usr/bin/pkexec || ! -x /usr/bin/flock ]] || ! /usr/bin/python3 -I -c 'import tomllib' 2>/dev/null; then
            printf '%s\n' 'Full controls need pkexec, flock and system Python 3.11+. Installing monitor only.' >&2
            hint
            monitor=true
        fi
    else
        code=$?
        [[ $code == 3 ]] || die "Hardware probe failed (exit $code); nothing installed"
        monitor=true
    fi
fi
calibrate_install() {
    local binary=$1 uid=$2
    if "$binary" calibrate --status --json | /usr/bin/python3 -I -c 'import json,sys; sys.exit(not json.load(sys.stdin)["turbo_available"])'; then
        printf '%s\n' 'Turbo: измеренный прирост уже подтверждён.'
        return
    fi
    printf '\nКалибровка Turbo: несколько минут нагрузки CPU/GPU. Подключи питание и закрой игры. Ctrl+C — отмена.\n'
    local result=0
    if [[ $EUID -eq 0 ]]; then
        "$binary" calibrate --builtin --as-user "$uid" || result=$?
    else
        /usr/bin/pkexec "$binary" calibrate --builtin --as-user "$uid" || result=$?
    fi
    if ((result != 0)); then
        printf '%s\n' 'Калибровка не завершена успешно. Zenflow установлен; Turbo остаётся недоступен. Повторить тест можно клавишей 3 в панели.' >&2
    fi
    "$binary" calibrate --status --json || true
}
finish_setup() {
    if ! $monitor; then
        local uid=${SUDO_UID:-$UID}
        if $wizard && [[ $uid =~ ^[0-9]+$ && $uid -gt 0 ]]; then
            calibrate_install /usr/local/libexec/zenflow "$uid" <&3
        else
            printf '%s\n' 'Для калибровки нужен терминал обычного пользователя. Открой zenflow tui и нажми 3.'
        fi
    fi
    if $wizard; then exec 3>&-; fi
    printf 'Установка завершена. Открыть панель: "%s" tui\n' "$1"
}
if $monitor; then
    [[ $EUID != 0 && ${HOME:-} == /* ]] || die 'Run as an ordinary user with HOME set to install monitoring'
    target=$HOME/.local/share/zenflow/monitor/zenflow
    launcher=$HOME/.local/bin/zenflow
    mkdir -p -- "${target%/*}" "${launcher%/*}"
    staging=$(mktemp "${target%/*}/.zenflow.XXXXXXXX")
    trap 'rm -f -- "$staging"; rm -rf -- "$temporary"' EXIT
    install -m 755 -- "$package/zenflow" "$staging"
    mv -fT -- "$staging" "$target"
    if [[ ! -e $launcher && ! -L $launcher ]]; then ln -s -- "$target" "$launcher"; fi
    if [[ $launcher -ef $target ]]; then target=$launcher; fi
    install -m 644 -- "$package/VERSION" "$monitor_dir/VERSION"
    printf 'Monitor only (no hardware changes).\n'
    finish_setup "$target"
    exit 0
fi
if [[ $EUID -eq 0 ]]; then
    /usr/bin/python3 -I "$package/install-system.py" "$package" "${initial[@]}"
else
    printf 'Installing Zenflow; administrator authorization may be requested...\n'
    /usr/bin/pkexec /usr/bin/python3 -I "$package/install-system.py" "$package" "${initial[@]}"
    # Retire only our own monitor shortcut after a successful system upgrade.
    if [[ -n ${HOME:-} && -L $HOME/.local/bin/zenflow ]] &&
       [[ $(readlink -- "$HOME/.local/bin/zenflow") == "$HOME/.local/share/zenflow/monitor/zenflow" ]]; then
        unlink -- "$HOME/.local/bin/zenflow"
    fi
fi
finish_setup /usr/local/bin/zenflow
