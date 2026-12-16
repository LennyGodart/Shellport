#!/usr/bin/env bash
# Copies this version's releases (server/releases/*/…<version>…, made by
# build-linux.sh --publish and the Windows build) to the Shellport server on
# TrueNAS. Installed copies then offer the update and install it themselves.
#
#   ./publish-truenas.sh                              # user@nas.example
#   ./publish-truenas.sh truenas_admin@nas.local
#   SHELLPORT_RELEASES=/mnt/tank/shellport/releases ./publish-truenas.sh
#
# With the key setup-release-key.sh makes (once), it asks for no password:
# the key signs in and the releases folder belongs to that user. Without it,
# it asks for the SSH password and for the sudo password: the folder then
# belongs to the TrueNAS apps user (568), which the server runs as.
set -euo pipefail
cd "$(dirname "$0")"

target="${1:-${SHELLPORT_TRUENAS:-}}"
if [ -z "$target" ]; then echo "Usage: $0 user@nas   (or set SHELLPORT_TRUENAS=user@nas)" >&2; exit 1; fi
dest="${SHELLPORT_RELEASES:-/mnt/tank/shellport/releases}"

# the upload key, when setup-release-key.sh made one
config_dir() {
    if [ -n "${APPDATA:-}" ]; then
        cygpath -u "$APPDATA" 2>/dev/null || echo "$APPDATA"
    else
        echo "${XDG_CONFIG_HOME:-$HOME/.config}"
    fi
}
key="${SHELLPORT_SSH_KEY:-$(config_dir)/Shellport-release/truenas_ed25519}"
ssh_opts=()
if [ -f "$key" ]; then
    ssh_opts=(-i "$key" -o IdentitiesOnly=yes)
    echo "Signing in with the key $key"
fi
# (up to the closing quote, so a Windows line ending is left out)
version=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -n1)

# this version's files, as <platform>/<file>
files=()
for f in server/releases/*/*; do
    [ -f "$f" ] || continue
    case "$(basename "$f")" in *"-$version"*) files+=("${f#server/releases/}") ;; esac
done
if [ ${#files[@]} -eq 0 ]; then
    echo "No releases of $version in server/releases. Run ./build-linux.sh --publish first." >&2
    exit 1
fi
echo "Publishing Shellport $version to $target:$dest"
printf '  %s\n' "${files[@]}"

if [ ${#ssh_opts[@]} -gt 0 ]; then
    # with the key every connection signs in by itself
    remote() { ssh "${ssh_opts[@]}" "$@"; }
else
    # one SSH connection for all steps, so the password is asked only once
    # (Git Bash cannot share one and asks again, but the upload works)
    ctl="${XDG_RUNTIME_DIR:-/tmp}/shellport-publish-$$"
    ssh -o ControlMaster=yes -o ControlPath="$ctl" -o ControlPersist=300 -fN "$target"
    trap 'ssh -o ControlPath="$ctl" -O exit "$target" 2>/dev/null || true' EXIT
    remote() { ssh -o ControlPath="$ctl" "$@"; }
fi

up="/tmp/shellport-upload-$version-$$"
tar -C server/releases -cf - "${files[@]}" | remote "$target" "rm -rf '$up' && mkdir -p '$up' && tar -C '$up' -xf -"

# into the releases folder (the server reads it at every update check, no restart)
# (without sudo when the folder is the user's own: see setup-release-key.sh)
remote -t "$target" "set -e
if [ -d '$dest' ] && [ -z \"\$(find '$dest' ! -writable -print -quit 2>/dev/null)\" ]; then
    cp -r '$up/.' '$dest/'
    chmod -R u+rwX,go+rX '$dest'
else
    sudo mkdir -p '$dest'
    sudo cp -r '$up/.' '$dest/'
    sudo chown -R 568:568 '$dest'
fi
rm -rf '$up'
echo
echo 'Now on the server:'
ls -l '$dest'/*/ | grep -E '^(/|total|-)' | grep -v '^total'"
echo "Done: installed copies find Shellport $version at their next update check."
