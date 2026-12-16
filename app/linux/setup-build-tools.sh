#!/usr/bin/env bash
# One-time setup of what build-linux.sh needs, on Linux or inside WSL on
# Windows (Ubuntu/Debian through apt, Fedora/Nobara through dnf): a C
# compiler with make and perl (for the OpenSSL built into the program), the
# .deb and .rpm packers, Rust, and Zig with cargo-zigbuild (so the program
# also runs on older distributions).
#
#   sudo ./linux/setup-build-tools.sh --system   # the system packages (as root)
#   ./linux/setup-build-tools.sh                 # Rust and Zig for this user
set -euo pipefail

if [ "${1:-}" = "--system" ]; then
    if command -v apt-get >/dev/null 2>&1; then
        export DEBIAN_FRONTEND=noninteractive
        apt-get update -qq
        # rpm: to build the package for Fedora and openSUSE as well
        apt-get install -y -qq build-essential pkg-config perl make python3-venv curl ca-certificates rpm
    elif command -v dnf >/dev/null 2>&1; then
        # rpm-build for the .rpm, dpkg for dpkg-deb (the .deb)
        dnf install -y -q gcc gcc-c++ make perl pkgconf-pkg-config python3 curl ca-certificates rpm-build dpkg
    else
        echo "Neither apt-get nor dnf found. Install these yourself: a C compiler," >&2
        echo "make, perl, pkg-config, python3 with venv, curl, rpmbuild and dpkg-deb." >&2
        exit 1
    fi
    echo "System packages ready."
    exit 0
fi

if [ ! -x "$HOME/.cargo/bin/cargo" ] && ! command -v cargo >/dev/null 2>&1; then
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
fi

tools="$HOME/.local/share/shellport-build-tools"
if [ ! -x "$tools/bin/cargo-zigbuild" ]; then
    python3 -m venv "$tools"
    "$tools/bin/pip" install --quiet ziglang cargo-zigbuild
fi
echo "Build tools ready."
