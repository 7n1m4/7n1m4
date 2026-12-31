# SPDX-License-Identifier: MIT
# Stage only: no build, launch, installer, signing or publication.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string] $Binary,
    [string] $RuntimeDirectory
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Stage the Windows package on Windows with target-native runtime libraries.' }
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$binaryFile = Get-Item -LiteralPath $Binary
if ($binaryFile.PSIsContainer) { throw 'Binary must be an existing anima.exe file.' }

# Inspect the PE header without executing the supplied binary.
$stream = [IO.File]::OpenRead($binaryFile.FullName)
$reader = [IO.BinaryReader]::new($stream)
try {
    if ($stream.Length -lt 64 -or $reader.ReadUInt16() -ne 0x5a4d) { throw 'Input is not a Windows executable.' }
    $stream.Position = 0x3c
    $pe = $reader.ReadUInt32()
    if ($pe -gt $stream.Length - 6) { throw 'Invalid PE header offset.' }
    $stream.Position = $pe
    if ($reader.ReadUInt32() -ne 0x00004550 -or $reader.ReadUInt16() -ne 0x8664) {
        throw 'An MSVC x64 Windows executable is required.'
    }
} finally {
    $reader.Dispose()
}
$libraries = @()
if ($RuntimeDirectory) {
    $directory = Get-Item -LiteralPath $RuntimeDirectory
    if (-not $directory.PSIsContainer) { throw 'RuntimeDirectory must be a directory containing target-native DLLs.' }
    $libraries = @(Get-ChildItem -LiteralPath $directory.FullName -File -Filter '*.dll')
}

# No caller-selected output root, force overwrite or recursive cleanup. A new
# GUID directory makes repeat staging independent of previous packages.
$root = Join-Path $repo 'target/anima-packages'
[void][IO.Directory]::CreateDirectory($root)
$stage = Join-Path $root ('windows-x64-' + [Guid]::NewGuid().ToString('N'))
[void](New-Item -ItemType Directory -Path $stage)
$backgrounds = Join-Path $stage 'assets/backgrounds'
[void][IO.Directory]::CreateDirectory($backgrounds)
Copy-Item -LiteralPath $binaryFile.FullName -Destination (Join-Path $stage 'anima.exe')
foreach ($library in $libraries) {
    Copy-Item -LiteralPath $library.FullName -Destination (Join-Path $stage $library.Name)
}
foreach ($name in @('cute-streaming-room-with-pastel-decor.jpg', 'cozy-tea-corner-in-pastel-hues.jpg')) {
    Copy-Item -LiteralPath (Join-Path $repo ('crates/anima-runtime/assets/backgrounds/' + $name)) -Destination $backgrounds
}
python (Join-Path $repo 'scripts/anima_notices.py') stage --flat $stage
if ($LASTEXITCODE -ne 0) { throw 'Unable to stage the locked native preview notices.' }
Write-Output ('Staged (not installed): ' + $stage)
Write-Output 'Review target-native DLL requirements and redistribution rights before distribution.'
