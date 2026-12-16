# Builds the Shellport installers and (optionally) publishes them to your server.
#
#   .\build-release.ps1                      # dist\Shellport-Setup-<version>.exe and dist\Shellport-<version>.msi
#   .\build-release.ps1 -SignKey release.key # sign with this key (writes the .sig signature)
#
# Without -SignKey the key in %APPDATA%\Shellport-release\release.key is
# used when it exists (shellport --gen-release-key creates one).
#   .\build-release.ps1 -Publish             # also copy into server\releases\windows-x86_64
#   .\build-release.ps1 -VerifyMsi           # also unpack the MSI once to check it
#
# The .exe installer is the program itself: started under a name containing
# "Setup" it installs for the current user. The .msi package (build-msi.ps1)
# does the same through Windows Installer. Installed copies find updates on
# your server (Settings > Updates).

param(
    [string]$SignKey = "",
    [switch]$Publish,
    [switch]$VerifyMsi
)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

if ($SignKey -eq "") {
    $defaultKey = Join-Path $env:APPDATA "Shellport-release\release.key"
    if (Test-Path $defaultKey) { $SignKey = $defaultKey }
    else { Write-Warning "No release key ($defaultKey): the installer is not signed." }
}

$version = (Select-String -Path "Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
Write-Host "Building Shellport $version (release)..."
# its own build folder, so a Shellport started from target\release does not
# block the build
cargo build --release -p shellport --target-dir target\dist-build
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

New-Item -ItemType Directory -Force dist | Out-Null
$setup = Join-Path (Resolve-Path dist) "Shellport-Setup-$version.exe"
Copy-Item "target\dist-build\release\shellport.exe" $setup -Force
$hash = (Get-FileHash $setup -Algorithm SHA256).Hash.ToLower()
Write-Host "Installer: $setup"
Write-Host "SHA-256:   $hash"

if ($SignKey -ne "") {
    # a window program: wait for it to finish
    $p = Start-Process -FilePath $setup -ArgumentList @("--sign-release", "`"$setup`"", "`"$SignKey`"") -Wait -PassThru -WindowStyle Hidden
    if ($p.ExitCode -ne 0) { throw "signing failed" }
    Write-Host "Signature: $setup.sig"
}

# the same program as an MSI package
& (Join-Path $PSScriptRoot "build-msi.ps1") -Exe "target\dist-build\release\shellport.exe" -Version $version -OutDir dist -Verify:$VerifyMsi

if ($Publish) {
    $target = "server\releases\windows-x86_64"
    New-Item -ItemType Directory -Force $target | Out-Null
    Copy-Item $setup $target -Force
    if (Test-Path "$setup.sig") { Copy-Item "$setup.sig" $target -Force }
    Write-Host "Published to $target (the server offers the newest version automatically)."
}
