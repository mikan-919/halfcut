[CmdletBinding()]
param(
    [string]$InstallRoot = "$env:ProgramFiles\halfcut",
    [switch]$ModelOnly,
    [string]$ModelPath = "",
    [string]$FromDir = "",
    [switch]$FromGitHub,
    [string]$Repo = "mikan-919/halfcut",
    [string]$Tag = "latest",
    [switch]$CheckOnly,
    [switch]$ReopenSettings,
    [switch]$Silent,
    [switch]$SelfElevate
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Test-IsAdmin {
    $Identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $Principal = New-Object Security.Principal.WindowsPrincipal($Identity)
    return $Principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-InstalledHalfcutVersion([string]$Root) {
    $ManifestPath = Join-Path $Root "manifest.json"
    if (Test-Path -LiteralPath $ManifestPath) {
        try {
            $M = Get-Content -Raw -LiteralPath $ManifestPath | ConvertFrom-Json
            if ($M.version) { return ([string]$M.version).TrimStart('v', 'V') }
        } catch {}
    }
    $SlotPath = Join-Path $Root "current_slot.txt"
    if (Test-Path -LiteralPath $SlotPath) {
        try {
            $RawSlot = (Get-Content -Raw -LiteralPath $SlotPath).Trim()
            if ($RawSlot -match '^([0-9]+\.[0-9]+\.[0-9]+)') {
                return $Matches[1]
            }
        } catch {}
    }
    return "0.0.0"
}

function Compare-SemVer([string]$Left, [string]$Right) {
    $NormL = $Left.Trim().TrimStart('v', 'V').Split('-')[0]
    $NormR = $Right.Trim().TrimStart('v', 'V').Split('-')[0]
    $PartsL = @($NormL.Split('.') | ForEach-Object { $n = 0; [void][int]::TryParse($_, [ref]$n); $n })
    $PartsR = @($NormR.Split('.') | ForEach-Object { $n = 0; [void][int]::TryParse($_, [ref]$n); $n })
    for ($i = 0; $i -lt 3; $i++) {
        $vl = if ($i -lt $PartsL.Count) { $PartsL[$i] } else { 0 }
        $vr = if ($i -lt $PartsR.Count) { $PartsR[$i] } else { 0 }
        if ($vl -lt $vr) { return -1 }
        if ($vl -gt $vr) { return 1 }
    }
    return 0
}

# Mode 1: Zero-downtime live .hcpt model hot-reload (no app restarts, no TSF DLL lock issues!)
if ($ModelOnly) {
    if ([string]::IsNullOrWhiteSpace($ModelPath) -or -not (Test-Path $ModelPath)) {
        throw "-ModelOnly requires an existing .hcpt file via -ModelPath <path.hcpt>."
    }
    $ResolvedModel = (Resolve-Path $ModelPath).ProviderPath
    $ModelFileName = Split-Path -Leaf $ResolvedModel

    $DestModelsDir = Join-Path $InstallRoot "models"
    $TargetModelPath = Join-Path $DestModelsDir $ModelFileName
    $CopiedToInstallRoot = $false
    if (Test-Path -LiteralPath $InstallRoot) {
        try {
            New-Item -ItemType Directory -Force -Path $DestModelsDir | Out-Null
            Copy-Item -Force $ResolvedModel $TargetModelPath
            $CopiedToInstallRoot = $true
        } catch {}
    }
    if (-not $CopiedToInstallRoot) {
        $UserModelsDir = Join-Path $env:LOCALAPPDATA "halfcut\models"
        New-Item -ItemType Directory -Force -Path $UserModelsDir | Out-Null
        $TargetModelPath = Join-Path $UserModelsDir $ModelFileName
        Copy-Item -Force $ResolvedModel $TargetModelPath
    }

    $CliExe = Join-Path $InstallRoot "bin\halfcut.exe"
    if (-not (Test-Path $CliExe)) {
        $CliExe = "halfcut.exe"
    }
    Write-Host "[Halfcut] Hot-reloading model '$TargetModelPath' in live halfcutd (preserving user ZBT delta)..."
    & $CliExe reload-model --model $TargetModelPath
    if ($LASTEXITCODE -ne 0) {
        throw "halfcut reload-model failed with exit code $LASTEXITCODE"
    }
    Write-Host "[Halfcut] Live model hot-reload completed with zero downtime."
    exit 0
}

# Mode 2: Local directory / developer build update
# Delegates directly to install.ps1, which automatically uses the Zero-UAC fast-path when
# halfcut_tsf_loader.dll is registered and $InstallRoot has user Modify ACL!
if (-not [string]::IsNullOrWhiteSpace($FromDir)) {
    $ResolvedSource = (Resolve-Path $FromDir).ProviderPath
    $InstallerScript = Join-Path $ResolvedSource "install.ps1"
    if (-not (Test-Path $InstallerScript)) {
        $InstallerScript = Join-Path ((Resolve-Path $PSScriptRoot).ProviderPath) "install.ps1"
    }
    Write-Host "[Halfcut] Running lock-free side-by-side update from '$ResolvedSource'..."
    $ForwardArgs = @{
        InstallRoot = $InstallRoot
        SourceDir   = $ResolvedSource
    }
    if (-not (Test-IsAdmin) -and $SelfElevate) { $ForwardArgs["SelfElevate"] = $true }
    if ($ReopenSettings) { $ForwardArgs["ReopenSettings"] = $true }
    if ($Silent) { $ForwardArgs["Silent"] = $true }
    & $InstallerScript @ForwardArgs
    exit $LASTEXITCODE
}

# Mode 3: Online check / update from GitHub Releases
# Downloads & verifies SHA-256 as the normal non-elevated user first, then invokes install.ps1
# so updates run with ZERO UAC whenever $InstallRoot already has the user Modify ACL!
if (-not $FromGitHub -and -not $CheckOnly) {
    throw "Specify -FromGitHub, -CheckOnly, -FromDir <dir>, or -ModelOnly -ModelPath <file.hcpt>."
}

[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$ApiUrl = if ($Tag -eq "latest") {
    "https://api.github.com/repos/$Repo/releases/latest"
} else {
    "https://api.github.com/repos/$Repo/releases/tags/$Tag"
}

$CurrentVer = Get-InstalledHalfcutVersion -Root $InstallRoot
Write-Host "[Halfcut] Checking GitHub Release ($ApiUrl)..."
$Headers = @{ "User-Agent" = "Halfcut-Windows-Updater" }
$Release = Invoke-RestMethod -Uri $ApiUrl -Headers $Headers -Method Get
$RemoteTag = [string]$Release.tag_name
$RemoteVer = $RemoteTag.TrimStart('v', 'V')

if ($CheckOnly) {
    $Cmp = Compare-SemVer -Left $CurrentVer -Right $RemoteVer
    if ($Cmp -lt 0) {
        Write-Host "[Halfcut] Update available: v$CurrentVer -> v$RemoteVer ($($Release.html_url))"
    } else {
        Write-Host "[Halfcut] Up to date: installed v$CurrentVer (latest release: $RemoteTag)"
    }
    exit 0
}

$HostArchRaw = if (-not [string]::IsNullOrWhiteSpace($env:PROCESSOR_ARCHITEW6432)) {
    $env:PROCESSOR_ARCHITEW6432
} else {
    $env:PROCESSOR_ARCHITECTURE
}
$PreferredZipName = if ($HostArchRaw -ieq "ARM64") {
    "halfcut-windows-arm64.zip"
} else {
    "halfcut-windows-x86_64.zip"
}

$ZipAsset = $null
$FallbackZipAsset = $null
$SumsAsset = $null
foreach ($Asset in $Release.assets) {
    if ($Asset.name -eq $PreferredZipName) {
        $ZipAsset = $Asset
    } elseif ($Asset.name -eq "halfcut-windows-x86_64.zip") {
        $FallbackZipAsset = $Asset
    } elseif ($Asset.name -eq "SHA256SUMS.txt") {
        $SumsAsset = $Asset
    }
}
if (-not $ZipAsset -and $FallbackZipAsset) {
    $ZipAsset = $FallbackZipAsset
}
if (-not $ZipAsset) {
    throw "Release '$RemoteTag' does not contain $PreferredZipName (or halfcut-windows-x86_64.zip)."
}
$ZipAssetName = [string]$ZipAsset.name
$ZipAssetRegex = '^([0-9a-fA-F]{64})\s+\*?' + [regex]::Escape($ZipAssetName) + '$'

$TempDir = Join-Path ([IO.Path]::GetTempPath()) ("halfcut-update-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null
try {
    $ZipFile = Join-Path $TempDir $ZipAssetName
    Write-Host "[Halfcut] Downloading $($ZipAsset.browser_download_url)..."
    Invoke-WebRequest -Uri $ZipAsset.browser_download_url -Headers $Headers -OutFile $ZipFile

    if ($SumsAsset) {
        $SumsFile = Join-Path $TempDir "SHA256SUMS.txt"
        Invoke-WebRequest -Uri $SumsAsset.browser_download_url -Headers $Headers -OutFile $SumsFile
        $ActualHash = (Get-FileHash -Algorithm SHA256 -Path $ZipFile).Hash.ToLowerInvariant()
        $ExpectedHash = $null
        foreach ($Line in Get-Content $SumsFile) {
            if ($Line -match $ZipAssetRegex) {
                $ExpectedHash = $Matches[1].ToLowerInvariant()
                break
            }
        }
        if (-not $ExpectedHash) {
            throw "SHA256SUMS.txt did not contain an entry for $ZipAssetName."
        }
        if ($ActualHash -ne $ExpectedHash) {
            throw "SHA-256 verification failed! Expected $ExpectedHash, got $ActualHash."
        }
        Write-Host "[Halfcut] Verified SHA-256: $ActualHash"
    }

    $ExtractDir = Join-Path $TempDir "extracted"
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::ExtractToDirectory($ZipFile, $ExtractDir)

    $BundledInstall = Join-Path $ExtractDir "install.ps1"
    if (-not (Test-Path $BundledInstall)) {
        $BundledInstall = Join-Path ((Resolve-Path $PSScriptRoot).ProviderPath) "install.ps1"
    }

    $InstallArgs = @{
        InstallRoot = $InstallRoot
        SourceDir   = $ExtractDir
    }
    if (-not (Test-IsAdmin) -and $SelfElevate) { $InstallArgs["SelfElevate"] = $true }
    if ($ReopenSettings) { $InstallArgs["ReopenSettings"] = $true }
    if ($Silent) { $InstallArgs["Silent"] = $true }

    & $BundledInstall @InstallArgs
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
    Write-Host "[Halfcut] Updated to release $RemoteTag cleanly without reboot."
} finally {
    Remove-Item -Recurse -Force $TempDir -ErrorAction SilentlyContinue
}
