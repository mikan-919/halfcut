# Halfcut Japanese IME -- Zero-SmartScreen Windows 10/11 Bootstrap Installer
# Usage (PowerShell):
#   irm https://github.com/mikan-919/halfcut/releases/latest/download/get-halfcut.ps1 | iex

function Invoke-HalfcutBootstrap {
    Set-StrictMode -Version Latest
    $ErrorActionPreference = "Stop"

    $Repo = if ($env:HALFCUT_REPO) { $env:HALFCUT_REPO } else { "mikan-919/halfcut" }
    $Tag = if ($env:HALFCUT_TAG) { $env:HALFCUT_TAG } else { "latest" }
    $InstallRoot = if ($env:HALFCUT_INSTALL_ROOT) { $env:HALFCUT_INSTALL_ROOT } else { "$env:ProgramFiles\halfcut" }
    $Silent = ($env:HALFCUT_SILENT -eq "1")

    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $ApiUrl = if ($Tag -eq "latest") {
        "https://api.github.com/repos/$Repo/releases/latest"
    } else {
        "https://api.github.com/repos/$Repo/releases/tags/$Tag"
    }

    $Headers = @{ "User-Agent" = "Halfcut-Windows-Bootstrap" }
    Write-Host "[Halfcut] Fetching release metadata from $ApiUrl ..."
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
        throw "GitHub Release '$($Release.tag_name)' does not contain halfcut-windows-x86_64.zip."
    }

    $TempDir = Join-Path ([IO.Path]::GetTempPath()) ("halfcut-bootstrap-" + [Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $TempDir | Out-Null
    try {
        $ZipFile = Join-Path $TempDir "halfcut-windows-x86_64.zip"
        Write-Host "[Halfcut] Downloading $($Release.tag_name) ($($ZipAsset.name))..."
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
                throw "SHA256SUMS.txt did not contain a checksum entry for halfcut-windows-x86_64.zip."
            }
            if ($ActualHash -ne $ExpectedHash) {
                throw "SHA-256 verification failed! Expected $ExpectedHash, got $ActualHash."
            }
            Write-Host "[Halfcut] SHA-256 verified: $ActualHash"
        }

        $ExtractDir = Join-Path $TempDir "stage"
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [System.IO.Compression.ZipFile]::ExtractToDirectory($ZipFile, $ExtractDir)

        $InstallScript = Join-Path $ExtractDir "install.ps1"
        if (-not (Test-Path $InstallScript)) {
            throw "Extracted archive is missing install.ps1."
        }

        $InstallArgs = @(
            "-NoProfile",
            "-ExecutionPolicy", "Bypass",
            "-File", $InstallScript,
            "-InstallRoot", $InstallRoot,
            "-SourceDir", $ExtractDir,
            "-SelfElevate"
        )
        if ($Silent) {
            $InstallArgs += "-Silent"
        }

        & powershell.exe @InstallArgs
        if ($LASTEXITCODE -ne 0) {
            throw "Halfcut installer exited with code $LASTEXITCODE."
        }
        Write-Host "[Halfcut] Halfcut $($Release.tag_name) is ready! Press Win + Space to select 'Halfcut Japanese IME'."
    } finally {
        Remove-Item -Recurse -Force $TempDir -ErrorAction SilentlyContinue
    }
}

Invoke-HalfcutBootstrap
