[CmdletBinding()]
param(
    [string]$InstallRoot = "$env:ProgramFiles\Halfcut",
    [string]$SourceDir = $PSScriptRoot,
    [switch]$NoAutoStart,
    [switch]$SelfElevate,
    [switch]$DeferUserStartup
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Test-IsAdmin {
    $Identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $Principal = New-Object Security.Principal.WindowsPrincipal($Identity)
    return $Principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Resolve-BinaryDir([string]$Base) {
    $Candidates = @(
        (Join-Path $Base "bin"),
        $Base,
        (Join-Path $Base "..\..\target\x86_64-pc-windows-msvc\release"),
        (Join-Path $Base "..\..\target\release")
    )
    foreach ($C in $Candidates) {
        if (Test-Path (Join-Path $C "halfcut_win_tsf.dll")) {
            return (Resolve-Path $C).ProviderPath
        }
    }
    throw "Could not find halfcut_win_tsf.dll, halfcutd.exe, and halfcut.exe under '$Base'. Run 'cargo build --release' or 'packaging\windows\build-package.ps1' first."
}

function Resolve-ModelDir([string]$Base) {
    foreach ($C in @((Join-Path $Base "models"), (Join-Path $Base "..\..\models"))) {
        if (Test-Path $C) {
            return (Resolve-Path $C).ProviderPath
        }
    }
    return $null
}

function Resolve-ActiveHalfcutClsid([string]$Root, [string]$ActiveDll) {
    $SemverClsid = $null
    $SlotTxt = Join-Path $Root "current_slot.txt"
    if (Test-Path $SlotTxt) {
        $SlotVal = (Get-Content -Raw $SlotTxt).Trim()
        if ($SlotVal -match '^(\d+)\.(\d+)\.(\d+)') {
            $Maj = ([int]$Matches[1]).ToString("X2")
            $Min = ([int]$Matches[2]).ToString("X2")
            $Pat = ([int]$Matches[3]).ToString("X2")
            $SemverClsid = "{7A4C5E10-9B31-4F2D-A862-48616C$Maj$Min$Pat}"
            foreach ($ClsRoot in @("HKLM:\Software\Classes\CLSID", "HKCU:\Software\Classes\CLSID")) {
                if (Test-Path (Join-Path $ClsRoot "$SemverClsid\InprocServer32")) {
                    return $SemverClsid
                }
            }
        }
    }
    foreach ($ClsRoot in @("HKLM:\Software\Classes\CLSID", "HKCU:\Software\Classes\CLSID")) {
        if (-not (Test-Path $ClsRoot)) { continue }
        foreach ($Key in Get-ChildItem -Path $ClsRoot -ErrorAction SilentlyContinue) {
            $ClsidCand = $Key.PSChildName.ToUpperInvariant()
            if ($ClsidCand -like "{7A4C5E10-9B31-4F2D-A862-*}") {
                $InprocKey = Get-Item -Path (Join-Path $Key.PSPath "InprocServer32") -ErrorAction SilentlyContinue
                if ($InprocKey) {
                    $DllVal = [string]$InprocKey.GetValue("")
                    if (-not $ActiveDll -or ($DllVal -ieq $ActiveDll)) {
                        return $ClsidCand
                    }
                }
            }
        }
    }
    return $SemverClsid
}

function Sync-HalfcutWinUserLanguageList([string]$Root, [string]$ActiveDll) {
    $ClsidStr = Resolve-ActiveHalfcutClsid -Root $Root -ActiveDll $ActiveDll
    if (-not $ClsidStr) { return }
    $ProfileGuid = "{7A4C5E10-9B31-4F2D-A862-1148616C6602}"
    $NewTip = "0411:$ClsidStr$ProfileGuid"
    $HalfcutTipRegex = '^0411:\{7A4C5E10-9B31-4F2D-A862-[0-9A-Fa-f]{12}\}\{7A4C5E10-9B31-4F2D-A862-1148616C6602\}$'

    Add-Type -Namespace HalfcutWin32 -Name InputDll -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("input.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern bool InstallLayoutOrTip(string psz, uint dwFlags);
"@ -ErrorAction SilentlyContinue

    $SupersededTips = @()
    try {
        $LangList = Get-WinUserLanguageList
        $JaLang = $LangList | Where-Object { $_.LanguageTag -like "ja*" } | Select-Object -First 1
        if (-not $JaLang) {
            $Extra = New-WinUserLanguageList "ja"
            $JaLang = $Extra[0]
            $LangList.Add($JaLang)
        }
        $UpdatedTips = New-Object System.Collections.Generic.List[string]
        $Inserted = $false
        foreach ($Tip in @($JaLang.InputMethodTips)) {
            if ($Tip -match $HalfcutTipRegex) {
                if ($Tip -ine $NewTip) {
                    $SupersededTips += $Tip
                }
                if (-not $Inserted) {
                    $UpdatedTips.Add($NewTip)
                    $Inserted = $true
                }
            } else {
                $UpdatedTips.Add($Tip)
            }
        }
        if (-not $Inserted) {
            $UpdatedTips.Insert(0, $NewTip)
        }
        $JaLang.InputMethodTips.Clear()
        foreach ($T in $UpdatedTips) {
            [void]$JaLang.InputMethodTips.Add($T)
        }
        Set-WinUserLanguageList -LanguageList $LangList -Force -WarningAction SilentlyContinue
    } catch {}

    try {
        [void][HalfcutWin32.InputDll]::InstallLayoutOrTip($NewTip, 0)
        foreach ($OldTip in ($SupersededTips | Select-Object -Unique)) {
            [void][HalfcutWin32.InputDll]::InstallLayoutOrTip($OldTip, 1)
        }
    } catch {}
}

function Start-HalfcutUserSession([string]$Root, [bool]$ConfigureAutoStart) {
    $DaemonExe = Join-Path $Root "bin\halfcutd.exe"
    $CliExe = Join-Path $Root "bin\halfcut.exe"
    if ($ConfigureAutoStart) {
        $RunKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
        if (-not (Test-Path $RunKey)) {
            New-Item -Path $RunKey -Force | Out-Null
        }
        Set-ItemProperty -Path $RunKey -Name "HalfcutDaemon" -Value "`"$DaemonExe`" --default-user-delta"
    }

    # halfcutd.exe is a GUI-subsystem system-tray executable (windows_subsystem = "windows"),
    # so launching it directly opens zero console/terminal windows and docks in the Windows system tray.
    Start-Process -FilePath $DaemonExe -ArgumentList @("--default-user-delta") -WorkingDirectory $Root | Out-Null

    $StatusOk = $false
    for ($Attempt = 0; $Attempt -lt 12; $Attempt++) {
        Start-Sleep -Milliseconds 150
        try {
            & $CliExe daemon-status 2>$null
            if ($LASTEXITCODE -eq 0) {
                $StatusOk = $true
                break
            }
        } catch {}
    }
    if (-not $StatusOk) {
        Write-Warning "halfcutd started in the system tray; status check will become available once model finishes loading."
    }

    # Ensure Halfcut's current version-scoped CLSID is present in Windows 10/11's Win + Space
    # user language list (`WinUserLanguageList` + `input.dll!InstallLayoutOrTip`) and refresh
    # the active MSCTF session profile inside the interactive user desktop session.
    $SlotTxt = Join-Path $Root "current_slot.txt"
    if (Test-Path $SlotTxt) {
        $ActiveSlot = (Get-Content -Raw $SlotTxt).Trim()
        $ActiveDll = Join-Path $Root "tsf\$ActiveSlot\halfcut_win_tsf.dll"
        Sync-HalfcutWinUserLanguageList -Root $Root -ActiveDll $ActiveDll
        if (Test-Path $ActiveDll) {
            try {
                Start-Process -FilePath "regsvr32.exe" -ArgumentList @("/s", "/n", "/i:refresh", "`"$ActiveDll`"") -Wait | Out-Null
            } catch {}
        }
        $StaleApps = @()
        $UpdatedApps = @()
        foreach ($P in Get-Process -ErrorAction SilentlyContinue) {
            try {
                $HasNew = $false
                $HasOld = $false
                foreach ($Mod in $P.Modules) {
                    if ($Mod.ModuleName -ieq "halfcut_win_tsf.dll") {
                        if ($Mod.FileName -like "*\$ActiveSlot\*") {
                            $HasNew = $true
                        } else {
                            $HasOld = $true
                        }
                    }
                }
                if ($HasNew) {
                    $UpdatedApps += $P.ProcessName
                } elseif ($HasOld) {
                    $StaleApps += $P.ProcessName
                }
            } catch {}
        }
        $UniqueUpdated = @($UpdatedApps | Sort-Object -Unique)
        if ($UniqueUpdated.Count -gt 0) {
            Write-Host "[Halfcut] Active apps already switched live to $ActiveSlot : $($UniqueUpdated -join ', ')"
        }
    }

    Write-Host "[Halfcut] halfcutd is now running in the Windows System Tray (press Win + Space to select 'Halfcut Japanese IME')."
}

$ResolvedSourceDir = (Resolve-Path $SourceDir).ProviderPath

if (-not (Test-IsAdmin)) {
    if ($SelfElevate) {
        $SelfPath = (Resolve-Path $PSCommandPath).ProviderPath
        $TempStage = $null
        try {
            # Elevated UAC sessions on Windows cannot reliably access per-user \\wsl.localhost UNC mounts.
            # If invoked from a UNC path, stage the binaries, models, and scripts into local %TEMP% first.
            if ($SelfPath.StartsWith("\\") -or $ResolvedSourceDir.StartsWith("\\")) {
                $TempStage = Join-Path ([IO.Path]::GetTempPath()) ("halfcut-elevate-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
                $TempBin = Join-Path $TempStage "bin"
                $TempModels = Join-Path $TempStage "models"
                New-Item -ItemType Directory -Force -Path $TempBin | Out-Null
                New-Item -ItemType Directory -Force -Path $TempModels | Out-Null

                $PreBin = Resolve-BinaryDir $ResolvedSourceDir
                foreach ($B in @("halfcut_win_tsf.dll", "halfcutd.exe", "halfcut.exe")) {
                    Copy-Item -Force (Join-Path $PreBin $B) (Join-Path $TempBin $B)
                }
                $PreModels = Resolve-ModelDir $ResolvedSourceDir
                if ($PreModels) {
                    foreach ($M in Get-ChildItem -Path $PreModels -File -ErrorAction SilentlyContinue | Where-Object {
                        $_.Extension -in @(".hcpt", ".hcdict") -or $_.Name -eq "MOZC_DICT_LICENSE.txt"
                    }) {
                        Copy-Item -Force $M.FullName (Join-Path $TempModels $M.Name)
                    }
                }
                $ScriptDir = (Resolve-Path $PSScriptRoot).ProviderPath
                foreach ($S in @("install.ps1", "update.ps1", "uninstall.ps1")) {
                    $SP = Join-Path $ScriptDir $S
                    if (Test-Path $SP) {
                        Copy-Item -Force $SP (Join-Path $TempStage $S)
                    }
                }
                $ManifestSrc = Join-Path $ResolvedSourceDir "manifest.json"
                if (Test-Path $ManifestSrc) {
                    Copy-Item -Force $ManifestSrc (Join-Path $TempStage "manifest.json")
                }
                $SelfPath = Join-Path $TempStage "install.ps1"
                $ResolvedSourceDir = $TempStage
            }

            $ArgList = @(
                "-NoProfile",
                "-ExecutionPolicy", "Bypass",
                "-File", "`"$SelfPath`"",
                "-InstallRoot", "`"$InstallRoot`"",
                "-SourceDir", "`"$ResolvedSourceDir`"",
                "-DeferUserStartup"
            )
            if ($NoAutoStart) {
                $ArgList += "-NoAutoStart"
            }
            $ElevatedProc = Start-Process -FilePath "powershell.exe" -Verb RunAs -ArgumentList $ArgList -Wait -PassThru
            if ($ElevatedProc.ExitCode -eq 0) {
                Write-Host "[Halfcut] Installed Halfcut Japanese IME under $InstallRoot"
                Start-HalfcutUserSession -Root $InstallRoot -ConfigureAutoStart (-not $NoAutoStart)
            }
            exit $ElevatedProc.ExitCode
        } finally {
            if ($TempStage -and (Test-Path $TempStage)) {
                Remove-Item -Recurse -Force $TempStage -ErrorAction SilentlyContinue
            }
        }
    }
    Write-Error "Administrator privileges are required to register Halfcut TSF under HKLM and Program Files. Re-run in an elevated PowerShell or pass -SelfElevate."
    exit 1
}

$BinSrc = Resolve-BinaryDir $ResolvedSourceDir
$ModelSrc = Resolve-ModelDir $ResolvedSourceDir

$Version = "0.1.9"
$ManifestFile = Join-Path $ResolvedSourceDir "manifest.json"
if (Test-Path $ManifestFile) {
    try {
        $M = Get-Content -Raw $ManifestFile | ConvertFrom-Json
        if ($M.version) { $Version = [string]$M.version }
    } catch {}
}

$DllSrc = Join-Path $BinSrc "halfcut_win_tsf.dll"
$DllHash8 = (Get-FileHash -Algorithm SHA256 -Path $DllSrc).Hash.Substring(0, 8).ToLowerInvariant()
$SlotId = "$Version-$DllHash8"

$DestBin = Join-Path $InstallRoot "bin"
$DestModels = Join-Path $InstallRoot "models"
$DestTsfRoot = Join-Path $InstallRoot "tsf"
$DestSlotDir = Join-Path $DestTsfRoot $SlotId
$DestDll = Join-Path $DestSlotDir "halfcut_win_tsf.dll"

# 1. Gracefully stop any running halfcutd.exe (flushing user ZBT delta) before replacing executables.
$ExistingCli = Join-Path $DestBin "halfcut.exe"
if (Test-Path $ExistingCli) {
    try { & $ExistingCli daemon-stop | Out-Null } catch {}
}
Start-Sleep -Milliseconds 150
Get-Process -Name "halfcutd" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

# 2. Deploy executables, models, and side-by-side immutable TSF DLL slot.
New-Item -ItemType Directory -Force -Path $DestBin | Out-Null
New-Item -ItemType Directory -Force -Path $DestModels | Out-Null
New-Item -ItemType Directory -Force -Path $DestSlotDir | Out-Null

Copy-Item -Force (Join-Path $BinSrc "halfcutd.exe") (Join-Path $DestBin "halfcutd.exe")
Copy-Item -Force (Join-Path $BinSrc "halfcut.exe") (Join-Path $DestBin "halfcut.exe")
Copy-Item -Force $DllSrc $DestDll

$ScriptRootPath = (Resolve-Path $PSScriptRoot).ProviderPath
foreach ($Helper in @("install.ps1", "update.ps1", "uninstall.ps1", "install.cmd", "update.cmd", "uninstall.cmd")) {
    $HSrc = Join-Path $ScriptRootPath $Helper
    if (Test-Path $HSrc) {
        Copy-Item -Force $HSrc (Join-Path $InstallRoot $Helper)
    }
}

if ($ModelSrc) {
    $Assets = @(Get-ChildItem -Path $ModelSrc -File -ErrorAction SilentlyContinue | Where-Object {
        $_.Extension -in @(".hcpt", ".hcdict") -or $_.Name -eq "MOZC_DICT_LICENSE.txt"
    })
    foreach ($H in $Assets) {
        Copy-Item -Force $H.FullName (Join-Path $DestModels $H.Name)
    }
}

$SlotId | Set-Content -Encoding ASCII (Join-Path $InstallRoot "current_slot.txt")

# 3. Grant Read & Execute ACLs to AppContainer well-known SIDs so UWP / Edge / Windows Terminal / WinUI3
#    can load halfcut_win_tsf.dll across all localized (including Japanese) Windows 10/11 editions.
& icacls.exe $InstallRoot /grant "*S-1-15-2-1:(OI)(CI)(RX)" /grant "*S-1-15-2-2:(OI)(CI)(RX)" /T /Q | Out-Null

# 4. Unregister any superseded side-by-side TSF DLL slots, then register the new version-scoped TSF COM DLL
#    (HKLM + MSCTF language profile 0x0411 + all 7 Windows 10/11 Immersive categories + session activation).
foreach ($OldDir in Get-ChildItem -Path $DestTsfRoot -Directory -ErrorAction SilentlyContinue) {
    if ($OldDir.Name -ne $SlotId) {
        $OldDll = Join-Path $OldDir.FullName "halfcut_win_tsf.dll"
        if (Test-Path $OldDll) {
            Start-Process -FilePath "regsvr32.exe" -ArgumentList @("/u", "/s", "`"$OldDll`"") -Wait | Out-Null
        }
    }
}
$RegProc = Start-Process -FilePath "regsvr32.exe" -ArgumentList @("/s", "`"$DestDll`"") -Wait -PassThru
if ($RegProc.ExitCode -ne 0) {
    throw "regsvr32.exe failed with exit code $($RegProc.ExitCode) for $DestDll"
}

# 5. Opportunistically clean up unlocked older tsf\* slots.
foreach ($Dir in Get-ChildItem -Path $DestTsfRoot -Directory -ErrorAction SilentlyContinue) {
    if ($Dir.Name -ne $SlotId) {
        Remove-Item -Recurse -Force $Dir.FullName -ErrorAction SilentlyContinue
    }
}

# 6. Configure user logon auto-start and launch halfcutd.exe in the Windows System Tray
#    (deferred to the outer non-elevated caller when -SelfElevate was used so HKCU and
#    process integrity belong to the normal desktop session).
Write-Host "[Halfcut] Installed Halfcut Japanese IME (slot: $SlotId) under $InstallRoot"
if (-not $DeferUserStartup) {
    Start-HalfcutUserSession -Root $InstallRoot -ConfigureAutoStart (-not $NoAutoStart)
}
