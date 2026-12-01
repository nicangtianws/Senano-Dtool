<#
M5 release packaging:
  - builds the release binary (LTO + strip);
  - copies it to dist/SenanoDtool-<Version>-win64.exe;
  - writes dist/SHA256SUMS.txt (and an optional zip).

Usage:
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/package.ps1
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/package.ps1 -Version 0.1.0 -Zip
#>
param(
    [string]$Version = '0.1.0',
    [switch]$Zip
)

$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    $running = Get-Process | Where-Object {
        $_.ProcessName -like 'senano-dtool*' -or $_.ProcessName -like 'senano-gpui*' -or $_.ProcessName -like 'SenanoDtool*'
    }
    if ($running) {
        $names = ($running | Select-Object -ExpandProperty ProcessName -Unique) -join ', '
        throw "close running instances before packaging: $names"
    }

    cargo build --release
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed with exit code $LASTEXITCODE"
    }

    $exe = Join-Path (Get-Location) 'target\release\senano-dtool.exe'
    if (-not (Test-Path $exe)) {
        throw "release binary not found: $exe"
    }

    $dist = Join-Path (Get-Location) 'dist'
    New-Item -ItemType Directory -Force $dist | Out-Null

    $name = "SenanoDtool-$Version-win64.exe"
    $target = Join-Path $dist $name
    Copy-Item $exe $target -Force

    $hash = (Get-FileHash $target -Algorithm SHA256).Hash
    "$hash  $name" | Set-Content (Join-Path $dist 'SHA256SUMS.txt') -Encoding ascii

    $item = Get-Item $target
    "artifact : {0}" -f $item.FullName
    "size     : {0:N1} MB" -f ($item.Length / 1MB)
    "sha256   : {0}" -f $hash

    if ($Zip) {
        $zipPath = Join-Path $dist "SenanoDtool-$Version-win64.zip"
        if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
        Compress-Archive -Path $target, (Join-Path $dist 'SHA256SUMS.txt') -DestinationPath $zipPath
        "zip      : {0}" -f $zipPath
    }
} finally {
    Pop-Location
}
