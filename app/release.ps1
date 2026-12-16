# One whole release from Windows: the version, the Windows and Linux builds
# (signed when the release key exists), the release notes next to every
# update file, the upload to the Shellport server and a check that the
# server now offers this version on all four platforms.
#
#   .\release.ps1 -Version 1.2.4 -Notes notes.txt
#   .\release.ps1 -Notes notes.txt                      # keep the version in Cargo.toml
#   .\release.ps1 -Version 1.2.4 -Notes notes.txt -NoUpload   # build and prepare only
#
# The notes file is plain text (devices show it unformatted under Settings >
# Updates). Run this in a terminal: Windows PowerShell treats cargo's
# progress output as an error when the output is redirected. The upload asks
# for the server's SSH and sudo passwords, or for none once
# setup-release-key.sh has set up a key (run it once in Git Bash).
# Committing and pushing stay with you; the script says what to run at the end.

param(
    [string]$Version = "",
    [Parameter(Mandatory = $true)][string]$Notes,
    [string]$Target = $env:SHELLPORT_TRUENAS,
    [string]$Server = $env:SHELLPORT_SERVER,
    [switch]$NoUpload
)

$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

function Step([string]$text) { Write-Host ""; Write-Host "== $text" -ForegroundColor Cyan }

if (-not $NoUpload -and ([string]::IsNullOrWhiteSpace($Target) -or [string]::IsNullOrWhiteSpace($Server))) {
    throw "Say where to upload: -Target user@nas -Server http://nas:18080 (or set SHELLPORT_TRUENAS and SHELLPORT_SERVER), or use -NoUpload."
}
$notesText = [System.IO.File]::ReadAllText((Resolve-Path $Notes))
if ($notesText.Trim() -eq "") { throw "The notes file $Notes is empty." }

# ----- version ------------------------------------------------------------------
if ($Version -ne "") {
    if ($Version -notmatch '^\d{1,3}\.\d{1,3}\.\d{1,5}$') { throw "The version must look like 1.2.4, not '$Version'." }
    $toml = [System.IO.File]::ReadAllText((Resolve-Path "Cargo.toml"))
    $toml = ([regex]'(?m)^version = "[^"]*"').Replace($toml, "version = `"$Version`"", 1)
    [System.IO.File]::WriteAllText((Resolve-Path "Cargo.toml"), $toml)
}
$version = (Select-String -Path "Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
Step "Shellport $version"

# ----- builds (both sign with the release key when there is one) ------------------
Step "Windows installer"
& (Join-Path $PSScriptRoot "build-release.ps1") -Publish
Step "Linux packages (in WSL)"
& (Join-Path $PSScriptRoot "build-linux.ps1") -Publish

# ----- the release notes next to every update file ---------------------------------
$files = [ordered]@{
    "windows-x86_64"   = "server\releases\windows-x86_64\Shellport-Setup-$version.exe"
    "linux-x86_64"     = "server\releases\linux-x86_64\Shellport-linux-x86_64-$version"
    "linux-x86_64-deb" = "server\releases\linux-x86_64-deb\Shellport-deb-$version"
    "linux-x86_64-rpm" = "server\releases\linux-x86_64-rpm\Shellport-rpm-$version"
}
Step "Release notes"
foreach ($platform in $files.Keys) {
    $file = $files[$platform]
    if (-not (Test-Path $file)) { throw "Missing after the builds: $file" }
    [System.IO.File]::WriteAllText((Join-Path $PSScriptRoot "$file.notes.md"), $notesText)
    $signed = if (Test-Path "$file.sig") { "signed" } else { "NOT signed" }
    Write-Host ("  {0,-18} {1}" -f $platform, $signed)
}

if ($NoUpload) {
    Write-Host ""
    Write-Host "Built and prepared in server\releases (not uploaded)."
    exit 0
}

# ----- upload ----------------------------------------------------------------------
Step "Upload to $Target"
$bash = Join-Path $env:ProgramFiles "Git\bin\bash.exe"
if (-not (Test-Path $bash)) { throw "Git Bash ($bash) is needed for the upload." }
& $bash ./publish-truenas.sh $Target
if ($LASTEXITCODE -ne 0) { throw "The upload failed." }

# ----- what the server offers now ----------------------------------------------------
Step "Check $Server"
$bad = 0
foreach ($platform in $files.Keys) {
    $file = $files[$platform]
    $sha = (Get-FileHash $file -Algorithm SHA256).Hash.ToLower()
    try {
        $m = Invoke-RestMethod -Uri "$Server/api/v1/updates/latest?platform=$platform" -TimeoutSec 15
        $ok = ($m.version -eq $version) -and ($m.sha256 -eq $sha)
        $sig = if ($m.signature) { "signed" } else { "unsigned" }
        $notes = if ($m.notes) { "notes" } else { "no notes" }
        $state = if ($ok) { "ok" } else { "MISMATCH (server has $($m.version), $($m.sha256.Substring(0, 12)))" }
        Write-Host ("  {0,-18} {1}  {2}, {3}, {4}" -f $platform, $m.version, $state, $sig, $notes)
        if (-not $ok) { $bad++ }
    } catch {
        Write-Host ("  {0,-18} not reachable: {1}" -f $platform, $_.Exception.Message)
        $bad++
    }
}
if ($bad -gt 0) { throw "The server does not offer $version everywhere yet." }

Write-Host ""
Write-Host "Shellport $version is on the server. To record it in Git:" -ForegroundColor Green
Write-Host "  git add Cargo.toml Cargo.lock; git commit -m `"Version $version`"; git push"
