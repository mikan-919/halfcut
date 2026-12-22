[CmdletBinding()]
param(
    [string]$Tag = "",
    [string]$OutDir = "dist",
    [string]$Repo = "mikan-919/halfcut",
    [switch]$Draft,
    [switch]$SkipBuild,
    [switch]$DryRun
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).ProviderPath
Push-Location $RepoRoot
try {
    $CargoToml = Get-Content -Raw (Join-Path $RepoRoot "Cargo.toml")
    if ($CargoToml -notmatch 'version\s*=\s*"([^"]+)"') {
        throw "Could not parse workspace version from Cargo.toml."
    }
    $Version = $Matches[1]
    if ([string]::IsNullOrWhiteSpace($Tag)) {
        $Tag = "v$Version"
    } elseif ($Tag -ne "v$Version") {
        throw "Requested tag '$Tag' does not match Cargo.toml workspace version 'v$Version'."
    }

    $BuildPkgScript = Join-Path $PSScriptRoot "build-package.ps1"
    if ($SkipBuild) {
        & $BuildPkgScript -OutDir $OutDir -SkipBuild
    } else {
        & $BuildPkgScript -OutDir $OutDir
    }

    $DistRoot = if ([IO.Path]::IsPathRooted($OutDir)) {
        [IO.Path]::GetFullPath($OutDir)
    } else {
        [IO.Path]::GetFullPath((Join-Path $RepoRoot $OutDir))
    }

    $StageDir = Join-Path $DistRoot "halfcut-windows-x86_64"
    $ReqModel = Join-Path $StageDir "models\galois_03a_mini8m_i8.hcpt"
    $ReqDict = Join-Path $StageDir "models\halfcut_mozc.hcdict"
    if (-not (Test-Path -LiteralPath $ReqModel)) {
        throw "Release preflight failed: missing neural model '$ReqModel'."
    }
    if (-not (Test-Path -LiteralPath $ReqDict)) {
        throw "Release preflight failed: missing Mozc dictionary '$ReqDict'."
    }

    $CliExe = Join-Path $StageDir "bin\halfcut.exe"
    Write-Host "[Halfcut] Running release verification gates (V1..V5)..."
    & $CliExe verify
    if ($LASTEXITCODE -ne 0) {
        throw "halfcut.exe verify failed with exit code $LASTEXITCODE."
    }

    $SetupExe = Join-Path $DistRoot "halfcut-setup-x86_64.exe"
    $ZipFile = Join-Path $DistRoot "halfcut-windows-x86_64.zip"
    $GetPs1 = Join-Path $DistRoot "get-halfcut.ps1"
    $SumsTxt = Join-Path $DistRoot "SHA256SUMS.txt"

    foreach ($Asset in @($SetupExe, $ZipFile, $GetPs1, $SumsTxt)) {
        if (-not (Test-Path -LiteralPath $Asset)) {
            throw "Missing required release asset: $Asset"
        }
    }

    $SetupVerify = (& $SetupExe --verify-payload 2>&1 | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $SetupVerify -notlike "*HALFCUT_SETUP_VERIFY_OK*") {
        throw "halfcut-setup-x86_64.exe --verify-payload failed: $SetupVerify"
    }

    Write-Host "[Halfcut] Release assets ready for $Repo ($Tag):"
    foreach ($A in @($SetupExe, $ZipFile, $GetPs1, $SumsTxt)) {
        $Item = Get-Item -LiteralPath $A
        $Mb = [Math]::Round($Item.Length / 1MB, 2)
        Write-Host ("  - {0,-28} {1,8} MiB" -f $Item.Name, $Mb)
    }

    if ($DryRun) {
        Write-Host "[Halfcut] DryRun complete. To publish to GitHub Releases:"
        Write-Host "  git push origin main && gh release create $Tag `"$SetupExe`" `"$ZipFile`" `"$GetPs1`" `"$SumsTxt`" --repo $Repo --title `"Halfcut $Tag`" --generate-notes"
        exit 0
    }

    $GhArgs = @(
        "release", "create", $Tag,
        $SetupExe,
        $ZipFile,
        $GetPs1,
        $SumsTxt,
        "--repo", $Repo,
        "--title", "Halfcut $Tag",
        "--generate-notes"
    )
    if ($Draft) {
        $GhArgs += "--draft"
    }
    & gh @GhArgs
    if ($LASTEXITCODE -ne 0) {
        throw "gh release create failed with exit code $LASTEXITCODE."
    }
    Write-Host "[Halfcut] Published GitHub Release $Tag!"
} finally {
    Pop-Location
}
