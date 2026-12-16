# Builds the Linux installers on Windows, inside WSL (Ubuntu): copies the
# sources into WSL (building there is much faster than on the Windows
# drive), runs build-linux.sh and brings the packages back into dist\.
#
#   .\build-linux.ps1                # the .deb, the .rpm and the .tar.gz in dist\
#   .\build-linux.ps1 -Publish       # also into server\releases\linux-x86_64 for updates
#   .\build-linux.ps1 -Setup         # first time: install the build tools in WSL
#
# Needs WSL with Ubuntu (wsl --install). -Setup asks WSL for root rights
# once to install the compiler packages.

param(
    [string]$Distro = "Ubuntu",
    [switch]$Setup,
    [switch]$Publish
)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

function Wsl([string[]]$arguments, [switch]$Root) {
    $all = @("-d", $Distro)
    if ($Root) { $all += @("-u", "root") }
    $all += @("--") + $arguments
    & wsl.exe @all
    if ($LASTEXITCODE -ne 0) { throw "WSL command failed: $($arguments -join ' ')" }
}

$src = ((& wsl.exe -d $Distro -- wslpath -a ($PSScriptRoot -replace '\\', '/')) -replace "`0", "").Trim()
if (-not $src) { throw "WSL ($Distro) is not available. Install it with: wsl --install" }

if ($Setup) {
    Wsl @("bash", "$src/linux/setup-build-tools.sh", "--system") -Root
    Wsl @("bash", "$src/linux/setup-build-tools.sh")
}

# copy the sources (not build output) into WSL and build there
$copy = @'
set -e
src="$1"; work="$HOME/.cache/shellport-linux-build-v2"
mkdir -p "$work"
tar -C "$src" --exclude=./.git --exclude=./target --exclude=./dist --exclude=./server/releases -cf - . | tar -C "$work" -xf -
cd "$work"
sed -i 's/\r$//' build-linux.sh linux/setup-build-tools.sh
# the release key Windows signs with signs the Linux updates too
if [ -n "$3" ]; then export SHELLPORT_RELEASE_KEY="$3"; fi
bash ./build-linux.sh $2
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | tr -d '\r' | head -n1)
mkdir -p "$src/dist"
cp "dist/shellport_${version}_amd64.deb" "dist/shellport-${version}-linux-x86_64.tar.gz" "$src/dist/"
if [ -f "dist/shellport-${version}-1.x86_64.rpm" ]; then cp "dist/shellport-${version}-1.x86_64.rpm" "$src/dist/"; fi
if [ "$2" = "--publish" ]; then
    # the program, the .deb and the .rpm for updates, each with its signature
    for kind in linux-x86_64 linux-x86_64-deb linux-x86_64-rpm; do
        [ -d "server/releases/$kind" ] || continue
        mkdir -p "$src/server/releases/$kind"
        for f in "server/releases/$kind/"*"-$version" "server/releases/$kind/"*"-$version.sig"; do
            if [ -f "$f" ]; then cp "$f" "$src/server/releases/$kind/"; fi
        done
    done
fi
'@
$script = Join-Path ([System.IO.Path]::GetTempPath()) "shellport-linux-build.sh"
[System.IO.File]::WriteAllText($script, ($copy -replace "`r`n", "`n"))
$scriptWsl = ((& wsl.exe -d $Distro -- wslpath -a ($script -replace '\\', '/')) -replace "`0", "").Trim()
$flag = if ($Publish) { "--publish" } else { "" }
# the release key (%APPDATA%\Shellport-release\release.key), as WSL sees it
$keyWin = Join-Path $env:APPDATA "Shellport-release\release.key"
$keyWsl = ""
if (Test-Path $keyWin) {
    $keyWsl = ((& wsl.exe -d $Distro -- wslpath -a ($keyWin -replace '\\', '/')) -replace "`0", "").Trim()
}
Wsl @("bash", $scriptWsl, $src, $flag, $keyWsl)
Write-Host "Linux installers are in $PSScriptRoot\dist"
