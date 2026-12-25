[CmdletBinding()]
param(
    [string]$Target = "x86_64-pc-windows-msvc",
    [string]$OutDir = "dist",
    [string]$ModelDir = "models",
    [switch]$IncludeBf16Model,
    [switch]$SkipSetupExe,
    [switch]$SkipBuild,
    [switch]$SkipX86
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Get-HalfcutArchSuffix([string]$TargetTriple) {
    switch ($TargetTriple) {
        "x86_64-pc-windows-msvc"  { return "x86_64" }
        "aarch64-pc-windows-msvc" { return "arm64" }
        "i686-pc-windows-msvc"    { return "x86" }
        default {
            if ($TargetTriple -match '^([^-]+)') {
                return $Matches[1]
            }
            return $TargetTriple
        }
    }
}

$ArchSuffix = Get-HalfcutArchSuffix $Target
$PackageName = "halfcut-windows-$ArchSuffix"
$ZipName = "$PackageName.zip"
$SetupExeName = "halfcut-setup-$ArchSuffix.exe"
$X86Target = "i686-pc-windows-msvc"
$BuildX86 = (-not $SkipX86) -and ($Target -eq "x86_64-pc-windows-msvc")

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

        if ($BuildX86) {
            $InstalledTargets = @()
            try {
                $RustupOut = & rustup target list --installed 2>$null
                if ($LASTEXITCODE -eq 0 -and $RustupOut) {
                    $InstalledTargets = @($RustupOut | ForEach-Object { ([string]$_).Trim() })
                }
            } catch {}
            if ($InstalledTargets -contains $X86Target) {
                Write-Host "[Halfcut] Building 32-bit WOW64 TSF binaries ($X86Target)..."
                & cargo build --release --target $X86Target -p halfcut-win-tsf -p halfcut-win-tsf-loader
                if ($LASTEXITCODE -ne 0) {
                    throw "cargo build ($X86Target) failed with exit code $LASTEXITCODE"
                }
            } else {
                Write-Warning "[Halfcut] Rust target '$X86Target' is not installed; skipping 32-bit WOW64 TSF build (pass -SkipX86 to suppress)."
            }
        }
    }

    $CargoTargetRoot = if ((Test-Path Env:CARGO_TARGET_DIR) -and -not [string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) {
        [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR)
    } else {
        Join-Path $RepoRoot "target"
    }
    $TargetRelease = Join-Path $CargoTargetRoot "$Target\release"
    if (-not (Test-Path (Join-Path $TargetRelease "halfcut_win_tsf.dll"))) {
        $FallbackRelease = Join-Path $CargoTargetRoot "release"
        if (Test-Path (Join-Path $FallbackRelease "halfcut_win_tsf.dll")) {
            $TargetRelease = $FallbackRelease
        } else {
            throw "Built binaries not found under $CargoTargetRoot\$Target\release or $CargoTargetRoot\release."
        }
    }

    $CargoToml = Get-Content -Raw (Join-Path $RepoRoot "Cargo.toml")
    $Version = "0.1.20"
    if ($CargoToml -match 'version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    }

    $GenIcoScript = Join-Path $PSScriptRoot "gen-halfcut-ico.ps1"
    $SharedIco = Join-Path $PSScriptRoot "halfcut.ico"
    & $GenIcoScript -OutPaths @(
        $SharedIco,
        (Join-Path $PSScriptRoot "winui3-settings\halfcut.ico"),
        (Join-Path $PSScriptRoot "winui3-ui-host\halfcut.ico"),
        (Join-Path $PSScriptRoot "setup-stub\halfcut.ico")
    )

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
    $StageDir = [IO.Path]::GetFullPath((Join-Path $OutRoot $PackageName))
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

    $HasX86Tsf = $false
    if ($BuildX86) {
        $X86Release = Join-Path $CargoTargetRoot "$X86Target\release"
        $X86LoaderSrc = Join-Path $X86Release "halfcut_tsf_loader.dll"
        $X86TsfSrc = Join-Path $X86Release "halfcut_win_tsf.dll"
        if ((Test-Path -LiteralPath $X86LoaderSrc) -and (Test-Path -LiteralPath $X86TsfSrc)) {
            $StageBinX86 = Join-Path $StageBin "x86"
            New-Item -ItemType Directory -Force -Path $StageBinX86 | Out-Null
            Copy-Item -Force $X86LoaderSrc (Join-Path $StageBinX86 "halfcut_tsf_loader.dll")
            Copy-Item -Force $X86TsfSrc (Join-Path $StageBinX86 "halfcut_win_tsf.dll")
            $HasX86Tsf = $true
            Write-Host "[Halfcut] Staged 32-bit WOW64 TSF binaries under bin\x86\."
        }
    }

    $ModelRoot = if ([IO.Path]::IsPathRooted($ModelDir)) {
        [IO.Path]::GetFullPath($ModelDir)
    } else {
        Join-Path $RepoRoot $ModelDir
    }
    if (Test-Path $ModelRoot) {
        $AllModelFiles = @(Get-ChildItem -Path $ModelRoot -File -ErrorAction SilentlyContinue | Where-Object {
            $_.Extension -in @(".hcpt", ".hcdict") -or $_.Name -eq "MOZC_DICT_LICENSE.txt"
        })
        $HasInt8Model = @($AllModelFiles | Where-Object { $_.Name -like "*_i8.hcpt" }).Count -gt 0
        $ModelAssets = @($AllModelFiles | Where-Object {
            if (-not $IncludeBf16Model -and $HasInt8Model -and $_.Name -like "*_bf16.hcpt") {
                return $false
            }
            return $true
        })
        foreach ($M in $ModelAssets) {
            Copy-Item -Force $M.FullName (Join-Path $StageModels $M.Name)
        }
        if ($ModelAssets.Count -eq 0) {
            Write-Warning "[Halfcut] No *.hcpt / *.hcdict files found in $ModelRoot (daemon will use micro fallback until a model is copied)."
        }
    }

    foreach ($ScriptName in @(
        "install.ps1",
        "update.ps1",
        "uninstall.ps1",
        "get-halfcut.ps1",
        "install.cmd",
        "update.cmd",
        "uninstall.cmd",
        "halfcut.ico"
    )) {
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
        name        = $PackageName
        version     = $Version
        git_commit  = $GitSha
        built_utc   = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
        target      = $Target
        arch        = $ArchSuffix
        has_x86_tsf = $HasX86Tsf
        files       = $FileHashes
    }
    $Manifest | ConvertTo-Json -Depth 5 | Set-Content -Encoding UTF8 (Join-Path $StageDirNorm "manifest.json")

    $OutRootNorm = (Resolve-Path $OutRoot).ProviderPath.TrimEnd('\', '/')
    $ZipPath = Join-Path $OutRootNorm $ZipName
    if (Test-Path $ZipPath) {
        Remove-Item -Force $ZipPath
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::CreateFromDirectory($StageDirNorm, $ZipPath)

    $DistBootstrap = Join-Path $OutRootNorm "get-halfcut.ps1"
    Copy-Item -Force (Join-Path $PSScriptRoot "get-halfcut.ps1") $DistBootstrap

    $ZipHash = (Get-FileHash -Algorithm SHA256 -Path $ZipPath).Hash.ToLowerInvariant()
    $BootstrapHash = (Get-FileHash -Algorithm SHA256 -Path $DistBootstrap).Hash.ToLowerInvariant()
    $SumLines = New-Object System.Collections.Generic.List[string]

    $SetupExePath = Join-Path $OutRootNorm $SetupExeName
    if (-not $SkipSetupExe) {
        $BuildSetupScript = Join-Path $PSScriptRoot "build-setup-exe.ps1"
        & $BuildSetupScript -ZipPath $ZipPath -OutExe $SetupExePath -Version $Version
        $SetupHash = (Get-FileHash -Algorithm SHA256 -Path $SetupExePath).Hash.ToLowerInvariant()
        $SumLines.Add("$SetupHash  $SetupExeName")
    }

    $SumLines.Add("$ZipHash  $ZipName")
    $SumLines.Add("$BootstrapHash  get-halfcut.ps1")

    $SumsPath = Join-Path $OutRootNorm "SHA256SUMS.txt"
    [System.IO.File]::WriteAllLines($SumsPath, $SumLines.ToArray(), [System.Text.Encoding]::ASCII)

    Write-Host "[Halfcut] Staged   : $StageDirNorm"
    Write-Host "[Halfcut] ZIP      : $ZipPath ($ZipHash)"
    if (-not $SkipSetupExe -and (Test-Path $SetupExePath)) {
        Write-Host "[Halfcut] SetupEXE : $SetupExePath"
    }
    Write-Host "[Halfcut] Sums     : $SumsPath"
} finally {
    Pop-Location
}
