[CmdletBinding()]
param(
    [string]$Target = "x86_64-pc-windows-msvc",
    [string]$OutDir = "dist",
    [string]$ModelDir = "models",
    [switch]$SkipBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

# Use .ProviderPath so UNC paths (e.g. \\wsl.localhost\...) never include the
# 'Microsoft.PowerShell.Core\FileSystem::' PSProvider prefix in .NET APIs or Substring().
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).ProviderPath
Push-Location $RepoRoot
try {
    if (-not $SkipBuild) {
        Write-Host "[Halfcut] Building Windows release binaries ($Target)..."
        & cargo build --release --target $Target -p halfcut-win-tsf -p halfcut-win-tsf-loader -p halfcutd -p halfcut-cli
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
    $Version = "0.1.18"
    if ($CargoToml -match 'version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    }

    if (-not $SkipBuild) {
        $WinUiBuildScript = Join-Path $PSScriptRoot "build-winui3-settings.ps1"
        & $WinUiBuildScript -OutDir $TargetRelease
        $WinUiHostBuildScript = Join-Path $PSScriptRoot "build-winui3-ui-host.ps1"
        & $WinUiHostBuildScript -OutDir $TargetRelease
    }

    $GitSha = "unknown"
    try {
        $GitOut = & git -c safe.directory=* rev-parse --short=8 HEAD 2>$null
        if ($LASTEXITCODE -eq 0 -and $GitOut) {
            $GitSha = ($GitOut | Select-Object -First 1).Trim()
        }
    } catch {}
    if ($GitSha -eq "unknown") {
        $GitHeadPath = Join-Path $RepoRoot ".git\HEAD"
        if (Test-Path $GitHeadPath) {
            $HeadRaw = (Get-Content -Raw $GitHeadPath).Trim()
            if ($HeadRaw -match '^ref:\s+(.+)$') {
                $RefPath = Join-Path (Join-Path $RepoRoot ".git") ($Matches[1].Replace('/', '\'))
                if (Test-Path $RefPath) {
                    $RefSha = (Get-Content -Raw $RefPath).Trim()
                    if ($RefSha.Length -ge 8) { $GitSha = $RefSha.Substring(0, 8) }
                }
            } elseif ($HeadRaw.Length -ge 8) {
                $GitSha = $HeadRaw.Substring(0, 8)
            }
        }
    }

    $OutRoot = if ([IO.Path]::IsPathRooted($OutDir)) {
        [IO.Path]::GetFullPath($OutDir)
    } else {
        [IO.Path]::GetFullPath((Join-Path $RepoRoot $OutDir))
    }
    $StageDir = [IO.Path]::GetFullPath((Join-Path $OutRoot "halfcut-windows-x86_64"))
    $StageBin = Join-Path $StageDir "bin"
    $StageModels = Join-Path $StageDir "models"

    if (Test-Path $StageDir) {
        Remove-Item -Recurse -Force $StageDir
    }
    New-Item -ItemType Directory -Force -Path $StageBin | Out-Null
    New-Item -ItemType Directory -Force -Path $StageModels | Out-Null

    foreach ($BinName in @(
        "halfcut_tsf_loader.dll",
        "halfcut_win_tsf.dll",
        "halfcutd.exe",
        "halfcut.exe",
        "halfcut_settings.exe",
        "halfcut_ui_host.exe",
        "Microsoft.WindowsAppRuntime.Bootstrap.dll",
        "resources.pri"
    )) {
        $Src = Join-Path $TargetRelease $BinName
        if (-not (Test-Path $Src)) {
            throw "Missing expected binary: $Src"
        }
        Copy-Item -Force $Src (Join-Path $StageBin $BinName)
    }

    $ModelRoot = if ([IO.Path]::IsPathRooted($ModelDir)) {
        [IO.Path]::GetFullPath($ModelDir)
    } else {
        Join-Path $RepoRoot $ModelDir
    }
    if (Test-Path $ModelRoot) {
        $ModelAssets = @(Get-ChildItem -Path $ModelRoot -File -ErrorAction SilentlyContinue | Where-Object {
            $_.Extension -in @(".hcpt", ".hcdict") -or $_.Name -eq "MOZC_DICT_LICENSE.txt"
        })
        foreach ($M in $ModelAssets) {
            Copy-Item -Force $M.FullName (Join-Path $StageModels $M.Name)
        }
        if ($ModelAssets.Count -eq 0) {
            Write-Warning "[Halfcut] No *.hcpt / *.hcdict files found in $ModelRoot (daemon will use micro fallback until a model is copied)."
        }
    }

    foreach ($ScriptName in @("install.ps1", "update.ps1", "uninstall.ps1", "install.cmd", "update.cmd", "uninstall.cmd")) {
        $Sp = Join-Path $PSScriptRoot $ScriptName
        if (Test-Path $Sp) {
            Copy-Item -Force $Sp (Join-Path $StageDir $ScriptName)
        }
    }

    $StageDirNorm = [IO.Path]::GetFullPath((Resolve-Path $StageDir).ProviderPath).TrimEnd('\', '/')
    $FileHashes = [ordered]@{}
    foreach ($F in Get-ChildItem -Path $StageDirNorm -Recurse -File | Sort-Object FullName) {
        $FullNorm = [IO.Path]::GetFullPath($F.FullName)
        $Prefix = $StageDirNorm + "\"
        $Rel = if ($FullNorm.StartsWith($Prefix, [StringComparison]::OrdinalIgnoreCase)) {
            $FullNorm.Substring($Prefix.Length).Replace('\', '/')
        } else {
            $F.Name
        }
        $FileHashes[$Rel] = (Get-FileHash -Algorithm SHA256 -Path $FullNorm).Hash.ToLowerInvariant()
    }

    $Manifest = [ordered]@{
        name       = "halfcut-windows-x86_64"
        version    = $Version
        git_commit = $GitSha
        built_utc  = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
        target     = $Target
        files      = $FileHashes
    }
    $Manifest | ConvertTo-Json -Depth 5 | Set-Content -Encoding UTF8 (Join-Path $StageDirNorm "manifest.json")

    $OutRootNorm = (Resolve-Path $OutRoot).ProviderPath.TrimEnd('\', '/')
    $ZipPath = Join-Path $OutRootNorm "halfcut-windows-x86_64.zip"
    if (Test-Path $ZipPath) {
        Remove-Item -Force $ZipPath
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::CreateFromDirectory($StageDirNorm, $ZipPath)

    $ZipHash = (Get-FileHash -Algorithm SHA256 -Path $ZipPath).Hash.ToLowerInvariant()
    $SumsPath = Join-Path $OutRootNorm "SHA256SUMS.txt"
    "$ZipHash  halfcut-windows-x86_64.zip" | Set-Content -Encoding ASCII $SumsPath

    Write-Host "[Halfcut] Staged  : $StageDirNorm"
    Write-Host "[Halfcut] Packaged: $ZipPath"
    Write-Host "[Halfcut] SHA256  : $ZipHash"
} finally {
    Pop-Location
}
