# Removes KB.Setup and its settings. Anything else that lies in its folder stays.
param([string]$Target = $PSScriptRoot, [string]$Startup = [Environment]::GetFolderPath('Startup'), [string]$Programs = [Environment]::GetFolderPath('Programs'), [int]$Port = 7817, [switch]$FilesOnly)
$ErrorActionPreference = 'Stop'
trap { Write-Host "`nNot removed: $($_.Exception.Message)" -ForegroundColor Red; if (-not $FilesOnly) { Read-Host 'Press Enter to close' | Out-Null }; exit 1 }
$exe = Join-Path $Target 'KB.Setup.exe'
if (-not ((Test-Path "$Target\files.txt") -and (Test-Path $exe))) { throw "$Target is not a KB.Setup folder" }

function Get-Running { @(Get-Process 'KB.Setup', 'OpenRGB' -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe -or $_.Path -eq "$Target\openrgb\OpenRGB.exe" }) }
if (-not $FilesOnly) {
    if ((Read-Host 'Remove KB.Setup and its settings? (Y/N)') -notmatch '^\s*[yj]') { return }
    Get-Running | Where-Object { $_.MainWindowHandle -ne 0 } | ForEach-Object { [void]$_.CloseMainWindow() }
    try { Invoke-RestMethod "http://127.0.0.1:$Port/api/quit" -Method Post -ContentType 'application/json' -Body '{}' -Headers @{ Origin = "http://127.0.0.1:$Port" } -TimeoutSec 3 | Out-Null } catch { }   # gives the devices their own lighting back
    foreach ($round in 1..40) { if (-not (Get-Running)) { break }; Start-Sleep -Milliseconds 250 }
    Get-Running | Stop-Process -Force
    Start-Sleep 1
    # The shortcut on the desktop, when it is ours.
    $desk = "$([Environment]::GetFolderPath('Desktop'))\KB.Setup.lnk"
    if ((Test-Path $desk) -and (New-Object -ComObject WScript.Shell).CreateShortcut($desk).TargetPath -like "$Target\*") { Remove-Item $desk }
    Remove-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\KB.Setup' -ErrorAction SilentlyContinue
}
foreach ($link in "$Startup\KB.Setup.lnk", "$Programs\KB.Setup.lnk") { if (Test-Path $link) { Remove-Item $link } }
Set-Location $env:TEMP
foreach ($file in [IO.File]::ReadAllLines("$Target\files.txt") + 'config.json', 'config.json.tmp', 'config.json.bak', 'config.damaged.json', 'room-lights.log', 'room-lights.old.log') { Remove-Item -LiteralPath "$Target\$file" -Force -ErrorAction SilentlyContinue }
foreach ($folder in 'window', 'update', 'openrgb', 'devices') { Remove-Item -LiteralPath "$Target\$folder" -Recurse -Force -ErrorAction SilentlyContinue }
# Folders that are empty now, the innermost first.
foreach ($folder in @(Get-ChildItem $Target -Recurse -Directory | Sort-Object { $_.FullName.Length } -Descending | ForEach-Object FullName) + $Target) { if (-not (Get-ChildItem -LiteralPath $folder -Force)) { Remove-Item -LiteralPath $folder } }
if (-not $FilesOnly) { Write-Host 'KB.Setup is removed.'; Start-Sleep 3 }
