#!/usr/bin/env bash
# Builds the Shellport sync server image on this computer and loads it into
# Docker on a TrueNAS SCALE machine (24.10 or newer) over SSH. The TrueNAS
# app (shellport-app.yaml, "Install via YAML") then runs this image.
#
#   ./server/truenas/deploy-truenas.sh truenas_admin@192.168.1.10
#   ./server/truenas/deploy-truenas.sh truenas_admin@nas.local 1.1.0-test
#   ./server/truenas/deploy-truenas.sh --build-only        # only build here
#
# The SSH user needs sudo rights on TrueNAS (Docker belongs to root there).
# Optional: SSH_OPTS="-p 2222" for another SSH port.
set -euo pipefail

usage() {
    sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'
    exit 2
}

target=""
build_only=false
case "${1:-}" in
    ""|-h|--help) usage ;;
    --build-only) build_only=true ;;
    *) target="$1" ;;
esac

here="$(cd "$(dirname "$0")" && pwd)"
app="$(cd "$here/../.." && pwd)"          # the Rust workspace (app/)
version=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' "$app/server/Cargo.toml" | head -n1)
tag="${2:-$version}"
image="shellport-server"

command -v docker >/dev/null || { echo "docker is not installed on this computer" >&2; exit 1; }

# check the login first, so a missing key shows up before the build
if ! $build_only; then
    echo "==> Checking SSH access to $target"
    if ! ssh ${SSH_OPTS:-} -o ConnectTimeout=10 "$target" true; then
        pub=$(ls ~/.ssh/id_ed25519.pub ~/.ssh/id_ecdsa.pub ~/.ssh/id_rsa.pub 2>/dev/null | head -n1 || true)
        cat >&2 <<HINT

SSH login to $target failed. TrueNAS accepts only SSH keys by default:
  1. Show your public key here:   cat ${pub:-~/.ssh/id_ed25519.pub}
     (none yet? create one with:  ssh-keygen -t ed25519)
  2. TrueNAS → Credentials → Users → ${target%@*} → Edit → "Authorized Keys":
     paste the whole line, Save.
  3. Run this script again.
Older TrueNAS installs call the admin user "admin" instead of "truenas_admin".
HINT
        exit 1
    fi
fi

# A small build context: only the server, its protocol crate and the lock
# file (the same set Shellport's own server setup uploads), not the client.
ctx="$(mktemp -d)"
trap 'rm -rf "$ctx"' EXIT
mkdir -p "$ctx/server" "$ctx/crates"
cp "$app/Cargo.lock" "$ctx/"
cp -r "$app/crates/proto" "$ctx/crates/proto"
cp -r "$app/server/src" "$app/server/Cargo.toml" "$app/server/Dockerfile" "$ctx/server/"
cat > "$ctx/Cargo.toml" <<'TOML'
[workspace]
members = ["server", "crates/proto"]
resolver = "2"

[profile.release]
opt-level = 3
strip = true
TOML

echo "==> Building $image:$tag (first time takes a few minutes)"
docker build --pull -f "$ctx/server/Dockerfile" -t "$image:$tag" -t "$image:latest" "$ctx"
docker run --rm "$image:$tag" version

if $build_only; then
    echo "==> Built $image:$tag and $image:latest (not sent anywhere)"
    exit 0
fi

echo "==> Copying the image to $target"
remote_file=$(docker save "$image:$tag" "$image:latest" | gzip -1 \
    | ssh ${SSH_OPTS:-} "$target" 'f=$(mktemp /tmp/shellport-image.XXXXXX) && cat > "$f" && echo "$f"')
[ -n "$remote_file" ] || { echo "copying the image failed" >&2; exit 1; }

echo "==> Loading it into Docker on $target (sudo may ask for your TrueNAS password)"
# (rc, not status: that name is read-only in zsh, the TrueNAS login shell)
ssh -t ${SSH_OPTS:-} "$target" "sudo docker load -i '$remote_file'; rc=\$?; rm -f '$remote_file'; exit \$rc"

echo
echo "Done: $image:$tag (also tagged latest) is now on $target."
echo "First time: install the app with server/truenas/shellport-app.yaml (see ANLEITUNG-TRUENAS.md)."
echo "Update:     TrueNAS → Apps → shellport → Stop, then Start (it uses $image:latest)."
