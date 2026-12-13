# Signs what KB.Setup may update itself with. Used by release.ps1.
# The private key is made once. Whoever has it can make updates that installed copies accept, so never share it. If it is
# lost, installed copies refuse every later update and have to be installed again by hand: keep a copy somewhere safe.
Add-Type -AssemblyName System.Core
function New-UpdateKey {
    $how = New-Object Security.Cryptography.CngKeyCreationParameters
    $how.ExportPolicy = [Security.Cryptography.CngExportPolicies]::AllowPlaintextExport
    [Security.Cryptography.CngKey]::Create([Security.Cryptography.CngAlgorithm]::ECDsaP256, [NullString]::Value, $how)
}
function Get-UpdateKey([string]$Private, [string]$Public) {
    $format = [Security.Cryptography.CngKeyBlobFormat]::EccPrivateBlob
    if (-not (Test-Path $Private)) {
        if (Test-Path $Public) { throw "The private key $Private is missing. Put your copy back: without it, installed copies refuse updates." }
        $new = New-UpdateKey
        [IO.File]::WriteAllText($Private, [Convert]::ToBase64String($new.Export($format)))
        [IO.File]::WriteAllBytes($Public, $new.Export([Security.Cryptography.CngKeyBlobFormat]::EccPublicBlob))
    }
    [Security.Cryptography.CngKey]::Import([Convert]::FromBase64String([IO.File]::ReadAllText($Private)), $format)
}
# The text of update.json.
function Get-SignedUpdate($Key, [string]$Version, [string]$Notes, [string]$Zip) {
    $signed = [ordered]@{ version = $Version; notes = $Notes; size = (Get-Item $Zip).Length; sha256 = (Get-FileHash $Zip -Algorithm SHA256).Hash.ToLower() } | ConvertTo-Json -Compress
    $signer = New-Object Security.Cryptography.ECDsaCng($Key)
    $signer.HashAlgorithm = [Security.Cryptography.CngAlgorithm]::Sha256
    [ordered]@{ signed = $signed; signature = [Convert]::ToBase64String($signer.SignData([Text.Encoding]::UTF8.GetBytes($signed))) } | ConvertTo-Json -Compress
}
# Stops when one of these words is in a file there. Looks for text in both of the ways programs store it.
function Test-Private([string]$Folder, [string[]]$Words) {
    $ascii = [Text.Encoding]::GetEncoding(28591)
    $problems = foreach ($file in Get-ChildItem $Folder -Recurse -File) {
        $bytes = [IO.File]::ReadAllBytes($file.FullName)
        $texts = $ascii.GetString($bytes), [Text.Encoding]::Unicode.GetString($bytes), [Text.Encoding]::Unicode.GetString($bytes, [Math]::Min(1, $bytes.Length), [Math]::Max(0, $bytes.Length - 1))
        foreach ($n in 0..($Words.Count - 1)) {
            $word = $Words[$n].Trim()
            if ($word -and ($texts | Where-Object { $_.IndexOf($word, [StringComparison]::OrdinalIgnoreCase) -ge 0 })) { "number $($n + 1) in $($file.Name)" }
        }
    }
    if ($problems) { throw "Not made, as something private is in it (1 your Windows name, 2 this PC's name, 3 the update key, then your own): $($problems -join '; '). Look in $Folder" }
}
