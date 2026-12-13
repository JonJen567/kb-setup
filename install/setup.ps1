# Installs KB.Setup for the person signed in. Settings from before are kept. No administrator rights are needed.
# With -Update and a version, KB.Setup runs this itself to replace its files, and gets the old ones back if that goes wrong.
# The other parameters are for testing: other folders, no question, and nothing started or changed in Windows.
param(
    [string]$Target = (Join-Path $env:LOCALAPPDATA 'KB.Setup'),
    [string]$Startup = [Environment]::GetFolderPath('Startup'),
    [string]$Programs = [Environment]::GetFolderPath('Programs'),
    [ValidateSet('ask', 'yes', 'no')][string]$OpenRgb = 'ask',
    [string]$Update,
    [int]$Port = 7817,
    [switch]$FilesOnly
)
$ErrorActionPreference = 'Stop'
trap { Write-Host "`nInstallation stopped: $($_.Exception.Message)" -ForegroundColor Red; exit 1 }
$exe = Join-Path $Target 'KB.Setup.exe'
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\KB.Setup'
$files = @(Get-ChildItem $PSScriptRoot -Recurse -File | ForEach-Object { $_.FullName.Substring($PSScriptRoot.Length + 1) })

# Only what runs from this folder: the program may also be installed somewhere else.
function Get-Running { @(Get-Process 'KB.Setup' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }) }
function Wait-Gone([int]$Quarters) { foreach ($round in 1..$Quarters) { if (-not (Get-Running)) { return $true }; Start-Sleep -Milliseconds 250 }; $false }
function Stop-App {
    if (-not (Get-Running)) { return }
    Get-Running | Where-Object { $_.MainWindowHandle -ne 0 } | ForEach-Object { [void]$_.CloseMainWindow() }
    try { Invoke-RestMethod "http://127.0.0.1:$Port/api/quit" -Method Post -ContentType 'application/json' -Body '{}' -Headers @{ Origin = "http://127.0.0.1:$Port" } -TimeoutSec 5 | Out-Null } catch { }
    if (Wait-Gone 40) { return }
    Get-Running | Stop-Process -Force -ErrorAction SilentlyContinue
    if (-not (Wait-Gone 20)) { throw 'KB.Setup is still running. Close it and try again.' }
}
function Copy-App { foreach ($file in $files) { New-Item -ItemType Directory -Force (Split-Path "$Target\$file") | Out-Null; Copy-Item "$PSScriptRoot\$file" "$Target\$file" -Force } }
function Set-About {
    [IO.File]::WriteAllLines("$Target\files.txt", [string[]]($files + 'files.txt'))   # what uninstall.ps1 takes away
    if ($FilesOnly) { return }
    New-Item $entry -Force | Out-Null
    $about = @{ DisplayName = 'KB.Setup'; DisplayVersion = (Get-Item $exe).VersionInfo.ProductVersion; Publisher = 'KB.Setup'; DisplayIcon = $exe; InstallLocation = $Target
        UninstallString = "`"$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe`" -NoProfile -ExecutionPolicy Bypass -File `"$Target\uninstall.ps1`"" }
    foreach ($name in $about.Keys) { Set-ItemProperty $entry $name $about[$name] }
    foreach ($name in 'NoModify', 'NoRepair') { Set-ItemProperty $entry $name 1 -Type DWord }
}

if ($Update) {
    $work = Join-Path $Target 'update'
    $old = Join-Path $work 'old'
    $had = @()
    $open = @(Get-Running | Where-Object { $_.MainWindowHandle -ne 0 }).Count -gt 0
    try {
        Set-Location $Target
        Start-Sleep 1   # the page gets its answer first
        Stop-App
        foreach ($file in $files) {
            if (-not (Test-Path "$Target\$file")) { continue }
            New-Item -ItemType Directory -Force (Split-Path "$old\$file") | Out-Null
            Copy-Item "$Target\$file" "$old\$file"
            $had += $file
        }
        Copy-App
        (Start-Process $exe '--background' -PassThru).WaitForExit()   # -Wait would wait for the service too
        $state = Invoke-RestMethod "http://127.0.0.1:$Port/api/state" -TimeoutSec 5
        if ($state.update.version -ne $Update) { throw "Version $($state.update.version) started instead of $Update." }
        Set-About
        Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
    } catch {
        $why = $_.Exception.Message
        try { Stop-App } catch { }
        foreach ($file in $files) { if ($had -notcontains $file) { Remove-Item "$Target\$file" -ErrorAction SilentlyContinue } }
        foreach ($file in $had) { Copy-Item "$old\$file" "$Target\$file" -Force -ErrorAction SilentlyContinue }
        Set-Content "$work\error.txt" $why -Encoding UTF8
        Start-Process $exe '--background'
    }
    if ($open) { Start-Process $exe }
    return
}

if (-not [Environment]::Is64BitOperatingSystem) { throw 'This needs 64-bit Windows.' }
$known = @("$Target\openrgb", "$env:ProgramFiles\OpenRGB", "${env:ProgramFiles(x86)}\OpenRGB") | Where-Object { Test-Path "$_\OpenRGB.exe" }
if (-not (Test-Path "$PSScriptRoot\openrgb.sha256") -or $known) { $OpenRgb = 'no' }   # this version cannot fetch it, or it is here already
if ($OpenRgb -eq 'ask') {
    Write-Host 'KB.Setup drives many lights by itself. For Corsair, ASUS, MSI, Gigabyte, SteelSeries, HyperX and other'
    Write-Host 'brands it uses OpenRGB, a free program from openrgb.org (a 21 MB download). You can also get it later, on the Setup page.'
    $OpenRgb = if ((Read-Host 'Get OpenRGB too? (Y/N)') -match '^\s*[yj]') { 'yes' } else { 'no' }
}

if (-not $FilesOnly) { Stop-App }   # an older copy must let go of its files first
Write-Host 'Copying files...'
New-Item -ItemType Directory -Force $Target | Out-Null
Copy-App
foreach ($file in $files) { Unblock-File "$Target\$file" }   # Windows marks files from the internet, and would ask about each program
Set-About

$shell = New-Object -ComObject WScript.Shell
function New-Link([string]$File, [string]$Arguments) {
    $link = $shell.CreateShortcut($File)
    $link.TargetPath = $exe; $link.Arguments = $Arguments; $link.WorkingDirectory = $Target; $link.Description = 'KB.Setup'
    $link.Save()
}
New-Link "$Programs\KB.Setup.lnk" ''
New-Link "$Startup\KB.Setup.lnk" '--background'

if ($OpenRgb -eq 'yes') { Write-Host 'Getting OpenRGB...'; (Start-Process $exe '--get-openrgb' -PassThru).WaitForExit() }
if ($FilesOnly) { Write-Host "Files are in $Target"; return }

Write-Host 'Starting...'
Start-Process $exe
Write-Host "`nDone. KB.Setup starts by itself with Windows. Remove it under Settings > Apps." -ForegroundColor Green
