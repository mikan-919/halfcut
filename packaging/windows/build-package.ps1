[CmdletBinding()]
param(
    [string]$Target = "x86_64-pc-windows-msvc",
    [string]$OutDir = "dist",
    [string]$ModelDir = "models",
    [switch]$SkipBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
Push-Location $RepoRoot
try {
    if (-not $SkipBuild) {
        Write-Host "[Halfcut] Building Windows release binaries ($Target)..."
        & cargo build --release --target $Target -p halfcut-win-tsf -p halfcutd -p halfcut-cli
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed with exit code $LASTEXITCODE"
        }
    }

    $TargetRelease = Join-Path $RepoRoot "target\$Target\release"
    if (-not (Test-Path (Join-Path $TargetRelease "halfcut_win_tsf.dll"))) {
        $FallbackRelease = Join-Path $RepoRoot "target\release"
        if (Test-Path (Join-Path $FallbackRelease "halfcut_win_tsf.dll")) {
            $TargetRelease = $FallbackRelease
        } else {
            throw "Built binaries not found under target\$Target\release or target\release."
        }
    }

    $CargoToml = Get-Content -Raw (Join-Path $RepoRoot "Cargo.toml")
    $Version = "0.1.0"
    if ($CargoToml -match 'version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    }

    $GitSha = "unknown"
    try {
        $GitOut = & git rev-parse --short=8 HEAD 2>$null
        if ($LASTEXITCODE -eq 0 -and $GitOut) {
            $GitSha = ($GitOut | Select-Object -First 1).Trim()
        }
    } catch {}

    $OutRoot = Join-Path $RepoRoot $OutDir
    $StageDir = Join-Path $OutRoot "halfcut-windows-x86_64"
    $StageBin = Join-Path $StageDir "bin"
    $StageModels = Join-Path $StageDir "models"

    if (Test-Path $StageDir) {
        Remove-Item -Recurse -Force $StageDir
    }
    New-Item -ItemType Directory -Force -Path $StageBin | Out-Null
    New-Item -ItemType Directory -Force -Path $StageModels | Out-Null

    foreach ($BinName in @("halfcut_win_tsf.dll", "halfcutd.exe", "halfcut.exe")) {
        $Src = Join-Path $TargetRelease $BinName
        if (-not (Test-Path $Src)) {
            throw "Missing expected binary: $Src"
        }
        Copy-Item -Force $Src (Join-Path $StageBin $BinName)
    }

    $ModelRoot = Join-Path $RepoRoot $ModelDir
    if (Test-Path $ModelRoot) {
        $HcptFiles = @(Get-ChildItem -Path $ModelRoot -Filter "*.hcpt" -File -ErrorAction SilentlyContinue)
        foreach ($M in $HcptFiles) {
            Copy-Item -Force $M.FullName (Join-Path $StageModels $M.Name)
        }
        if ($HcptFiles.Count -eq 0) {
            Write-Warning "[Halfcut] No *.hcpt files found in $ModelRoot (daemon will use micro fallback until a model is copied)."
        }
    }

    foreach ($ScriptName in @("install.ps1", "update.ps1", "uninstall.ps1")) {
        Copy-Item -Force (Join-Path $PSScriptRoot $ScriptName) (Join-Path $StageDir $ScriptName)
    }

    $FileHashes = @{}
    foreach ($F in Get-ChildItem -Path $StageDir -Recurse -File) {
        $Rel = $F.FullName.Substring($StageDir.Length + 1).Replace('\', '/')
        $FileHashes[$Rel] = (Get-FileHash -Algorithm SHA256 -Path $F.FullName).Hash.ToLowerInvariant()
    }

    $Manifest = [ordered]@{
        name       = "halfcut-windows-x86_64"
        version    = $Version
        git_commit = $GitSha
        built_utc  = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
        target     = $Target
        files      = $FileHashes
    }
    $Manifest | ConvertTo-Json -Depth 5 | Set-Content -Encoding UTF8 (Join-Path $StageDir "manifest.json")

    $ZipPath = Join-Path $OutRoot "halfcut-windows-x86_64.zip"
    if (Test-Path $ZipPath) {
        Remove-Item -Force $ZipPath
    }
    Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath -Force

    $ZipHash = (Get-FileHash -Algorithm SHA256 -Path $ZipPath).Hash.ToLowerInvariant()
    $SumsPath = Join-Path $OutRoot "SHA256SUMS.txt"
    "$ZipHash  halfcut-windows-x86_64.zip" | Set-Content -Encoding ASCII $SumsPath

    Write-Host "[Halfcut] Packaged: $ZipPath"
    Write-Host "[Halfcut] SHA256  : $ZipHash"
} finally {
    Pop-Location
}
