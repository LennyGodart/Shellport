# Builds the Shellport MSI package with what Windows itself brings: the
# Windows Installer automation interface writes the database and makecab
# packs the files. Nothing has to be installed. build-release.ps1 calls it.
#
#   .\build-msi.ps1 -Exe target\dist-build\release\shellport.exe -Version 1.1.2 -OutDir dist
#   .\build-msi.ps1 ... -Verify    # also unpack it once (msiexec /a) to check it
#
# The package installs Shellport for the current user (no administrator
# rights) into %LOCALAPPDATA%\Programs\Shellport, adds Start-menu and desktop
# shortcuts and an entry under "Installed apps", and replaces an older
# version when a newer one is installed (a newer one is never replaced by an
# older one).

param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$Version,
    [Parameter(Mandatory = $true)][string]$OutDir,
    [switch]$Verify
)

$ErrorActionPreference = "Stop"

# the same for every version: never change these
$UpgradeCode = "{676D316A-1478-42AD-8673-FD7B027378B9}"
$ComponentExe = "{BEFA297B-7695-4C11-8A55-CA0E9AAF2566}"
$ComponentShortcuts = "{8001C63A-29DA-4B24-A367-059682C685AE}"
$ComponentRegistry = "{C7F1D877-B0CF-4CA4-A821-6DE205AB29CC}"

if ($Version -notmatch '^\d{1,3}\.\d{1,3}\.\d{1,5}$') { throw "The version must look like 1.2.3, not '$Version'." }
$Exe = (Resolve-Path $Exe).Path
New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path

# One product code per version (from the version itself), so the same
# version cannot end up installed twice; a new package code every build.
function NameGuid([string]$text) {
    $hash = [System.Security.Cryptography.SHA1]::Create().ComputeHash([System.Text.Encoding]::UTF8.GetBytes($text))
    $b = [byte[]]$hash[0..15]
    $b[6] = [byte](($b[6] -band 0x0F) -bor 0x50)
    $b[8] = [byte](($b[8] -band 0x3F) -bor 0x80)
    $hex = -join ($b | ForEach-Object { $_.ToString("X2") })
    "{" + $hex.Substring(0, 8) + "-" + $hex.Substring(8, 4) + "-" + $hex.Substring(12, 4) + "-" + $hex.Substring(16, 4) + "-" + $hex.Substring(20, 12) + "}"
}
$ProductCode = NameGuid "Shellport product $Version"
$PackageCode = [guid]::NewGuid().ToString("B").ToUpper()

# a private work folder
$work = Join-Path ([System.IO.Path]::GetTempPath()) ("shellport-msi-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $work | Out-Null

# the files, named after their File table keys, and the icon
Copy-Item $Exe (Join-Path $work "ShellportExe")
$icon = Join-Path $work "ShellportIco"
$p = Start-Process -FilePath $Exe -ArgumentList @("--write-icon", "`"$icon`"") -Wait -PassThru -WindowStyle Hidden
if ($p.ExitCode -ne 0 -or -not (Test-Path $icon)) { throw "Shellport could not write its icon." }
$exeSize = (Get-Item (Join-Path $work "ShellportExe")).Length
$icoSize = (Get-Item $icon).Length

# the compressed cabinet carried inside the package
$ddf = @"
.OPTION EXPLICIT
.Set CabinetNameTemplate=shellport.cab
.Set DiskDirectoryTemplate="$work"
.Set Cabinet=on
.Set Compress=on
.Set CompressionType=LZX
.Set CompressionMemory=21
.Set MaxDiskSize=CDROM
.Set RptFileName=nul
.Set InfFileName=nul
"$work\ShellportExe" ShellportExe
"$work\ShellportIco" ShellportIco
"@
$ddfPath = Join-Path $work "files.ddf"
Set-Content -Path $ddfPath -Value $ddf -Encoding ASCII
$p = Start-Process -FilePath "makecab.exe" -ArgumentList @("/F", "`"$ddfPath`"") -WorkingDirectory $work -Wait -PassThru -WindowStyle Hidden
$cab = Join-Path $work "shellport.cab"
if ($p.ExitCode -ne 0 -or -not (Test-Path $cab)) { throw "makecab could not pack the files." }

# ----- the database -----------------------------------------------------------

$installer = New-Object -ComObject WindowsInstaller.Installer
# PowerShell wraps values it passes around; COM wants the plain ones
function Plain([object[]]$params) {
    $out = New-Object object[] $params.Count
    for ($i = 0; $i -lt $params.Count; $i++) {
        $v = $params[$i]
        $out[$i] = if ($null -eq $v) { $null } else { $v.PSObject.BaseObject }
    }
    , $out
}
function Call($obj, [string]$name, [object[]]$params = @()) {
    $obj.GetType().InvokeMember($name, [System.Reflection.BindingFlags]::InvokeMethod, $null, $obj, (Plain $params))
}
function GetProp($obj, [string]$name, [object[]]$params = @()) {
    $obj.GetType().InvokeMember($name, [System.Reflection.BindingFlags]::GetProperty, $null, $obj, (Plain $params))
}
function SetProp($obj, [string]$name, [object[]]$params) {
    [void]$obj.GetType().InvokeMember($name, [System.Reflection.BindingFlags]::SetProperty, $null, $obj, (Plain $params))
}

$msiTemp = Join-Path $work "Shellport.msi"
$db = Call $installer "OpenDatabase" @($msiTemp, 3)   # create

function Sql([string]$query) {
    $view = Call $db "OpenView" @($query)
    [void](Call $view "Execute")
    [void](Call $view "Close")
}

# one row; $null leaves a column empty, numbers go in as numbers, and a
# value starting with "file:" is read from that file into a stream column
function Row([string]$table, [string[]]$columns, [object[]]$values) {
    $cols = ($columns | ForEach-Object { '`' + $_ + '`' }) -join ", "
    $marks = ($columns | ForEach-Object { "?" }) -join ", "
    $view = Call $db "OpenView" @("INSERT INTO ``$table`` ($cols) VALUES ($marks)")
    $rec = Call $installer "CreateRecord" @($columns.Count)
    for ($i = 0; $i -lt $columns.Count; $i++) {
        $v = $values[$i]
        if ($null -eq $v) { continue }
        if ($v -is [int] -or $v -is [long]) {
            SetProp $rec "IntegerData" @(($i + 1), [int]$v)
        } elseif ($v -is [string] -and $v.StartsWith("file:")) {
            [void](Call $rec "SetStream" @(($i + 1), $v.Substring(5)))
        } else {
            SetProp $rec "StringData" @(($i + 1), [string]$v)
        }
    }
    [void](Call $view "Execute" @($rec))
    [void](Call $view "Close")
}

Sql 'CREATE TABLE `Property` (`Property` CHAR(72) NOT NULL, `Value` LONGCHAR NOT NULL LOCALIZABLE PRIMARY KEY `Property`)'
Sql 'CREATE TABLE `Directory` (`Directory` CHAR(72) NOT NULL, `Directory_Parent` CHAR(72), `DefaultDir` CHAR(255) NOT NULL LOCALIZABLE PRIMARY KEY `Directory`)'
Sql 'CREATE TABLE `Component` (`Component` CHAR(72) NOT NULL, `ComponentId` CHAR(38), `Directory_` CHAR(72) NOT NULL, `Attributes` SHORT NOT NULL, `Condition` CHAR(255), `KeyPath` CHAR(72) PRIMARY KEY `Component`)'
Sql 'CREATE TABLE `Feature` (`Feature` CHAR(38) NOT NULL, `Feature_Parent` CHAR(38), `Title` CHAR(64) LOCALIZABLE, `Description` CHAR(255) LOCALIZABLE, `Display` SHORT, `Level` SHORT NOT NULL, `Directory_` CHAR(72), `Attributes` SHORT NOT NULL PRIMARY KEY `Feature`)'
Sql 'CREATE TABLE `FeatureComponents` (`Feature_` CHAR(38) NOT NULL, `Component_` CHAR(72) NOT NULL PRIMARY KEY `Feature_`, `Component_`)'
Sql 'CREATE TABLE `File` (`File` CHAR(72) NOT NULL, `Component_` CHAR(72) NOT NULL, `FileName` CHAR(255) NOT NULL LOCALIZABLE, `FileSize` LONG NOT NULL, `Version` CHAR(72), `Language` CHAR(20), `Attributes` SHORT, `Sequence` SHORT NOT NULL PRIMARY KEY `File`)'
Sql 'CREATE TABLE `Media` (`DiskId` SHORT NOT NULL, `LastSequence` SHORT NOT NULL, `DiskPrompt` CHAR(64) LOCALIZABLE, `Cabinet` CHAR(255), `VolumeLabel` CHAR(32), `Source` CHAR(72) PRIMARY KEY `DiskId`)'
Sql 'CREATE TABLE `Shortcut` (`Shortcut` CHAR(72) NOT NULL, `Directory_` CHAR(72) NOT NULL, `Name` CHAR(128) NOT NULL LOCALIZABLE, `Component_` CHAR(72) NOT NULL, `Target` CHAR(72) NOT NULL, `Arguments` CHAR(255), `Description` CHAR(255) LOCALIZABLE, `Hotkey` SHORT, `Icon_` CHAR(72), `IconIndex` SHORT, `ShowCmd` SHORT, `WkDir` CHAR(72) PRIMARY KEY `Shortcut`)'
Sql 'CREATE TABLE `Icon` (`Name` CHAR(72) NOT NULL, `Data` OBJECT NOT NULL PRIMARY KEY `Name`)'
Sql 'CREATE TABLE `Registry` (`Registry` CHAR(72) NOT NULL, `Root` SHORT NOT NULL, `Key` CHAR(255) NOT NULL LOCALIZABLE, `Name` CHAR(255) LOCALIZABLE, `Value` LONGCHAR LOCALIZABLE, `Component_` CHAR(72) NOT NULL PRIMARY KEY `Registry`)'
Sql 'CREATE TABLE `RemoveFile` (`FileKey` CHAR(72) NOT NULL, `Component_` CHAR(72) NOT NULL, `FileName` CHAR(255) LOCALIZABLE, `DirProperty` CHAR(72) NOT NULL, `InstallMode` SHORT NOT NULL PRIMARY KEY `FileKey`)'
Sql 'CREATE TABLE `Upgrade` (`UpgradeCode` CHAR(38) NOT NULL, `VersionMin` CHAR(20), `VersionMax` CHAR(20), `Language` CHAR(255), `Attributes` LONG NOT NULL, `Remove` CHAR(255), `ActionProperty` CHAR(72) NOT NULL PRIMARY KEY `UpgradeCode`, `VersionMin`, `VersionMax`, `Language`, `Attributes`)'
Sql 'CREATE TABLE `LaunchCondition` (`Condition` CHAR(255) NOT NULL, `Description` CHAR(255) NOT NULL LOCALIZABLE PRIMARY KEY `Condition`)'
foreach ($t in @("InstallExecuteSequence", "InstallUISequence", "AdminExecuteSequence", "AdminUISequence")) {
    Sql ('CREATE TABLE `' + $t + '` (`Action` CHAR(72) NOT NULL, `Condition` CHAR(255), `Sequence` SHORT PRIMARY KEY `Action`)')
}

# what the product is
$prop = @("Property", "Value")
Row "Property" $prop @("ProductCode", $ProductCode)
Row "Property" $prop @("ProductName", "Shellport")
Row "Property" $prop @("ProductVersion", $Version)
Row "Property" $prop @("ProductLanguage", "1033")
Row "Property" $prop @("Manufacturer", "Shellport")
Row "Property" $prop @("UpgradeCode", $UpgradeCode)
Row "Property" $prop @("ARPPRODUCTICON", "ShellportIcon.ico")
Row "Property" $prop @("ARPCOMMENTS", "SSH client with your own sync server")
Row "Property" $prop @("ARPNOMODIFY", "1")
Row "Property" $prop @("ARPNOREPAIR", "1")
Row "Property" $prop @("DISABLEADVTSHORTCUTS", "1")
Row "Property" $prop @("SecureCustomProperties", "OLDERVERSIONSFOUND;NEWERVERSIONFOUND")

# where things go: %LOCALAPPDATA%\Programs\Shellport, the Start menu and the desktop
$dir = @("Directory", "Directory_Parent", "DefaultDir")
Row "Directory" $dir @("TARGETDIR", $null, "SourceDir")
Row "Directory" $dir @("LocalAppDataFolder", "TARGETDIR", ".")
Row "Directory" $dir @("UserProgramsDir", "LocalAppDataFolder", "Programs")
Row "Directory" $dir @("INSTALLDIR", "UserProgramsDir", "SHELLP~1|Shellport")
Row "Directory" $dir @("ProgramMenuFolder", "TARGETDIR", ".")
Row "Directory" $dir @("DesktopFolder", "TARGETDIR", ".")

# 256 = 64-bit component, 4 = a registry value marks it as installed
$comp = @("Component", "ComponentId", "Directory_", "Attributes", "Condition", "KeyPath")
Row "Component" $comp @("MainExe", $ComponentExe, "INSTALLDIR", 256, $null, "ShellportExe")
Row "Component" $comp @("Shortcuts", $ComponentShortcuts, "INSTALLDIR", 260, $null, "RegShortcuts")
Row "Component" $comp @("AppRegistry", $ComponentRegistry, "INSTALLDIR", 260, $null, "RegVersion")

Row "Feature" @("Feature", "Feature_Parent", "Title", "Description", "Display", "Level", "Directory_", "Attributes") @("Complete", $null, "Shellport", "The Shellport app", 1, 1, "INSTALLDIR", 0)
foreach ($c in @("MainExe", "Shortcuts", "AppRegistry")) {
    Row "FeatureComponents" @("Feature_", "Component_") @("Complete", $c)
}

$file = @("File", "Component_", "FileName", "FileSize", "Version", "Language", "Attributes", "Sequence")
Row "File" $file @("ShellportExe", "MainExe", "SHELLP~1.EXE|Shellport.exe", $exeSize, $null, $null, 0, 1)
Row "File" $file @("ShellportIco", "MainExe", "SHELLP~1.ICO|Shellport.ico", $icoSize, $null, $null, 0, 2)
Row "Media" @("DiskId", "LastSequence", "DiskPrompt", "Cabinet", "VolumeLabel", "Source") @(1, 2, $null, "#shellport.cab", $null, $null)

Row "Icon" @("Name", "Data") @("ShellportIcon.ico", "file:$icon")
$sc = @("Shortcut", "Directory_", "Name", "Component_", "Target", "Arguments", "Description", "Hotkey", "Icon_", "IconIndex", "ShowCmd", "WkDir")
Row "Shortcut" $sc @("StartMenuShortcut", "ProgramMenuFolder", "SHELLP~1|Shellport", "Shortcuts", "[#ShellportExe]", $null, "SSH client with your own sync server", $null, "ShellportIcon.ico", 0, $null, "INSTALLDIR")
Row "Shortcut" $sc @("DesktopShortcut", "DesktopFolder", "SHELLP~1|Shellport", "Shortcuts", "[#ShellportExe]", $null, "SSH client with your own sync server", $null, "ShellportIcon.ico", 0, $null, "INSTALLDIR")

# 1 = HKEY_CURRENT_USER. The app reads DisplayVersion to know it is
# installed, and MsiProductCode to hand its own uninstall to Windows Installer.
$uninstallKey = "Software\Microsoft\Windows\CurrentVersion\Uninstall\Shellport"
$reg = @("Registry", "Root", "Key", "Name", "Value", "Component_")
Row "Registry" $reg @("RegShortcuts", 1, "Software\Shellport", "MsiShortcuts", "#1", "Shortcuts")
Row "Registry" $reg @("RegVersion", 1, $uninstallKey, "DisplayVersion", "[ProductVersion]", "AppRegistry")
Row "Registry" $reg @("RegProductCode", 1, $uninstallKey, "MsiProductCode", "[ProductCode]", "AppRegistry")

# on uninstall: the copy an update leaves behind, and the folder itself
$rf = @("FileKey", "Component_", "FileName", "DirProperty", "InstallMode")
Row "RemoveFile" $rf @("RemoveOldExe", "MainExe", "SHELLP~2.EXE|Shellport.old.exe", "INSTALLDIR", 2)
Row "RemoveFile" $rf @("RemoveInstallDir", "Shortcuts", $null, "INSTALLDIR", 2)

# older versions are replaced (1 = keep feature choices, 256 = from 0.0.0 on);
# a newer one already installed stops this one (2 = only look)
$up = @("UpgradeCode", "VersionMin", "VersionMax", "Language", "Attributes", "Remove", "ActionProperty")
Row "Upgrade" $up @($UpgradeCode, "0.0.0", $Version, $null, 257, $null, "OLDERVERSIONSFOUND")
Row "Upgrade" $up @($UpgradeCode, $Version, $null, $null, 2, $null, "NEWERVERSIONFOUND")
Row "LaunchCondition" @("Condition", "Description") @("NOT NEWERVERSIONFOUND", "A newer version of Shellport is already installed.")

$seq = @("Action", "Condition", "Sequence")
$ui = [ordered]@{ FindRelatedProducts = 25; LaunchConditions = 100; ValidateProductID = 700; CostInitialize = 800; FileCost = 900; CostFinalize = 1000; MigrateFeatureStates = 1200; ExecuteAction = 1300 }
foreach ($a in $ui.Keys) { Row "InstallUISequence" $seq @($a, $null, $ui[$a]) }
$exec = [ordered]@{
    FindRelatedProducts = 25; LaunchConditions = 100; ValidateProductID = 700; CostInitialize = 800; FileCost = 900; CostFinalize = 1000
    MigrateFeatureStates = 1200; InstallValidate = 1400; RemoveExistingProducts = 1401; InstallInitialize = 1500; ProcessComponents = 1600
    UnpublishFeatures = 1800; RemoveRegistryValues = 2600; RemoveShortcuts = 3200; RemoveFiles = 3500; InstallFiles = 4000
    CreateShortcuts = 4500; WriteRegistryValues = 5000; RegisterUser = 6000; RegisterProduct = 6100; PublishFeatures = 6300
    PublishProduct = 6400; InstallFinalize = 6600
}
foreach ($a in $exec.Keys) { Row "InstallExecuteSequence" $seq @($a, $null, $exec[$a]) }
$adminUi = [ordered]@{ CostInitialize = 800; FileCost = 900; CostFinalize = 1000; ExecuteAction = 1300 }
foreach ($a in $adminUi.Keys) { Row "AdminUISequence" $seq @($a, $null, $adminUi[$a]) }
$adminExec = [ordered]@{ CostInitialize = 800; FileCost = 900; CostFinalize = 1000; InstallValidate = 1400; InstallInitialize = 1500; InstallAdminPackage = 3900; InstallFiles = 4000; InstallFinalize = 6600 }
foreach ($a in $adminExec.Keys) { Row "AdminExecuteSequence" $seq @($a, $null, $adminExec[$a]) }

# the cabinet as a stream inside the package
$view = Call $db "OpenView" @('SELECT `Name`, `Data` FROM `_Streams`')
[void](Call $view "Execute")
$rec = Call $installer "CreateRecord" @(2)
SetProp $rec "StringData" @(1, "shellport.cab")
[void](Call $rec "SetStream" @(2, $cab))
[void](Call $view "Modify" @(1, $rec))   # insert
[void](Call $view "Close")

# summary information: 64-bit, English; 200 = Windows Installer 2.0;
# 10 = compressed files (2) that need no administrator rights (8)
$si = GetProp $db "SummaryInformation" @(20)
SetProp $si "Property" @(1, [int16]1252)
SetProp $si "Property" @(2, "Installation Database")
SetProp $si "Property" @(3, "Shellport $Version")
SetProp $si "Property" @(4, "Shellport")
SetProp $si "Property" @(5, "Installer, SSH, Shellport")
SetProp $si "Property" @(6, "Installs Shellport $Version for the current user.")
SetProp $si "Property" @(7, "x64;1033")
SetProp $si "Property" @(9, $PackageCode)
SetProp $si "Property" @(14, 200)
SetProp $si "Property" @(15, 10)
SetProp $si "Property" @(18, "Shellport build-msi.ps1")
SetProp $si "Property" @(19, 2)
[void](Call $si "Persist")
[void](Call $db "Commit")
[System.Runtime.InteropServices.Marshal]::ReleaseComObject($db) | Out-Null
$db = $null
[System.GC]::Collect()
[System.GC]::WaitForPendingFinalizers()

$msi = Join-Path $OutDir "Shellport-$Version.msi"
Copy-Item $msiTemp $msi -Force
Write-Host "MSI:       $msi"
Write-Host "SHA-256:   $((Get-FileHash $msi -Algorithm SHA256).Hash.ToLower())"

if ($Verify) {
    # unpack it once like an administrator image (installs nothing) and compare
    $image = Join-Path $work "image"
    $log = Join-Path $work "admin.log"
    $p = Start-Process -FilePath "msiexec.exe" -ArgumentList @("/a", "`"$msi`"", "/qn", "TARGETDIR=`"$image`"", "/l*v", "`"$log`"") -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "Windows Installer could not unpack the package (exit $($p.ExitCode)); see $log" }
    $unpacked = Join-Path $image "Programs\Shellport\Shellport.exe"
    if (-not (Test-Path $unpacked)) { throw "The unpacked package has no Programs\Shellport\Shellport.exe; see $log" }
    if ((Get-FileHash $unpacked).Hash -ne (Get-FileHash $Exe).Hash) { throw "The unpacked program differs from the built one." }
    if (-not (Test-Path (Join-Path $image "Programs\Shellport\Shellport.ico"))) { throw "The unpacked package has no icon." }
    Write-Host "Verified:  Windows Installer unpacks it, and the program inside is the one just built."
}

# tidy up the work folder (it is only temporary files)
try { Remove-Item -Recurse -Force $work -ErrorAction Stop } catch { }
