#!/usr/bin/env bash
# Once: lets publish-truenas.sh (and so release.ps1) upload without any
# password. Asks for the SSH and the sudo password one last time.
#
#   ./setup-release-key.sh                          # user@nas.example
#   ./setup-release-key.sh truenas_admin@nas.local
#
# 1. Makes an SSH key of its own for the uploads (no passphrase, so a
#    release runs through), next to the release signing key:
#    %APPDATA%\Shellport-release\truenas_ed25519 on Windows,
#    ~/.config/Shellport-release/truenas_ed25519 elsewhere
#    (SHELLPORT_SSH_KEY picks another file).
# 2. Adds its public half to the user on the server. On TrueNAS through its
#    own user settings (midclt), so TrueNAS keeps it; elsewhere in
#    ~/.ssh/authorized_keys.
# 3. Hands the releases folder to that user (readable for everyone, as the
#    server reads it read-only), so copying into it needs no sudo.
set -euo pipefail
cd "$(dirname "$0")"

target="${1:-${SHELLPORT_TRUENAS:-}}"
if [ -z "$target" ]; then echo "Usage: $0 user@nas   (or set SHELLPORT_TRUENAS=user@nas)" >&2; exit 1; fi
dest="${SHELLPORT_RELEASES:-/mnt/tank/shellport/releases}"

config_dir() {
    if [ -n "${APPDATA:-}" ]; then
        cygpath -u "$APPDATA" 2>/dev/null || echo "$APPDATA"
    else
        echo "${XDG_CONFIG_HOME:-$HOME/.config}"
    fi
}
key="${SHELLPORT_SSH_KEY:-$(config_dir)/Shellport-release/truenas_ed25519}"

if [ ! -f "$key" ]; then
    mkdir -p "$(dirname "$key")"
    ssh-keygen -q -t ed25519 -N "" -C "shellport-release@$(hostname)" -f "$key"
    echo "New SSH key: $key"
else
    echo "SSH key: $key (already there)"
fi
chmod 600 "$key" 2>/dev/null || true
pub=$(cat "$key.pub")

# what runs on the server (sudo asks for its password on the terminal)
remote_script='set -e
key="$1"; dest="$2"; me="$(id -un)"
if command -v midclt >/dev/null 2>&1; then
    sudo python3 - "$me" "$key" <<"PY"
import json, subprocess, sys
user, key = sys.argv[1], sys.argv[2]
found = json.loads(subprocess.check_output(["midclt", "call", "user.query", json.dumps([["username", "=", user]])]))
if not found:
    sys.exit("No TrueNAS user named " + user)
u = found[0]
keys = (u.get("sshpubkey") or "").strip()
if key in keys.splitlines():
    print("The key is already set for " + user + ".")
else:
    new = (keys + "\n" + key).strip()
    subprocess.check_call(["midclt", "call", "user.update", str(u["id"]), json.dumps({"sshpubkey": new})], stdout=subprocess.DEVNULL)
    print("Key added to the TrueNAS user " + user + ".")
PY
else
    mkdir -p ~/.ssh && chmod 700 ~/.ssh
    touch ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys
    grep -qxF "$key" ~/.ssh/authorized_keys || echo "$key" >> ~/.ssh/authorized_keys
    echo "Key added to ~/.ssh/authorized_keys of $me."
fi
sudo mkdir -p "$dest"
sudo chown -R "$me" "$dest"
sudo chmod -R u+rwX,go+rX "$dest"
echo "$dest now belongs to $me: uploads need no sudo."'

echo "Setting it up on $target (SSH password, then sudo password):"
printf '%s\n' "$remote_script" | ssh "$target" "cat > /tmp/shellport-key-setup.sh"
# (rc, not status: zsh, TrueNAS' login shell, keeps that name for itself)
ssh -t "$target" "bash /tmp/shellport-key-setup.sh '$pub' '$dest'; rc=\$?; rm -f /tmp/shellport-key-setup.sh; exit \$rc"

echo
if ssh -i "$key" -o IdentitiesOnly=yes -o BatchMode=yes -o ConnectTimeout=10 "$target" "test -w '$dest'"; then
    echo "Done: the key signs in and the releases folder is writable. release.ps1 asks for no password now."
else
    echo "The key does not sign in yet (or the folder is not writable). Uploads still work with passwords." >&2
    exit 1
fi
