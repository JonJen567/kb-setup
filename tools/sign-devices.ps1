# Signs the list of shared device files, so that installed copies download only files the maker of KB.Setup has looked at.
# Put a checked file in devices\ (named vid-pid.json, as KB.Setup names them), run this, then commit and push both.
param([string]$Key = (Join-Path (Split-Path $PSScriptRoot) 'update-key.private'))
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\signing.ps1"
$root = Split-Path $PSScriptRoot
$folder = Join-Path $root 'devices'
$signer = New-Object Security.Cryptography.ECDsaCng((Get-UpdateKey $Key "$root\update-key.public"))
$signer.HashAlgorithm = [Security.Cryptography.CngAlgorithm]::Sha256
$devices = @(foreach ($f in Get-ChildItem $folder -Filter '*.json' | Where-Object Name -ne 'list.json' | Sort-Object Name) {
    $d = Get-Content $f.FullName -Raw | ConvertFrom-Json
    if ($d.format -ne 1 -or -not $d.name -or -not $d.vid -or -not $d.pid) { throw "$($f.Name) is not a device file" }
    [ordered]@{ vid = "$($d.vid)".ToLower(); pid = "$($d.pid)".ToLower(); name = $d.name; file = $f.Name; sha256 = (Get-FileHash $f.FullName -Algorithm SHA256).Hash.ToLower() }
})
$signed = [ordered]@{ devices = $devices } | ConvertTo-Json -Compress -Depth 4
$list = [ordered]@{ signed = $signed; signature = [Convert]::ToBase64String($signer.SignData([Text.Encoding]::UTF8.GetBytes($signed))) } | ConvertTo-Json -Compress
[IO.File]::WriteAllText((Join-Path $folder 'list.json'), $list)
"Signed $($devices.Count) device files into devices\list.json"
