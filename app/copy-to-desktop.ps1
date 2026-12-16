# Copies the finished installers of the current version into a folder on the
# desktop ("Shellport <version>"), with a short German note on which file is
# for what. Run it after build-release.ps1 and build-linux.ps1.

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot
$version = (Select-String -Path "Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value

$desktop = [Environment]::GetFolderPath("Desktop")
$target = Join-Path $desktop "Shellport $version"
New-Item -ItemType Directory -Force -Path $target | Out-Null

$files = @(
    "dist\Shellport-$version.msi",
    "dist\Shellport-Setup-$version.exe",
    "dist\shellport_${version}_amd64.deb",
    "dist\shellport-$version-1.x86_64.rpm",
    "dist\shellport-$version-linux-x86_64.tar.gz"
)
foreach ($f in $files) {
    if (Test-Path $f) { Copy-Item $f $target -Force } else { Write-Host "missing (not built yet): $f" }
}
Copy-Item "server\ANLEITUNG.md" (Join-Path $target "Server-Anleitung.md") -Force

$note = @"
Shellport $version

WINDOWS
  Shellport-$version.msi          Doppelklick: installiert Shellport fuer deinen Benutzer
                               (Startmenue, Desktop, "Installierte Apps"). Eine neuere
                               Version ersetzt die aeltere von selbst.
  Shellport-Setup-$version.exe    Dasselbe ohne Windows Installer: die App installiert
                               sich selbst und holt Updates von deinem Server.

LINUX (64 Bit; Ubuntu 20.04, Debian 11, Fedora 32 und neuer)
  shellport_${version}_amd64.deb    Ubuntu, Debian, Mint:  sudo apt install ./shellport_${version}_amd64.deb
  shellport-$version-1.x86_64.rpm   Fedora:   sudo dnf install ./shellport-$version-1.x86_64.rpm
                                   openSUSE: sudo zypper install ./shellport-$version-1.x86_64.rpm
  shellport-$version-linux-x86_64.tar.gz
                               Jede andere Distribution: entpacken, dann ./install.sh
                               (ohne root, nur fuer deinen Benutzer; ./uninstall.sh entfernt es)

SERVER
  Server-Anleitung.md          Eigener Sync-Server, Server aktualisieren, Konsole teilen.
"@
Set-Content -Path (Join-Path $target "LIESMICH.txt") -Value $note -Encoding UTF8
Get-ChildItem $target | ForEach-Object { "{0,-45} {1,8:N1} MB" -f $_.Name, ($_.Length / 1MB) }
Write-Host "Copied to $target"
