# Makes release\KB.Setup.zip, which people install from, and release\update.json, which tells installed copies about it.
#   release.ps1                                          the version as it is
#   release.ps1 -Version 1.1.0 -Notes "What is new"      a new version
# Put both files on a GitHub release. The key signs them, see signing.ps1. It must never be published.
param([string]$Version, [string]$Notes = '', [string]$Key = (Join-Path (Split-Path $PSScriptRoot) 'update-key.private'), [string[]]$Secrets = @(),
      [string]$Inno = "${env:ProgramFiles(x86)}\Inno Setup 7\ISCC.exe")   # Inno Setup makes the wizard. Without it, only the zip
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
. "$PSScriptRoot\signing.ps1"
$out = Join-Path $root 'release'
$stage = Join-Path $out 'KB.Setup'
$app = Join-Path $stage 'app'

$about = [IO.File]::ReadAllText("$root\Cargo.toml")
$now = [regex]::Match($about, '(?m)^version = "(.+?)"').Groups[1].Value
if ($Version -and $Version -ne $now) {
    if ($Version -notmatch '^\d+\.\d+\.\d+$' -or [Version]$Version -le [Version]$now) { throw "The version must look like 1.1.0 and be higher than $now" }
    [IO.File]::WriteAllText("$root\Cargo.toml", ([regex]'(?m)^version = ".+?"').Replace($about, "version = `"$Version`"", 1))
} else { $Version = $now }
$signer = Get-UpdateKey $Key "$root\update-key.public"

Push-Location $root
try {
    $ErrorActionPreference = 'Continue'   # cargo says what it does where errors go
    & cargo build --release --quiet
    if ($LASTEXITCODE) { throw 'KB.Setup could not be built' }
    $target = (& cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
} finally { $ErrorActionPreference = 'Stop'; Pop-Location }

if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
New-Item -ItemType Directory -Force $app | Out-Null
Copy-Item "$root\install\Install.cmd" $stage
Copy-Item "$root\install\setup.ps1", "$root\install\uninstall.ps1", "$root\LICENSE", "$root\THIRD-PARTY.txt" $app
Copy-Item "$target\release\KB_Setup.exe" "$app\KB.Setup.exe"
Copy-Item "$root\chrome-extension" $app -Recurse
if ((Get-Item "$root\openrgb.sha256").Length) { Copy-Item "$root\openrgb.sha256" $app }   # setup.ps1 then offers OpenRGB

# Stops if anything personal is in there, such as the folder it was built in.
Test-Private $stage (@($env:USERNAME, $env:COMPUTERNAME, [IO.File]::ReadAllText($Key)) + $Secrets)

$zip = Join-Path $out 'KB.Setup.zip'
if (Test-Path $zip) { Remove-Item $zip }
& "$env:SystemRoot\System32\tar.exe" -a -c -f $zip -C $out 'KB.Setup'
if ($LASTEXITCODE) { throw 'The zip could not be made' }
[IO.File]::WriteAllText("$out\update.json", (Get-SignedUpdate $signer $Version $Notes $zip))
$wizard = Join-Path $out 'KB.Setup-Setup.exe'
if (Test-Path $wizard) { Remove-Item $wizard }
if (Test-Path $Inno) {
    & $Inno /Qp "/DVersion=$Version" "/DStage=$app" "$root\install\setup.iss" | Out-Null
    if ($LASTEXITCODE) { throw 'The wizard could not be made' }
} else { "Inno Setup is not at $Inno, so there is no KB.Setup-Setup.exe this time." }
Remove-Item $stage -Recurse -Force
"Version $Version, $([Math]::Round((Get-Item $zip).Length / 1MB, 1)) MB: $zip and update.json"
if (-not "$(Get-Content "$root\update-url.txt" -Raw)".Trim()) { 'update-url.txt is empty, so this copy cannot update itself.' }
