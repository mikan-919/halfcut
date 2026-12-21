[CmdletBinding()]
param(
    [string]$InstallRoot = "$env:ProgramFiles\halfcut",
    [switch]$ModelOnly,
    [string]$ModelPath = "",
    [string]$FromDir = "",
    [switch]$FromGitHub,
    [string]$Repo = "mikan-919/halfcut",
    [string]$Tag = "latest",
    [switch]$SelfElevate
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Test-IsAdmin {
    $Identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $Principal = New-Object Security.Principal.WindowsPrincipal($Identity)
    return $Principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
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
    if (Test-IsAdmin) {
        New-Item -ItemType Directory -Force -Path $DestModelsDir | Out-Null
        Copy-Item -Force $ResolvedModel $TargetModelPath
    } else {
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
# Note: Delegate directly to install.ps1 (forwarding -SelfElevate if not admin) so UNC staging
# for \\wsl.localhost works transparently before elevation!
if (-not [string]::IsNullOrWhiteSpace($FromDir)) {
    $ResolvedSource = (Resolve-Path $FromDir).ProviderPath
    $InstallerScript = Join-Path $ResolvedSource "install.ps1"
    if (-not (Test-Path $InstallerScript)) {
        $InstallerScript = Join-Path ((Resolve-Path $PSScriptRoot).ProviderPath) "install.ps1"
    }
    Write-Host "[Halfcut] Running lock-free side-by-side update from '$ResolvedSource'..."
    if (-not (Test-IsAdmin) -and $SelfElevate) {
        & $InstallerScript -InstallRoot $InstallRoot -SourceDir $ResolvedSource -SelfElevate
    } else {
        & $InstallerScript -InstallRoot $InstallRoot -SourceDir $ResolvedSource
    }
    exit $LASTEXITCODE
}

# Mode 3: Online update from GitHub Releases (requires elevation for HKLM / Program Files)
if (-not (Test-IsAdmin)) {
    if ($SelfElevate) {
        $SelfPath = (Resolve-Path $PSCommandPath).ProviderPath
        if ($SelfPath.StartsWith("\\")) {
            $TempCopy = Join-Path ([IO.Path]::GetTempPath()) ("halfcut-updater-" + [Guid]::NewGuid().ToString("N").Substring(0, 8) + ".ps1")
            Copy-Item -Force $SelfPath $TempCopy
            $SelfPath = $TempCopy
        }
        $ArgList = @(
            "-NoProfile",
            "-ExecutionPolicy", "Bypass",
            "-File", "`"$SelfPath`"",
            "-InstallRoot", "`"$InstallRoot`"",
            "-Repo", "`"$Repo`"",
            "-Tag", "`"$Tag`"",
            "-FromGitHub"
        )
        $ElevatedProc = Start-Process -FilePath "powershell.exe" -Verb RunAs -ArgumentList $ArgList -Wait -PassThru
        exit $ElevatedProc.ExitCode
    }
    Write-Error "Administrator privileges are required for full TSF + binary updates. Re-run elevated, pass -SelfElevate, or use -ModelOnly -ModelPath <new.hcpt> for non-admin live model hot-reload."
    exit 1
}

[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$ApiUrl = if ($Tag -eq "latest") {
    "https://api.github.com/repos/$Repo/releases/latest"
} else {
    "https://api.github.com/repos/$Repo/releases/tags/$Tag"
}

Write-Host "[Halfcut] Checking GitHub Release ($ApiUrl)..."
$Headers = @{ "User-Agent" = "Halfcut-Windows-Updater" }
$Release = Invoke-RestMethod -Uri $ApiUrl -Headers $Headers -Method Get

$ZipAsset = $null
$SumsAsset = $null
foreach ($Asset in $Release.assets) {
    if ($Asset.name -eq "halfcut-windows-x86_64.zip") {
        $ZipAsset = $Asset
    } elseif ($Asset.name -eq "SHA256SUMS.txt") {
        $SumsAsset = $Asset
    }
}
if (-not $ZipAsset) {
    throw "Release '$($Release.tag_name)' does not contain halfcut-windows-x86_64.zip."
}

$TempDir = Join-Path ([IO.Path]::GetTempPath()) ("halfcut-update-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TempDir | Out-Null
try {
    $ZipFile = Join-Path $TempDir "halfcut-windows-x86_64.zip"
    Write-Host "[Halfcut] Downloading $($ZipAsset.browser_download_url)..."
    Invoke-WebRequest -Uri $ZipAsset.browser_download_url -Headers $Headers -OutFile $ZipFile

    if ($SumsAsset) {
        $SumsFile = Join-Path $TempDir "SHA256SUMS.txt"
        Invoke-WebRequest -Uri $SumsAsset.browser_download_url -Headers $Headers -OutFile $SumsFile
        $ActualHash = (Get-FileHash -Algorithm SHA256 -Path $ZipFile).Hash.ToLowerInvariant()
        $ExpectedHash = $null
        foreach ($Line in Get-Content $SumsFile) {
            if ($Line -match '^([0-9a-fA-F]{64})\s+\*?halfcut-windows-x86_64\.zip$') {
                $ExpectedHash = $Matches[1].ToLowerInvariant()
                break
            }
        }
        if (-not $ExpectedHash) {
            throw "SHA256SUMS.txt did not contain an entry for halfcut-windows-x86_64.zip."
        }
        if ($ActualHash -ne $ExpectedHash) {
            throw "SHA-256 verification failed! Expected $ExpectedHash, got $ActualHash."
        }
        Write-Host "[Halfcut] Verified SHA-256: $ActualHash"
    }

    $ExtractDir = Join-Path $TempDir "extracted"
    Expand-Archive -Path $ZipFile -DestinationPath $ExtractDir -Force

    $BundledInstall = Join-Path $ExtractDir "install.ps1"
    if (-not (Test-Path $BundledInstall)) {
        $BundledInstall = Join-Path ((Resolve-Path $PSScriptRoot).ProviderPath) "install.ps1"
    }
    & $BundledInstall -InstallRoot $InstallRoot -SourceDir $ExtractDir
    Write-Host "[Halfcut] Updated to release $($Release.tag_name) cleanly without reboot."
} finally {
    Remove-Item -Recurse -Force $TempDir -ErrorAction SilentlyContinue
}
