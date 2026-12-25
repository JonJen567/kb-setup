# Installs KB.Setup for the person signed in. Settings from before are kept. No administrator rights are needed.
# With -Update and a version, KB.Setup runs this itself to replace its files, and gets the old ones back if that goes wrong.
# The wizard (setup.iss) runs it with -Quiet: its answers come as parameters, and an error goes to -ErrorFile.
# The other parameters are for testing: other folders, no question, and nothing started or changed in Windows.
param(
    [string]$Target = (Join-Path $env:LOCALAPPDATA 'KB.Setup'),
    [string]$Startup = [Environment]::GetFolderPath('Startup'),
    [string]$Programs = [Environment]::GetFolderPath('Programs'),
    [ValidateSet('ask', 'yes', 'no')][string]$OpenRgb = 'ask',
    [string]$Update,
    [int]$Port = 7817,
    [string]$Away = '',          # pages to hide at first, such as "air,mouse"
    [switch]$NoStartup,
    [switch]$Desktop,
    [switch]$Quiet,
    [string]$ErrorFile = '',
    [switch]$FilesOnly
)
$ErrorActionPreference = 'Stop'
trap {
    if ($ErrorFile) { Set-Content $ErrorFile $_.Exception.Message -Encoding ASCII }
    Write-Host "`nInstallation stopped: $($_.Exception.Message)" -ForegroundColor Red; exit 1
}
$exe = Join-Path $Target 'KB.Setup.exe'
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\KB.Setup'
$files = @(Get-ChildItem $PSScriptRoot -Recurse -File | ForEach-Object { $_.FullName.Substring($PSScriptRoot.Length + 1) })

# Only what runs from this folder: the program may also be installed somewhere else.
# By the path Windows has for each process: a 32-bit PowerShell cannot read it from Get-Process for a 64-bit program.
function Get-Running { @(Get-CimInstance Win32_Process -Filter "Name='KB.Setup.exe'" | Where-Object { $_.ExecutablePath -eq $exe } | ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue }) }
function Wait-Gone([int]$Quarters) { foreach ($round in 1..$Quarters) { if (-not (Get-Running)) { return $true }; Start-Sleep -Milliseconds 250 }; $false }
function Stop-App {
    if (-not (Get-Running)) { return }
    Get-Running | Where-Object { $_.MainWindowHandle -ne 0 } | ForEach-Object { [void]$_.CloseMainWindow() }
    try { Invoke-RestMethod "http://127.0.0.1:$Port/api/quit" -Method Post -ContentType 'application/json' -Body '{}' -Headers @{ Origin = "http://127.0.0.1:$Port" } -TimeoutSec 5 | Out-Null } catch { }
    if (Wait-Gone 40) { return }
    Get-Running | Stop-Process -Force -ErrorAction SilentlyContinue
    if (-not (Wait-Gone 20)) { throw 'KB.Setup is still running. Close it and try again.' }
}
# Each file is written beside the old one and then takes its place, so that a power cut never leaves half a program.
function Copy-App {
    foreach ($file in $files) {
        New-Item -ItemType Directory -Force (Split-Path "$Target\$file") | Out-Null
        Copy-Item "$PSScriptRoot\$file" "$Target\$file.new" -Force
        Move-Item -LiteralPath "$Target\$file.new" "$Target\$file" -Force
    }
}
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
    $ready = $false   # every old file has a copy
    $open = $false    # its window was open
    try {
        $open = @(Get-Running | Where-Object { $_.MainWindowHandle -ne 0 }).Count -gt 0
        Set-Location $Target
        Start-Sleep 1   # the page gets its answer first
        Stop-App
        foreach ($file in $files) {
            if (-not (Test-Path "$Target\$file")) { continue }
            New-Item -ItemType Directory -Force (Split-Path "$old\$file") | Out-Null
            Copy-Item "$Target\$file" "$old\$file"
            $had += $file
        }
        $ready = $true
        Copy-App
        (Start-Process $exe '--background' -PassThru).WaitForExit()   # -Wait would wait for the service too
        $state = Invoke-RestMethod "http://127.0.0.1:$Port/api/state" -TimeoutSec 5
        if ($state.update.version -ne $Update) { throw "Version $($state.update.version) started instead of $Update." }
        Set-About
        Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
    } catch {
        $why = $_.Exception.Message
        try { Stop-App } catch { }
        foreach ($file in $files) { Remove-Item -LiteralPath "$Target\$file.new" -ErrorAction SilentlyContinue }   # half a copy
        if ($ready) {   # before that nothing was replaced, and what is there is all there is
            foreach ($file in $files) { if ($had -notcontains $file) { Remove-Item "$Target\$file" -ErrorAction SilentlyContinue } }
            foreach ($file in $had) { Copy-Item "$old\$file" "$Target\$file" -Force -ErrorAction SilentlyContinue }
        }
        try { Set-Content "$work\error.txt" $why -Encoding UTF8 } catch { }   # a full disk must not keep it from starting again
        Start-Process $exe '--background'
    }
    if ($open) { Start-Process $exe }
    return
}

if (-not [Environment]::Is64BitOperatingSystem) { throw 'This needs 64-bit Windows.' }
$known = @("$Target\openrgb", "$env:ProgramFiles\OpenRGB", "${env:ProgramFiles(x86)}\OpenRGB") | Where-Object { Test-Path "$_\OpenRGB.exe" }
if (-not (Test-Path "$PSScriptRoot\openrgb.sha256") -or $known) { $OpenRgb = 'no' }   # this version cannot fetch it, or it is here already
if ($OpenRgb -eq 'ask') {
    Write-Host 'KB.Setup drives many lights by itself. For Corsair, ASUS, MSI, Gigabyte, SteelSeries and other'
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
if ($NoStartup) { Remove-Item "$Startup\KB.Setup.lnk" -ErrorAction SilentlyContinue } else { New-Link "$Startup\KB.Setup.lnk" '--background' }
if ($Desktop) { New-Link "$([Environment]::GetFolderPath('Desktop'))\KB.Setup.lnk" '' }

# The pages that were not chosen stay hidden. Only for a new copy: one that is there keeps its own choice.
$pages = @($Away -split ',' | ForEach-Object { $_.Trim() } | Where-Object { $_ -in 'lights', 'air', 'sound', 'games', 'mouse', 'storage' })
if ($pages -and -not (Test-Path "$Target\config.json")) {
    [IO.File]::WriteAllText("$Target\config.json", (@{ view = @{ away = $pages } } | ConvertTo-Json -Depth 4 -Compress))
}

if ($OpenRgb -eq 'yes') { Write-Host 'Getting OpenRGB...'; (Start-Process $exe '--get-openrgb' -PassThru).WaitForExit() }
if ($FilesOnly) { Write-Host "Files are in $Target"; return }
if ($Quiet) { return }   # the wizard offers to open it

Write-Host 'Starting...'
Start-Process $exe
Write-Host "`nDone. KB.Setup starts by itself with Windows. Remove it under Settings > Apps." -ForegroundColor Green
