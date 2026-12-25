[CmdletBinding()]
param(
    [string]$InstallRoot = "$env:ProgramFiles\halfcut",
    [string]$SourceDir = $PSScriptRoot,
    [switch]$NoAutoStart,
    [switch]$SelfElevate,
    [switch]$DeferUserStartup,
    [string]$GrantUserSid = "",
    [switch]$ReopenSettings,
    [switch]$Silent,
    [switch]$SkipRuntimeBootstrap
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

function Test-CanZeroUacUpdate([string]$Root) {
    if ([string]::IsNullOrWhiteSpace($Root) -or -not (Test-Path -LiteralPath $Root)) {
        return $false
    }
    $ExpectedLoader = [IO.Path]::GetFullPath((Join-Path $Root "tsf\halfcut_tsf_loader.dll"))
    if (-not (Test-Path -LiteralPath $ExpectedLoader)) {
        return $false
    }

    $InprocKey = "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Classes\CLSID\{7A4C5E10-9B31-4F2D-A862-1148616C6601}\InprocServer32"
    $TipProfileKey = "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\CTF\TIP\{7A4C5E10-9B31-4F2D-A862-1148616C6601}\LanguageProfile\0x00000411\{7A4C5E10-9B31-4F2D-A862-1148616C6602}"
    if (-not (Test-Path -LiteralPath $InprocKey) -or -not (Test-Path -LiteralPath $TipProfileKey)) {
        return $false
    }
    try {
        $RegLoader = (Get-Item -LiteralPath $InprocKey).GetValue("")
        if ([string]::IsNullOrWhiteSpace($RegLoader)) {
            return $false
        }
        if ([IO.Path]::GetFullPath([string]$RegLoader) -ine $ExpectedLoader) {
            return $false
        }
    } catch {
        return $false
    }

    $ProbeFile = Join-Path $Root (".halfcut_write_probe_" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
    try {
        [System.IO.File]::WriteAllText($ProbeFile, "ok", [System.Text.Encoding]::ASCII)
        Remove-Item -LiteralPath $ProbeFile -Force -ErrorAction SilentlyContinue
        return $true
    } catch {
        return $false
    }
}

function Test-X86LoaderRegistered([string]$Root) {
    if ([string]::IsNullOrWhiteSpace($Root) -or -not (Test-Path -LiteralPath $Root)) {
        return $false
    }
    $ExpectedX86Loader = [IO.Path]::GetFullPath((Join-Path $Root "tsf\x86\halfcut_tsf_loader.dll"))
    if (-not (Test-Path -LiteralPath $ExpectedX86Loader)) {
        return $false
    }
    $InprocKeyX86 = "Registry::HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Classes\CLSID\{7A4C5E10-9B31-4F2D-A862-1148616C6601}\InprocServer32"
    if (-not (Test-Path -LiteralPath $InprocKeyX86)) {
        return $false
    }
    try {
        $RegLoader = (Get-Item -LiteralPath $InprocKeyX86).GetValue("")
        if ([string]::IsNullOrWhiteSpace($RegLoader)) {
            return $false
        }
        return ([IO.Path]::GetFullPath([string]$RegLoader) -ieq $ExpectedX86Loader)
    } catch {
        return $false
    }
}

function Stop-HalfcutDaemonAndUi([string]$ExistingCli, [string]$FallbackCli = "") {
    # Try daemon-stop on both the default endpoint (Named Pipe on v0.1.20+, TCP on legacy v0.1.19)
    # and the legacy TCP endpoint (127.0.0.1:41919) so upgrading from either transport flushes ZBT cleanly.
    $CliCandidates = @()
    if (-not [string]::IsNullOrWhiteSpace($ExistingCli) -and (Test-Path -LiteralPath $ExistingCli)) {
        $CliCandidates += $ExistingCli
    }
    if (-not [string]::IsNullOrWhiteSpace($FallbackCli) -and (Test-Path -LiteralPath $FallbackCli) -and ($FallbackCli -ine $ExistingCli)) {
        $CliCandidates += $FallbackCli
    }
    foreach ($Cli in $CliCandidates) {
        if (-not (Get-Process -Name "halfcutd" -ErrorAction SilentlyContinue)) { break }
        try { & $Cli daemon-stop 2>$null | Out-Null } catch {}
        if (Get-Process -Name "halfcutd" -ErrorAction SilentlyContinue) {
            try { & $Cli daemon-stop --daemon "127.0.0.1:41919" 2>$null | Out-Null } catch {}
        }
        if (Get-Process -Name "halfcutd" -ErrorAction SilentlyContinue) {
            Start-Sleep -Milliseconds 150
        }
    }
    for ($WaitIdx = 0; $WaitIdx -lt 10; $WaitIdx++) {
        if (-not (Get-Process -Name "halfcutd" -ErrorAction SilentlyContinue)) { break }
        Start-Sleep -Milliseconds 50
    }
    Get-Process -Name "halfcut_settings" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Get-Process -Name "halfcut_ui_host" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Get-Process -Name "halfcutd" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    for ($WaitIdx = 0; $WaitIdx -lt 10; $WaitIdx++) {
        if (-not (Get-Process -Name "halfcutd" -ErrorAction SilentlyContinue) -and
            -not (Get-Process -Name "halfcut_settings" -ErrorAction SilentlyContinue) -and
            -not (Get-Process -Name "halfcut_ui_host" -ErrorAction SilentlyContinue)) { break }
        Start-Sleep -Milliseconds 50
    }
}

function Copy-HalfcutFileLockSafe([string]$Src, [string]$Dst) {
    $Parent = Split-Path -Parent $Dst
    $Leaf = Split-Path -Leaf $Dst
    if (Test-Path -LiteralPath $Parent) {
        foreach ($Stale in Get-ChildItem -LiteralPath $Parent -Filter ($Leaf + ".old-*") -File -ErrorAction SilentlyContinue) {
            Remove-Item -LiteralPath $Stale.FullName -Force -ErrorAction SilentlyContinue
        }
    }
    if (Test-Path -LiteralPath $Dst) {
        try {
            $SrcHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Src).Hash
            $DstHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Dst).Hash
            if ($SrcHash -ieq $DstHash) {
                return
            }
        } catch {}
    }
    try {
        Copy-Item -LiteralPath $Src -Destination $Dst -Force
    } catch {
        $Retired = $Dst + ".old-" + [Guid]::NewGuid().ToString("N").Substring(0, 8)
        Move-Item -LiteralPath $Dst -Destination $Retired -Force
        Copy-Item -LiteralPath $Src -Destination $Dst -Force
    }
}

function Ensure-HalfcutWindowsAppRuntime([string]$BinDir, [bool]$AllowDownload) {
    $SettingsExe = Join-Path $BinDir "halfcut_settings.exe"
    if (-not (Test-Path -LiteralPath $SettingsExe)) {
        return
    }
    $SmokeOk = $false
    try {
        $Out = (& $SettingsExe --smoke-test 2>&1 | Out-String)
        if ($LASTEXITCODE -eq 0 -and ($Out -like "*HALFCUT_WINUI3_XAML_VERIFIED*" -or $Out -like "*HALFCUT_WINUI3_SMOKE_OK*")) {
            $SmokeOk = $true
        }
    } catch {}
    if ($SmokeOk -or -not $AllowDownload) {
        return
    }

    Write-Host "[Halfcut] Installing Microsoft Windows App Runtime 1.8 (required for WinUI 3 Settings & Input Overlay)..."
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $InstallerPath = Join-Path ([IO.Path]::GetTempPath()) ("WindowsAppRuntimeInstall-1.8-" + [Guid]::NewGuid().ToString("N").Substring(0, 8) + ".exe")
    try {
        Invoke-WebRequest -Uri "https://aka.ms/windowsappsdk/1.8/latest/windowsappruntimeinstall-x64.exe" -OutFile $InstallerPath
        $Proc = Start-Process -FilePath $InstallerPath -ArgumentList @("--quiet") -Wait -PassThru
        if ($Proc.ExitCode -ne 0) {
            Write-Warning "[Halfcut] WindowsAppRuntimeInstall-x64.exe exited with code $($Proc.ExitCode)."
        }
    } catch {
        Write-Warning "[Halfcut] Could not auto-install Windows App Runtime 1.8: $($_.Exception.Message)"
    } finally {
        Remove-Item -LiteralPath $InstallerPath -Force -ErrorAction SilentlyContinue
    }
}

function Register-HalfcutDesktopEntries([string]$Root, [string]$AppVersion, [string]$UserSid) {
    $SettingsExe = Join-Path $Root "bin\halfcut_settings.exe"
    $IconFile = Join-Path $Root "halfcut.ico"
    $IconSpec = if (Test-Path -LiteralPath $IconFile) { $IconFile } else { "$SettingsExe,0" }

    # 1. Start Menu shortcut (`Halfcut Settings.lnk` localized as `Halfcut \u306E\u8A2D\u5B9A.lnk`)
    #    Keep .ps1 files 100% 7-bit ASCII so CP932 Windows PowerShell 5.1 never misparses UTF-8 without BOM.
    $ShortcutLeaf = [regex]::Unescape('Halfcut \u306E\u8A2D\u5B9A.lnk')
    $ShortcutDesc = [regex]::Unescape('Halfcut Japanese IME \u306E\u8A2D\u5B9A')
    if (Test-Path -LiteralPath $SettingsExe) {
        $CommonStartMenu = Join-Path $env:ProgramData ("Microsoft\Windows\Start Menu\Programs\" + $ShortcutLeaf)
        $UserStartMenu = if ($env:APPDATA) { Join-Path $env:APPDATA ("Microsoft\Windows\Start Menu\Programs\" + $ShortcutLeaf) } else { $null }
        $ShortcutTarget = if (Test-IsAdmin) { $CommonStartMenu } elseif (Test-Path -LiteralPath $CommonStartMenu) { $null } else { $UserStartMenu }
        if ($ShortcutTarget) {
            try {
                $Wsh = New-Object -ComObject WScript.Shell
                $Lnk = $Wsh.CreateShortcut($ShortcutTarget)
                $Lnk.TargetPath = $SettingsExe
                $Lnk.WorkingDirectory = $Root
                $Lnk.Description = $ShortcutDesc
                $Lnk.IconLocation = $IconSpec
                $Lnk.Save()
            } catch {}
        }
    }

    # 2. Windows 11 Installed Apps (`Uninstall\Halfcut`)
    $TotalBytes = 0L
    try {
        foreach ($F in Get-ChildItem -LiteralPath $Root -Recurse -File -ErrorAction SilentlyContinue) {
            $TotalBytes += [int64]$F.Length
        }
    } catch {}
    $EstimatedSizeKb = [int][Math]::Max(1L, [Math]::Round($TotalBytes / 1024.0))
    $InstallDate = (Get-Date).ToString("yyyyMMdd")
    $UninstallPs1 = Join-Path $Root "uninstall.ps1"
    $UninstallCmd = "powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$UninstallPs1`" -InstallRoot `"$Root`" -SelfElevate -Interactive"
    $QuietUninstallCmd = "powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$UninstallPs1`" -InstallRoot `"$Root`" -SelfElevate -Silent"

    $WriteUninstallValues = {
        param([string]$RegPath)
        if (-not (Test-Path -LiteralPath $RegPath)) {
            New-Item -Path $RegPath -Force | Out-Null
        }
        Set-ItemProperty -LiteralPath $RegPath -Name "DisplayName" -Value "Halfcut Japanese IME"
        Set-ItemProperty -LiteralPath $RegPath -Name "DisplayVersion" -Value $AppVersion
        Set-ItemProperty -LiteralPath $RegPath -Name "Publisher" -Value "mikan-919"
        Set-ItemProperty -LiteralPath $RegPath -Name "DisplayIcon" -Value "$SettingsExe,0"
        Set-ItemProperty -LiteralPath $RegPath -Name "InstallLocation" -Value $Root
        Set-ItemProperty -LiteralPath $RegPath -Name "InstallDate" -Value $InstallDate
        Set-ItemProperty -LiteralPath $RegPath -Name "UninstallString" -Value $UninstallCmd
        Set-ItemProperty -LiteralPath $RegPath -Name "QuietUninstallString" -Value $QuietUninstallCmd
        Set-ItemProperty -LiteralPath $RegPath -Name "URLInfoAbout" -Value "https://github.com/mikan-919/halfcut"
        Set-ItemProperty -LiteralPath $RegPath -Name "NoModify" -Type DWord -Value 1
        Set-ItemProperty -LiteralPath $RegPath -Name "NoRepair" -Type DWord -Value 1
        Set-ItemProperty -LiteralPath $RegPath -Name "EstimatedSize" -Type DWord -Value $EstimatedSizeKb
    }

    $HklmUninstall = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Halfcut"
    $HkcuUninstall = "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Halfcut"
    $WroteHklm = $false
    try {
        & $WriteUninstallValues $HklmUninstall
        $WroteHklm = $true
        if ((Test-IsAdmin) -and ($UserSid -match '^S-1-5-21-')) {
            $SubKeyPath = "SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Halfcut"
            $RegKey = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey(
                $SubKeyPath,
                [Microsoft.Win32.RegistryKeyPermissionCheck]::ReadWriteSubTree,
                [System.Security.AccessControl.RegistryRights]::ChangePermissions -bor [System.Security.AccessControl.RegistryRights]::ReadPermissions)
            if ($RegKey) {
                try {
                    $Acl = $RegKey.GetAccessControl()
                    $Rule = New-Object System.Security.AccessControl.RegistryAccessRule(
                        (New-Object System.Security.Principal.SecurityIdentifier($UserSid)),
                        [System.Security.AccessControl.RegistryRights]::FullControl,
                        [System.Security.AccessControl.InheritanceFlags]::ContainerInherit,
                        [System.Security.AccessControl.PropagationFlags]::None,
                        [System.Security.AccessControl.AccessControlType]::Allow)
                    $Acl.SetAccessRule($Rule)
                    $RegKey.SetAccessControl($Acl)
                } finally {
                    $RegKey.Dispose()
                }
            }
        }
    } catch {}

    if ($WroteHklm) {
        if (Test-Path -LiteralPath $HkcuUninstall) {
            Remove-Item -LiteralPath $HkcuUninstall -Recurse -Force -ErrorAction SilentlyContinue
        }
    } else {
        try { & $WriteUninstallValues $HkcuUninstall } catch {}
    }
}

function Sync-HalfcutWinUserLanguageList {
    $ClsidStr = "{7A4C5E10-9B31-4F2D-A862-1148616C6601}"
    $ProfileGuid = "{7A4C5E10-9B31-4F2D-A862-1148616C6602}"
    $NewTip = "0411:$ClsidStr$ProfileGuid"
    $HalfcutTipRegex = '^0411:\{7A4C5E10-9B31-4F2D-A862-[0-9A-Fa-f]{12}\}\{7A4C5E10-9B31-4F2D-A862-1148616C6602\}$'

    Add-Type -Namespace HalfcutWin32 -Name InputDll -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("input.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern bool InstallLayoutOrTip(string psz, uint dwFlags);
[System.Runtime.InteropServices.DllImport("input.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern bool SetDefaultLayoutOrTip(string psz, uint dwFlags);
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
        [void][HalfcutWin32.InputDll]::SetDefaultLayoutOrTip($NewTip, 0)
    } catch {}
}

function Repair-HalfcutDirectoryCase([string]$TargetPath) {
    if ([string]::IsNullOrWhiteSpace($TargetPath)) { return }
    try {
        $Full = [IO.Path]::GetFullPath($TargetPath).TrimEnd('\', '/')
        $Parent = Split-Path -Parent $Full
        $DesiredLeaf = Split-Path -Leaf $Full
        if ([string]::IsNullOrWhiteSpace($Parent) -or [string]::IsNullOrWhiteSpace($DesiredLeaf)) { return }
        if (-not (Test-Path -LiteralPath $Parent)) { return }
        $ParentInfo = New-Object System.IO.DirectoryInfo($Parent)
        $Matches = @($ParentInfo.GetDirectories($DesiredLeaf))
        if ($Matches.Count -eq 1 -and $Matches[0].Name -cne $DesiredLeaf) {
            $ActualName = $Matches[0].Name
            $ActualPath = $Matches[0].FullName
            $TmpPath = Join-Path $Parent ($DesiredLeaf + ".__case_tmp_" + [Guid]::NewGuid().ToString("N").Substring(0, 6))
            [System.IO.Directory]::Move($ActualPath, $TmpPath)
            try {
                [System.IO.Directory]::Move($TmpPath, $Full)
                Write-Host "[Halfcut] Normalized directory case: $ActualName -> $DesiredLeaf"
            } catch {
                try { [System.IO.Directory]::Move($TmpPath, $ActualPath) } catch {}
            }
        }
    } catch {}
}

function Start-HalfcutUserSession([string]$Root, [bool]$ConfigureAutoStart, [bool]$OpenSettingsAfter) {
    if ($env:LOCALAPPDATA) {
        Repair-HalfcutDirectoryCase -TargetPath (Join-Path $env:LOCALAPPDATA "halfcut")
    }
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

    # Sync Halfcut's permanent CLSID into Windows 10/11's Win + Space user language list and
    # refresh the active MSCTF session profile inside the interactive user desktop session.
    $SlotTxt = Join-Path $Root "current_slot.txt"
    if (Test-Path $SlotTxt) {
        $ActiveSlot = (Get-Content -Raw $SlotTxt).Trim()
        $LoaderDll = Join-Path $Root "tsf\halfcut_tsf_loader.dll"
        $RegTargetDll = if (Test-Path $LoaderDll) {
            $LoaderDll
        } else {
            Join-Path $Root "tsf\$ActiveSlot\halfcut_win_tsf.dll"
        }
        Sync-HalfcutWinUserLanguageList
        $Sys32Regsvr32 = Join-Path $env:SystemRoot "System32\regsvr32.exe"
        if (-not (Test-Path -LiteralPath $Sys32Regsvr32)) { $Sys32Regsvr32 = "regsvr32.exe" }
        $Wow64Regsvr32 = Join-Path $env:SystemRoot "SysWOW64\regsvr32.exe"
        if (Test-Path $RegTargetDll) {
            try {
                Start-Process -FilePath $Sys32Regsvr32 -ArgumentList @("/s", "/n", "/i:refresh", "`"$RegTargetDll`"") -Wait | Out-Null
            } catch {}
        }
        $X86LoaderDll = Join-Path $Root "tsf\x86\halfcut_tsf_loader.dll"
        if ((Test-Path -LiteralPath $X86LoaderDll) -and (Test-Path -LiteralPath $Wow64Regsvr32)) {
            try {
                Start-Process -FilePath $Wow64Regsvr32 -ArgumentList @("/s", "/n", "/i:refresh", "`"$X86LoaderDll`"") -Wait | Out-Null
            } catch {}
        }
        if (-not $Silent) {
            $LegacyMonolithicApps = @()
            $HotLoaderApps = @()
            foreach ($P in Get-Process -ErrorAction SilentlyContinue) {
                try {
                    $HasLoader = $false
                    $HasLegacyOld = $false
                    foreach ($Mod in $P.Modules) {
                        if ($Mod.ModuleName -ieq "halfcut_tsf_loader.dll") {
                            $HasLoader = $true
                        } elseif ($Mod.ModuleName -ieq "halfcut_win_tsf.dll" -and $Mod.FileName -notlike "*\$ActiveSlot\*") {
                            $HasLegacyOld = $true
                        }
                    }
                    if ($HasLoader) {
                        $HotLoaderApps += $P.ProcessName
                    } elseif ($HasLegacyOld) {
                        $LegacyMonolithicApps += $P.ProcessName
                    }
                } catch {}
            }
            $UniqueLoader = @($HotLoaderApps | Sort-Object -Unique)
            if ($UniqueLoader.Count -gt 0) {
                Write-Host "[Halfcut] Hot-reload loader active in: $($UniqueLoader -join ', ') (auto-switches to $ActiveSlot on focus)"
            }
            $UniqueLegacy = @($LegacyMonolithicApps | Where-Object { $_ -notin @("explorer", "SearchHost") } | Sort-Object -Unique)
            if ($UniqueLegacy.Count -gt 0) {
                Write-Host "[Halfcut] One-time restart needed for apps still holding pre-0.1.10 monolithic TSF DLL: $($UniqueLegacy -join ', ')"
            }
        }
    }

    if ($OpenSettingsAfter) {
        $SettingsExe = Join-Path $Root "bin\halfcut_settings.exe"
        if (Test-Path -LiteralPath $SettingsExe) {
            Start-Process -FilePath $SettingsExe -WorkingDirectory $Root | Out-Null
        }
    }

    Write-Host "[Halfcut] halfcutd is now running in the Windows System Tray (press Win + Space to select 'Halfcut Japanese IME')."
}

$ResolvedSourceDir = (Resolve-Path $SourceDir).ProviderPath
$IsAdminNow = Test-IsAdmin
$ZeroUacFastPath = (-not $IsAdminNow) -and (Test-CanZeroUacUpdate -Root $InstallRoot)

if (-not $IsAdminNow -and -not $ZeroUacFastPath) {
    if ($SelfElevate) {
        $CallerSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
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
                foreach ($B in @(
                    "halfcut_tsf_loader.dll",
                    "halfcut_win_tsf.dll",
                    "halfcutd.exe",
                    "halfcut.exe",
                    "halfcut_settings.exe",
                    "halfcut_ui_host.exe",
                    "Microsoft.WindowsAppRuntime.Bootstrap.dll",
                    "resources.pri"
                )) {
                    $BSrc = Join-Path $PreBin $B
                    if (Test-Path $BSrc) {
                        Copy-Item -Force $BSrc (Join-Path $TempBin $B)
                    }
                }
                $PreBinX86 = Join-Path $PreBin "x86"
                if (Test-Path -LiteralPath $PreBinX86) {
                    $TempBinX86 = Join-Path $TempBin "x86"
                    foreach ($Bx in @("halfcut_tsf_loader.dll", "halfcut_win_tsf.dll")) {
                        $BxSrc = Join-Path $PreBinX86 $Bx
                        if (Test-Path -LiteralPath $BxSrc) {
                            if (-not (Test-Path -LiteralPath $TempBinX86)) {
                                New-Item -ItemType Directory -Force -Path $TempBinX86 | Out-Null
                            }
                            Copy-Item -Force $BxSrc (Join-Path $TempBinX86 $Bx)
                        }
                    }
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
                foreach ($S in @("install.ps1", "update.ps1", "uninstall.ps1", "get-halfcut.ps1", "install.cmd", "update.cmd", "uninstall.cmd", "halfcut.ico")) {
                    $SP = Join-Path $ScriptDir $S
                    if (-not (Test-Path $SP)) {
                        $SP = Join-Path $ResolvedSourceDir $S
                    }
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
                "-GrantUserSid", "`"$CallerSid`"",
                "-DeferUserStartup"
            )
            if ($NoAutoStart) {
                $ArgList += "-NoAutoStart"
            }
            if ($Silent) {
                $ArgList += "-Silent"
            }
            if ($SkipRuntimeBootstrap) {
                $ArgList += "-SkipRuntimeBootstrap"
            }
            $WinStyle = if ($Silent) { "Hidden" } else { "Normal" }
            $ElevatedProc = Start-Process -FilePath "powershell.exe" -Verb RunAs -WindowStyle $WinStyle -ArgumentList $ArgList -Wait -PassThru
            if ($ElevatedProc.ExitCode -eq 0) {
                Write-Host "[Halfcut] Installed Halfcut Japanese IME under $InstallRoot"
                Start-HalfcutUserSession -Root $InstallRoot -ConfigureAutoStart (-not $NoAutoStart) -OpenSettingsAfter ([bool]$ReopenSettings)
            }
            exit $ElevatedProc.ExitCode
        } finally {
            if ($TempStage -and (Test-Path $TempStage)) {
                Remove-Item -Recurse -Force $TempStage -ErrorAction SilentlyContinue
            }
        }
    }
    Write-Error "Administrator privileges are required for initial Halfcut TSF registration under HKLM and Program Files. Re-run in an elevated PowerShell or pass -SelfElevate."
    exit 1
}

if ($ZeroUacFastPath) {
    $ZeroUacX86Ready = Test-X86LoaderRegistered -Root $InstallRoot
    if ($ZeroUacX86Ready) {
        Write-Host "[Halfcut] Zero-UAC fast-path update active (x64 + x86 WOW64 TSF loaders registered & $InstallRoot writable)."
    } else {
        Write-Host "[Halfcut] Zero-UAC fast-path update active (permanent TSF loader registered & $InstallRoot writable)."
    }
}

$BinSrc = Resolve-BinaryDir $ResolvedSourceDir
$ModelSrc = Resolve-ModelDir $ResolvedSourceDir

$Version = "0.1.20"
$PrimaryArchSubdir = "x64"
$ManifestFile = Join-Path $ResolvedSourceDir "manifest.json"
if (Test-Path $ManifestFile) {
    try {
        $M = Get-Content -Raw $ManifestFile | ConvertFrom-Json
        if ($M.version) { $Version = [string]$M.version }
        if ($M.PSObject.Properties["arch"] -and ([string]$M.arch -ieq "arm64")) {
            $PrimaryArchSubdir = "arm64"
        } elseif ($M.PSObject.Properties["target"] -and ([string]$M.target -like "aarch64-*")) {
            $PrimaryArchSubdir = "arm64"
        }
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
$DestSlotPrimaryArchDir = Join-Path $DestSlotDir $PrimaryArchSubdir
$DestDllPrimaryArch = Join-Path $DestSlotPrimaryArchDir "halfcut_win_tsf.dll"

$X86DllSrc = Join-Path $BinSrc "x86\halfcut_win_tsf.dll"
$X86LoaderSrc = Join-Path $BinSrc "x86\halfcut_tsf_loader.dll"
$HasX86Bin = (Test-Path -LiteralPath $X86DllSrc) -and (Test-Path -LiteralPath $X86LoaderSrc)
$DestSlotX86Dir = Join-Path $DestSlotDir "x86"
$DestDllX86 = Join-Path $DestSlotX86Dir "halfcut_win_tsf.dll"
$DestTsfX86Dir = Join-Path $DestTsfRoot "x86"
$DestLoaderX86Dll = Join-Path $DestTsfX86Dir "halfcut_tsf_loader.dll"

# 1. Gracefully stop any running halfcutd.exe (flushing user ZBT delta) before replacing executables.
$ExistingCli = Join-Path $DestBin "halfcut.exe"
Stop-HalfcutDaemonAndUi -ExistingCli $ExistingCli -FallbackCli (Join-Path $BinSrc "halfcut.exe")

# Normalize legacy uppercase install/data directories (`Halfcut` -> `halfcut`) on NTFS when unlocked.
Repair-HalfcutDirectoryCase -TargetPath $InstallRoot
if ($env:LOCALAPPDATA) {
    Repair-HalfcutDirectoryCase -TargetPath (Join-Path $env:LOCALAPPDATA "halfcut")
}

# 2. Deploy executables, models, and side-by-side immutable TSF DLL slot (lock-safe for self-update).
New-Item -ItemType Directory -Force -Path $DestBin | Out-Null
New-Item -ItemType Directory -Force -Path $DestModels | Out-Null
New-Item -ItemType Directory -Force -Path $DestSlotDir | Out-Null
New-Item -ItemType Directory -Force -Path $DestSlotPrimaryArchDir | Out-Null

Copy-HalfcutFileLockSafe -Src (Join-Path $BinSrc "halfcutd.exe") -Dst (Join-Path $DestBin "halfcutd.exe")
Copy-HalfcutFileLockSafe -Src (Join-Path $BinSrc "halfcut.exe") -Dst (Join-Path $DestBin "halfcut.exe")
foreach ($WinUiAsset in @("halfcut_settings.exe", "halfcut_ui_host.exe", "Microsoft.WindowsAppRuntime.Bootstrap.dll", "resources.pri")) {
    $AssetSrc = Join-Path $BinSrc $WinUiAsset
    if (Test-Path $AssetSrc) {
        Copy-HalfcutFileLockSafe -Src $AssetSrc -Dst (Join-Path $DestBin $WinUiAsset)
    }
}
# Copy 64-bit TSF DLL into both tsf\<slot>\<arch>\ and flat tsf\<slot>\ so already-loaded v0.1.19 loaders can hot-swap.
Copy-HalfcutFileLockSafe -Src $DllSrc -Dst $DestDllPrimaryArch
Copy-HalfcutFileLockSafe -Src $DllSrc -Dst $DestDll

$LoaderSrc = Join-Path $BinSrc "halfcut_tsf_loader.dll"
$DestLoaderDll = Join-Path $DestTsfRoot "halfcut_tsf_loader.dll"
$RegTargetDll = $DestDll
if (Test-Path $LoaderSrc) {
    Copy-HalfcutFileLockSafe -Src $LoaderSrc -Dst $DestLoaderDll
    $RegTargetDll = $DestLoaderDll
}

if ($HasX86Bin) {
    New-Item -ItemType Directory -Force -Path $DestSlotX86Dir | Out-Null
    New-Item -ItemType Directory -Force -Path $DestTsfX86Dir | Out-Null
    Copy-HalfcutFileLockSafe -Src $X86DllSrc -Dst $DestDllX86
    Copy-HalfcutFileLockSafe -Src $X86LoaderSrc -Dst $DestLoaderX86Dll
    Write-Host "[Halfcut] Deployed 32-bit WOW64 TSF slot: $DestDllX86"
}

$ScriptRootPath = (Resolve-Path $PSScriptRoot).ProviderPath
foreach ($Helper in @("install.ps1", "update.ps1", "uninstall.ps1", "get-halfcut.ps1", "install.cmd", "update.cmd", "uninstall.cmd", "halfcut.ico")) {
    $HSrc = Join-Path $ResolvedSourceDir $Helper
    if (-not (Test-Path $HSrc)) {
        $HSrc = Join-Path $ScriptRootPath $Helper
    }
    if (-not (Test-Path $HSrc) -and $Helper -eq "halfcut.ico") {
        $HSrc = Join-Path $ScriptRootPath "winui3-settings\halfcut.ico"
    }
    if (Test-Path $HSrc) {
        $HDst = Join-Path $InstallRoot $Helper
        if ($HSrc -ine $HDst) {
            Copy-Item -Force $HSrc $HDst
        }
    }
}
if (Test-Path $ManifestFile) {
    $ManifestDst = Join-Path $InstallRoot "manifest.json"
    if ($ManifestFile -ine $ManifestDst) {
        Copy-Item -Force $ManifestFile $ManifestDst
    }
}

if ($ModelSrc) {
    $Assets = @(Get-ChildItem -Path $ModelSrc -File -ErrorAction SilentlyContinue | Where-Object {
        $_.Extension -in @(".hcpt", ".hcdict") -or $_.Name -eq "MOZC_DICT_LICENSE.txt"
    })
    foreach ($H in $Assets) {
        Copy-HalfcutFileLockSafe -Src $H.FullName -Dst (Join-Path $DestModels $H.Name)
    }
}

$SlotId | Set-Content -Encoding ASCII (Join-Path $InstallRoot "current_slot.txt")

# 3. Ensure Windows App Runtime 1.8 is present so WinUI 3 Settings & Input Overlay launch cleanly on fresh PCs.
Ensure-HalfcutWindowsAppRuntime -BinDir $DestBin -AllowDownload (-not $SkipRuntimeBootstrap)

# 4. When elevated (first install or migration), grant AppContainer Read+Execute ACLs AND grant the desktop
#    user Modify ACL on $InstallRoot so all subsequent updates execute with ZERO UAC prompts.
$EffectiveUserSid = if ($GrantUserSid -match '^S-1-5-21-') {
    $GrantUserSid
} else {
    $CurrentSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    if ($CurrentSid -match '^S-1-5-21-') { $CurrentSid } else { "" }
}

if ($IsAdminNow) {
    # Grant AppContainer SIDs Read+Execute ONLY (*S-1-15-2-1, *S-1-15-2-2) and grant Modify ONLY to the
    # installing user SID (never broad groups such as Users or Everyone).
    $IcaclsArgs = @(
        $InstallRoot,
        "/grant", "*S-1-15-2-1:(OI)(CI)(RX)",
        "/grant", "*S-1-15-2-2:(OI)(CI)(RX)"
    )
    if (-not [string]::IsNullOrWhiteSpace($EffectiveUserSid)) {
        $IcaclsArgs += @("/grant", "*${EffectiveUserSid}:(OI)(CI)(M)")
    }
    $IcaclsArgs += @("/T", "/Q")
    & icacls.exe @IcaclsArgs | Out-Null
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "[Halfcut] icacls exited with code $LASTEXITCODE while updating ACLs under $InstallRoot."
    }

    $Sys32Regsvr32 = Join-Path $env:SystemRoot "System32\regsvr32.exe"
    if (-not (Test-Path -LiteralPath $Sys32Regsvr32)) { $Sys32Regsvr32 = "regsvr32.exe" }
    $Wow64Regsvr32 = Join-Path $env:SystemRoot "SysWOW64\regsvr32.exe"

    # Register permanent Halfcut TSF proxy loader (`halfcut_tsf_loader.dll`) in HKLM (64-bit).
    $RegProc = Start-Process -FilePath $Sys32Regsvr32 -ArgumentList @("/s", "`"$RegTargetDll`"") -Wait -PassThru
    if ($RegProc.ExitCode -ne 0) {
        throw "regsvr32.exe failed with exit code $($RegProc.ExitCode) for $RegTargetDll"
    }

    # Register 32-bit WOW64 TSF proxy loader (`tsf\x86\halfcut_tsf_loader.dll`) in HKLM\SOFTWARE\WOW6432Node\Classes\CLSID.
    if ((Test-Path -LiteralPath $DestLoaderX86Dll) -and (Test-Path -LiteralPath $Wow64Regsvr32)) {
        $RegX86Proc = Start-Process -FilePath $Wow64Regsvr32 -ArgumentList @("/s", "`"$DestLoaderX86Dll`"") -Wait -PassThru
        if ($RegX86Proc.ExitCode -ne 0) {
            throw "SysWOW64\regsvr32.exe failed with exit code $($RegX86Proc.ExitCode) for $DestLoaderX86Dll"
        }
        Write-Host "[Halfcut] Registered 32-bit WOW64 TSF loader: $DestLoaderX86Dll"
    }
}

# 5. Register/update Start Menu shortcut and Windows 11 Installed Apps entry.
Register-HalfcutDesktopEntries -Root $InstallRoot -AppVersion $Version -UserSid $EffectiveUserSid

# 6. Opportunistically clean up unlocked older tsf\* slots and retired binary backups.
foreach ($OldLoader in Get-ChildItem -Path $DestTsfRoot -Filter "*.old-*" -File -ErrorAction SilentlyContinue) {
    Remove-Item -Force $OldLoader.FullName -ErrorAction SilentlyContinue
}
if (Test-Path -LiteralPath $DestTsfX86Dir) {
    foreach ($OldX86Loader in Get-ChildItem -Path $DestTsfX86Dir -Filter "*.old-*" -File -ErrorAction SilentlyContinue) {
        Remove-Item -Force $OldX86Loader.FullName -ErrorAction SilentlyContinue
    }
}
foreach ($OldBin in Get-ChildItem -Path $DestBin -Filter "*.old-*" -File -ErrorAction SilentlyContinue) {
    Remove-Item -Force $OldBin.FullName -ErrorAction SilentlyContinue
}
foreach ($Dir in Get-ChildItem -Path $DestTsfRoot -Directory -ErrorAction SilentlyContinue) {
    if ($Dir.Name -ne $SlotId -and $Dir.Name -ine "x86" -and $Dir.Name -ine "x64" -and $Dir.Name -ine "arm64") {
        Remove-Item -Recurse -Force $Dir.FullName -ErrorAction SilentlyContinue
    }
}

# 7. Configure user logon auto-start and launch halfcutd.exe in the Windows System Tray.
Write-Host "[Halfcut] Installed Halfcut Japanese IME (slot: $SlotId) under $InstallRoot"
if (-not $DeferUserStartup) {
    Start-HalfcutUserSession -Root $InstallRoot -ConfigureAutoStart (-not $NoAutoStart) -OpenSettingsAfter ([bool]$ReopenSettings)
}
