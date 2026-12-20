[CmdletBinding()]
param(
    [switch]$Build,
    [switch]$NoLaunch
)
$ErrorActionPreference = 'Stop'
$project = $PSScriptRoot
$sourceExe = Join-Path $project 'target\release\mftree.exe'
if ($Build -or -not (Test-Path -LiteralPath $sourceExe)) {
    Push-Location $project
    try {
        & cargo build --release --bin mftree
        if ($LASTEXITCODE -ne 0) { throw 'cargo build --release failed' }
    } finally { Pop-Location }
}

$version = (Get-Item -LiteralPath $sourceExe).VersionInfo.FileVersion
if ([string]::IsNullOrWhiteSpace($version)) { $version = '0.1.0' }

$installDir = Join-Path $env:LOCALAPPDATA 'Programs\MFTree'
New-Item -ItemType Directory -Force -Path $installDir | Out-Null
$installedExe = Join-Path $installDir 'mftree.exe'
$installedIco = Join-Path $installDir 'mftree.ico'
$uninstaller = Join-Path $installDir 'uninstall.ps1'

# Close a running copy so the executable can be replaced during an update.
Get-Process -Name 'mftree' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300

Copy-Item -LiteralPath $sourceExe -Destination $installedExe -Force
Copy-Item -LiteralPath (Join-Path $project 'assets\mftree.ico') -Destination $installedIco -Force

$uninstallBody = @'
param([switch]$Quiet)
$ErrorActionPreference = 'SilentlyContinue'
$installDir = $PSScriptRoot
$programs = [Environment]::GetFolderPath('Programs')
Remove-Item -LiteralPath (Join-Path $programs 'MFTree.lnk') -Force
Remove-Item -LiteralPath (Join-Path $programs 'MFTree') -Recurse -Force
Remove-Item -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MFTree' -Recurse -Force
Get-Process -Name 'mftree' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Set-Location -LiteralPath $env:TEMP
try {
    Remove-Item -LiteralPath $installDir -Recurse -Force -ErrorAction Stop
} catch {
    $cleanup = 'timeout /t 1 /nobreak >nul & rmdir /s /q "' + $installDir + '"'
    Start-Process -FilePath 'cmd.exe' -WindowStyle Hidden -ArgumentList '/c', $cleanup | Out-Null
}
'@
Set-Content -LiteralPath $uninstaller -Value $uninstallBody -Encoding ASCII

# Start Menu shortcut.
$programs = [Environment]::GetFolderPath('Programs')
$shortcutPath = Join-Path $programs 'MFTree.lnk'
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($shortcutPath)
$shortcut.TargetPath = $installedExe
$shortcut.WorkingDirectory = $installDir
$shortcut.IconLocation = "$installedIco,0"
$shortcut.Description = 'MFTree - fast NTFS storage analyser'
$shortcut.WindowStyle = 1
$shortcut.Save()

# Apps & Features entry (per-user, no admin needed).
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\MFTree'
if (Test-Path -LiteralPath $uninstallKey) { Remove-Item -LiteralPath $uninstallKey -Recurse -Force }
New-Item -Path $uninstallKey -Force | Out-Null
$sizeKb = [int][Math]::Ceiling(((Get-Item -LiteralPath $installedExe).Length + (Get-Item -LiteralPath $installedIco).Length + (Get-Item -LiteralPath $uninstaller).Length) / 1KB)
$uninstallCmd = 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "' + $uninstaller + '" -Quiet'
Set-ItemProperty -LiteralPath $uninstallKey -Name 'DisplayName' -Value 'MFTree'
Set-ItemProperty -LiteralPath $uninstallKey -Name 'DisplayVersion' -Value $version
Set-ItemProperty -LiteralPath $uninstallKey -Name 'Publisher' -Value 'MFTree'
Set-ItemProperty -LiteralPath $uninstallKey -Name 'DisplayIcon' -Value "$installedExe,0"
Set-ItemProperty -LiteralPath $uninstallKey -Name 'InstallLocation' -Value $installDir
Set-ItemProperty -LiteralPath $uninstallKey -Name 'UninstallString' -Value $uninstallCmd
Set-ItemProperty -LiteralPath $uninstallKey -Name 'QuietUninstallString' -Value $uninstallCmd
Set-ItemProperty -LiteralPath $uninstallKey -Name 'InstallDate' -Value (Get-Date -Format 'yyyyMMdd')
New-ItemProperty -LiteralPath $uninstallKey -Name 'NoModify' -PropertyType DWord -Value 1 -Force | Out-Null
New-ItemProperty -LiteralPath $uninstallKey -Name 'NoRepair' -PropertyType DWord -Value 1 -Force | Out-Null
New-ItemProperty -LiteralPath $uninstallKey -Name 'EstimatedSize' -PropertyType DWord -Value $sizeKb -Force | Out-Null

# Refresh the shell so the new Start Menu entry appears right away.
try {
    $code = '[DllImport("shell32.dll")] public static extern void SHChangeNotify(int eventId, int flags, IntPtr item1, IntPtr item2);'
    Add-Type -MemberDefinition $code -Name ShellNotify -Namespace MFTreeInstall -UsingNamespace System.Runtime.InteropServices -ErrorAction SilentlyContinue | Out-Null
    [MFTreeInstall.ShellNotify]::SHChangeNotify(0x08000000, 0x0000, [IntPtr]::Zero, [IntPtr]::Zero)
} catch { }

Write-Host "Installed MFTree $version"
Write-Host "  App:        $installedExe"
Write-Host "  Start Menu: $shortcutPath"
Write-Host "  Uninstall:  Settings > Apps > Installed apps > MFTree (or $uninstaller)"
if (-not $NoLaunch) {
    Start-Process -FilePath $installedExe -WorkingDirectory $installDir
}
