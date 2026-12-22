[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$ZipPath,
    [Parameter(Mandatory = $true)]
    [string]$OutExe,
    [string]$Version = "0.1.19"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$ResolvedZip = (Resolve-Path $ZipPath).ProviderPath
if (-not (Test-Path $ResolvedZip)) {
    throw "ZipPath not found: $ZipPath"
}

$StubSrcDir = (Resolve-Path (Join-Path $PSScriptRoot "setup-stub")).ProviderPath
$IcoPath = Join-Path $StubSrcDir "halfcut.ico"
$GenIcoScript = Join-Path $PSScriptRoot "gen-halfcut-ico.ps1"
if (-not (Test-Path $IcoPath)) {
    & $GenIcoScript -OutPaths @($IcoPath)
}

$VsWhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$VcVars = $null
if (Test-Path $VsWhere) {
    $InstallPath = (& $VsWhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath | Select-Object -First 1)
    if ($InstallPath) {
        $Candidate = Join-Path $InstallPath.Trim() "VC\Auxiliary\Build\vcvars64.bat"
        if (Test-Path $Candidate) { $VcVars = $Candidate }
    }
}
if (-not $VcVars) {
    foreach ($Fallback in @(
        "${env:ProgramFiles(x86)}\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
        "${env:ProgramFiles}\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat",
        "${env:ProgramFiles}\Microsoft Visual Studio\2022\Enterprise\VC\Auxiliary\Build\vcvars64.bat"
    )) {
        if (Test-Path $Fallback) { $VcVars = $Fallback; break }
    }
}
if (-not $VcVars) {
    throw "Could not locate vcvars64.bat (MSVC x64 Build Tools required)."
}

$BuildRoot = Join-Path $env:LOCALAPPDATA "halfcut-build-cache\setup-stub-build"
if (Test-Path $BuildRoot) {
    Remove-Item -Recurse -Force $BuildRoot
}
New-Item -ItemType Directory -Force -Path $BuildRoot | Out-Null

foreach ($F in @("setup_main.cpp", "resource.rc", "app.manifest", "halfcut.ico")) {
    Copy-Item -Force (Join-Path $StubSrcDir $F) (Join-Path $BuildRoot $F)
}

$VerHeader = Join-Path $BuildRoot "setup_version.h"
[System.IO.File]::WriteAllText($VerHeader, "#pragma once`r`n#define HALFCUT_SETUP_VERSION_W L`"$Version`"`r`n", [System.Text.Encoding]::ASCII)

$StubExe = Join-Path $BuildRoot "halfcut_setup_stub.exe"
$CmdFile = Join-Path $BuildRoot "compile_stub.cmd"

$CmdLines = @(
    "@echo off",
    "call `"$VcVars`" >nul",
    "if errorlevel 1 exit /b 1",
    "cd /d `"$BuildRoot`"",
    "rc.exe /nologo /fo resource.res resource.rc",
    "if errorlevel 1 exit /b 1",
    "cl.exe /nologo /std:c++20 /EHsc /utf-8 /O2 /MD /DUNICODE /D_UNICODE setup_main.cpp resource.res user32.lib shell32.lib comctl32.lib bcrypt.lib advapi32.lib /link /SUBSYSTEM:WINDOWS /MANIFEST:EMBED /MANIFESTINPUT:app.manifest /OUT:`"$StubExe`"",
    "if errorlevel 1 exit /b 1"
)
[System.IO.File]::WriteAllLines($CmdFile, $CmdLines, [System.Text.Encoding]::ASCII)

Write-Host "[Halfcut] Compiling single-file Windows installer stub (halfcut-setup-x86_64.exe)..."
Push-Location $BuildRoot
try {
    & cmd.exe /c "`"$CmdFile`""
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path $StubExe)) {
        throw "Failed to compile setup_main.cpp (exit code $LASTEXITCODE)."
    }
} finally {
    Pop-Location
}

$OutExeFull = [IO.Path]::GetFullPath($OutExe)
$OutParent = Split-Path -Parent $OutExeFull
if (-not (Test-Path $OutParent)) {
    New-Item -ItemType Directory -Force -Path $OutParent | Out-Null
}
if (Test-Path $OutExeFull) {
    Remove-Item -Force $OutExeFull
}

$ZipHashHex = (Get-FileHash -Algorithm SHA256 -Path $ResolvedZip).Hash.ToLowerInvariant()
$ZipHashBytes = New-Object byte[] 32
for ($i = 0; $i -lt 32; $i++) {
    $ZipHashBytes[$i] = [Convert]::ToByte($ZipHashHex.Substring($i * 2, 2), 16)
}

$StubLen = [uint64](Get-Item -LiteralPath $StubExe).Length
$ZipLen = [uint64](Get-Item -LiteralPath $ResolvedZip).Length

$OutStream = [System.IO.File]::Open($OutExeFull, [System.IO.FileMode]::Create, [System.IO.FileAccess]::Write, [System.IO.FileShare]::None)
try {
    $StubStream = [System.IO.File]::OpenRead($StubExe)
    try { $StubStream.CopyTo($OutStream) } finally { $StubStream.Dispose() }

    $ZipStream = [System.IO.File]::OpenRead($ResolvedZip)
    try { $ZipStream.CopyTo($OutStream) } finally { $ZipStream.Dispose() }

    $MagicBytes = [System.Text.Encoding]::ASCII.GetBytes("HCSETUP1")
    $OffsetBytes = [BitConverter]::GetBytes($StubLen)
    $SizeBytes = [BitConverter]::GetBytes($ZipLen)
    if (-not [BitConverter]::IsLittleEndian) {
        [Array]::Reverse($OffsetBytes)
        [Array]::Reverse($SizeBytes)
    }

    $OutStream.Write($MagicBytes, 0, 8)
    $OutStream.Write($OffsetBytes, 0, 8)
    $OutStream.Write($SizeBytes, 0, 8)
    $OutStream.Write($ZipHashBytes, 0, 32)
    $OutStream.Flush()
} finally {
    $OutStream.Dispose()
}

$VerifyOut = (& $OutExeFull --verify-payload 2>&1 | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or $VerifyOut -notlike "*HALFCUT_SETUP_VERIFY_OK*") {
    throw "halfcut-setup-x86_64.exe payload verification failed (exit=$LASTEXITCODE): $VerifyOut"
}
Write-Host "[Halfcut] Verified single-file Setup EXE: $VerifyOut"
