#!/usr/bin/env bash
# Builds Shellport for Linux (x86_64) and packs its installers into dist/:
#
#   shellport_<version>_amd64.deb             Debian, Ubuntu, Mint, Pop!_OS ...
#   shellport-<version>-1.x86_64.rpm          Fedora, openSUSE, RHEL/Alma/Rocky ...
#                                             (when rpmbuild is installed)
#   shellport-<version>-linux-x86_64.tar.gz   any distribution: unpack, ./install.sh
#
# With cargo-zigbuild (linux/setup-build-tools.sh sets it up) the program is
# built for glibc 2.31, so it runs on distributions from 2020 on (Ubuntu
# 20.04, Debian 11, Fedora 32 and newer); otherwise for this system's glibc.
# OpenSSL is built in, so it needs no OpenSSL package.
#
#   ./build-linux.sh             # build and pack
#   ./build-linux.sh --publish   # also put the program into server/releases/linux-x86_64,
#                                # where installed copies find it as an update
# From Windows, build-linux.ps1 runs this inside WSL.
set -euo pipefail
cd "$(dirname "$0")"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | tr -d '\r' | head -n1)
target=x86_64-unknown-linux-gnu
tools="$HOME/.local/share/shellport-build-tools/bin"
[ -d "$tools" ] && export PATH="$tools:$PATH"
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
mkdir -p dist

echo "Building Shellport $version for Linux..."
if command -v cargo-zigbuild >/dev/null 2>&1; then
    glibc=2.31
    cargo zigbuild --release -p shellport --target "$target.$glibc" --target-dir target/linux-build
    bin="target/linux-build/$target/release/shellport"
else
    # (not "ldd --version | head -n1": head ends the pipe early, ldd gets
    # SIGPIPE, and with pipefail the script stops without a word)
    glibc=$(getconf GNU_LIBC_VERSION | sed -n 's/^glibc //p')
    cargo build --release -p shellport --target-dir target/linux-build
    bin="target/linux-build/release/shellport"
fi
"$bin" --version

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

# the icon and the menu entry
"$bin" --write-icon "$stage/shellport.png"
cat > "$stage/shellport.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Shellport
GenericName=SSH Client
Comment=SSH client with your own sync server
Exec=shellport
Icon=shellport
Terminal=false
Categories=Network;RemoteAccess;
Keywords=ssh;sftp;terminal;tunnel;
StartupWMClass=shellport
EOF

# ----- .deb -------------------------------------------------------------------
deb="$stage/deb"
mkdir -p "$deb/DEBIAN" "$deb/usr/bin" "$deb/usr/share/applications" \
    "$deb/usr/share/icons/hicolor/256x256/apps" "$deb/usr/share/doc/shellport"
install -m 0755 "$bin" "$deb/usr/bin/shellport"
install -m 0644 "$stage/shellport.desktop" "$deb/usr/share/applications/shellport.desktop"
install -m 0644 "$stage/shellport.png" "$deb/usr/share/icons/hicolor/256x256/apps/shellport.png"
cat > "$deb/usr/share/doc/shellport/copyright" <<EOF
Shellport $version, MIT license.
The terminal font (Source Code Pro, Nerd Font build) is under the SIL Open Font License 1.1.
EOF
size=$(du -sk "$deb/usr" | cut -f1)
# the window libraries are loaded while it runs; most desktops have them all
cat > "$deb/DEBIAN/control" <<EOF
Package: shellport
Version: $version
Section: net
Priority: optional
Architecture: amd64
Installed-Size: $size
Depends: libc6 (>= $glibc), libgcc-s1, libgl1, libegl1, libxkbcommon0
Recommends: libwayland-client0, libwayland-egl1, libxkbcommon-x11-0, libxcursor1, libxrandr2, libxi6, xdg-desktop-portal
Maintainer: Shellport <shellport@localhost>
Description: SSH client with your own sync server
 Shellport is an SSH client with SFTP, port forwarding, jump hosts,
 snippets, console sharing and end-to-end encrypted sync of all hosts
 through your own Shellport server.
EOF
cat > "$deb/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q /usr/share/applications || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t /usr/share/icons/hicolor || true
exit 0
EOF
cp "$deb/DEBIAN/postinst" "$deb/DEBIAN/postrm"
chmod 0755 "$deb/DEBIAN/postinst" "$deb/DEBIAN/postrm"
debfile="dist/shellport_${version}_amd64.deb"
dpkg-deb --build --root-owner-group "$deb" "$debfile" >/dev/null

# ----- .rpm --------------------------------------------------------------------
rpmfile=""
if command -v rpmbuild >/dev/null 2>&1; then
    top="$stage/rpm"
    mkdir -p "$top/SOURCES" "$top/SPECS" "$top/BUILD" "$top/RPMS" "$top/SRPMS"
    install -m 0755 "$bin" "$top/SOURCES/shellport"
    install -m 0644 "$stage/shellport.desktop" "$stage/shellport.png" "$top/SOURCES/"
    # the libraries it links are found automatically (only glibc); the
    # window libraries it loads while running are recommended by their
    # Fedora names (other distributions skip names they don't know)
    cat > "$top/SPECS/shellport.spec" <<EOF
Name:           shellport
Version:        $version
Release:        1
Summary:        SSH client with your own sync server
License:        MIT
BuildArch:      x86_64
Recommends:     mesa-libEGL, mesa-libGL, libxkbcommon, libwayland-client, libwayland-egl, libXcursor, libXrandr, libXi, xdg-desktop-portal

%description
Shellport is an SSH client with SFTP, port forwarding, jump hosts,
snippets, console sharing and end-to-end encrypted sync of all hosts
through your own Shellport server.

%install
mkdir -p %{buildroot}/usr/bin %{buildroot}/usr/share/applications %{buildroot}/usr/share/icons/hicolor/256x256/apps
install -m 0755 %{_sourcedir}/shellport %{buildroot}/usr/bin/shellport
install -m 0644 %{_sourcedir}/shellport.desktop %{buildroot}/usr/share/applications/shellport.desktop
install -m 0644 %{_sourcedir}/shellport.png %{buildroot}/usr/share/icons/hicolor/256x256/apps/shellport.png

%files
/usr/bin/shellport
/usr/share/applications/shellport.desktop
/usr/share/icons/hicolor/256x256/apps/shellport.png

%post
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q /usr/share/applications || :
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t /usr/share/icons/hicolor || :

%postun
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q /usr/share/applications || :
EOF
    rpmbuild --quiet --define "_buildhost localhost" --define "_topdir $top" --define "debug_package %{nil}" --define "__strip /bin/true" \
        --define "_build_id_links none" -bb "$top/SPECS/shellport.spec"
    rpmfile="dist/shellport-${version}-1.x86_64.rpm"
    cp "$top/RPMS/x86_64/shellport-${version}-1.x86_64.rpm" "$rpmfile"
fi

# ----- .tar.gz with install.sh -------------------------------------------------
name="shellport-${version}-linux-x86_64"
dir="$stage/$name"
mkdir -p "$dir"
install -m 0755 "$bin" "$dir/shellport"
install -m 0644 "$stage/shellport.png" "$stage/shellport.desktop" "$dir/"
cat > "$dir/install.sh" <<'EOF'
#!/bin/sh
# Installs Shellport for this user (no root needed): the program in
# ~/.local/bin, an entry in the applications menu and the icon.
# Run it again from a newer version to update.
set -e
here=$(cd "$(dirname "$0")" && pwd)
data="${XDG_DATA_HOME:-$HOME/.local/share}"
bin="$HOME/.local/bin"
mkdir -p "$bin" "$data/applications" "$data/icons/hicolor/256x256/apps"
install -m 0755 "$here/shellport" "$bin/shellport"
install -m 0644 "$here/shellport.png" "$data/icons/hicolor/256x256/apps/shellport.png"
sed "s|^Exec=shellport|Exec=$bin/shellport|" "$here/shellport.desktop" > "$data/applications/shellport.desktop"
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$data/applications" || true
echo "Shellport is installed. Find it in your applications menu, or run $bin/shellport"
case ":$PATH:" in *":$bin:"*) ;; *) echo "(add $bin to your PATH to start it with 'shellport' in a terminal)" ;; esac
EOF
cat > "$dir/uninstall.sh" <<'EOF'
#!/bin/sh
# Removes what install.sh put in place. Your hosts and settings stay in
# ~/.config/Shellport; delete that folder as well to remove them too.
set -e
data="${XDG_DATA_HOME:-$HOME/.local/share}"
rm -f "$HOME/.local/bin/shellport" "$data/applications/shellport.desktop" "$data/icons/hicolor/256x256/apps/shellport.png"
echo "Shellport is removed."
EOF
chmod 0755 "$dir/install.sh" "$dir/uninstall.sh"
cat > "$dir/README.txt" <<EOF
Shellport $version for Linux (x86_64; needs glibc $glibc or newer)

Install for your user:   ./install.sh
Remove it again:         ./uninstall.sh
Or start it right here:  ./shellport

The packages install it for everyone instead:
  Debian, Ubuntu, Mint:   sudo apt install ./shellport_${version}_amd64.deb
  Fedora:                 sudo dnf install ./shellport-${version}-1.x86_64.rpm
  openSUSE:               sudo zypper install ./shellport-${version}-1.x86_64.rpm
EOF
tarfile="dist/$name.tar.gz"
tar -C "$stage" -czf "$tarfile" "$name"

if [ "${1:-}" = "--publish" ]; then
    # one folder per kind of install; the server offers the newest file of
    # each (the version must end the name, hence no .deb / .rpm ending):
    #   linux-x86_64      the program itself (install.sh / portable copies replace their own file)
    #   linux-x86_64-deb  the .deb (copies installed from it update through dpkg)
    #   linux-x86_64-rpm  the .rpm (copies installed from it update through rpm)
    mkdir -p server/releases/linux-x86_64 server/releases/linux-x86_64-deb
    install -m 0755 "$bin" "server/releases/linux-x86_64/Shellport-linux-x86_64-$version"
    install -m 0644 "$debfile" "server/releases/linux-x86_64-deb/Shellport-deb-$version"
    if [ -n "$rpmfile" ]; then
        mkdir -p server/releases/linux-x86_64-rpm
        install -m 0644 "$rpmfile" "server/releases/linux-x86_64-rpm/Shellport-rpm-$version"
    fi
    # <file>.sig next to each, for devices that only take signed updates
    # (shellport --gen-release-key makes the key; build-linux.ps1 hands in
    # the one Windows uses)
    key="${SHELLPORT_RELEASE_KEY:-$HOME/.config/Shellport-release/release.key}"
    if [ -f "$key" ]; then
        for f in server/releases/linux-x86_64*/Shellport-*-"$version"; do
            "$bin" --sign-release "$f" "$key" >/dev/null
        done
        echo "Signed with $key."
    else
        echo "No release key ($key): the update files are not signed." >&2
    fi
    echo "Published to server/releases/linux-x86_64{,-deb,-rpm} (installed copies find it as an update)."
fi

echo "Package:  $debfile"
[ -n "$rpmfile" ] && echo "Package:  $rpmfile"
echo "Archive:  $tarfile"
echo "Needs:    glibc $glibc or newer"
