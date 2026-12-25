[CmdletBinding()]
param(
    [string]$InstallRoot = "$env:ProgramFiles\halfcut",
    [switch]$PurgeUserData,
    [switch]$Interactive,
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

function Remove-HalfcutUserSessionArtifacts {
    $HalfcutTipRegex = '^0411:\{7A4C5E10-9B31-4F2D-A862-[0-9A-Fa-f]{12}\}\{7A4C5E10-9B31-4F2D-A862-1148616C6602\}$'
    Add-Type -Namespace HalfcutWin32 -Name InputDllUninstall -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("input.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern bool InstallLayoutOrTip(string psz, uint dwFlags);
"@ -ErrorAction SilentlyContinue

    $ToRemove = @()
    try {
        $LangList = Get-WinUserLanguageList
        $Changed = $false
        foreach ($Lang in $LangList) {
            if ($Lang.LanguageTag -like "ja*") {
                $Keep = New-Object System.Collections.Generic.List[string]
                foreach ($Tip in @($Lang.InputMethodTips)) {
                    if ($Tip -match $HalfcutTipRegex) {
                        $ToRemove += $Tip
                        $Changed = $true
                    } else {
                        $Keep.Add($Tip)
                    }
                }
                if ($Changed) {
                    $Lang.InputMethodTips.Clear()
                    foreach ($K in $Keep) { [void]$Lang.InputMethodTips.Add($K) }
                }
            }
        }
        if ($Changed) {
            Set-WinUserLanguageList -LanguageList $LangList -Force -WarningAction SilentlyContinue
        }
    } catch {}

    foreach ($Tip in ($ToRemove | Select-Object -Unique)) {
        try { [void][HalfcutWin32.InputDllUninstall]::InstallLayoutOrTip($Tip, 1) } catch {}
    }

    $RunKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
    if (Test-Path $RunKey) {
        Remove-ItemProperty -Path $RunKey -Name "HalfcutDaemon" -ErrorAction SilentlyContinue
    }

    $ShortcutLeaf = [regex]::Unescape('Halfcut \u306E\u8A2D\u5B9A.lnk')
    if ($env:APPDATA) {
        $UserLnk = Join-Path $env:APPDATA ("Microsoft\Windows\Start Menu\Programs\" + $ShortcutLeaf)
        if (Test-Path -LiteralPath $UserLnk) {
            Remove-Item -LiteralPath $UserLnk -Force -ErrorAction SilentlyContinue
        }
    }

    $HkcuUninstall = "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Halfcut"
    if (Test-Path -LiteralPath $HkcuUninstall) {
        Remove-Item -LiteralPath $HkcuUninstall -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# Ask about keeping/deleting personal dictionary & ZBT data BEFORE UAC elevation so %LOCALAPPDATA% belongs to the desktop user.
if ($Interactive -and -not $Silent -and -not $PurgeUserData) {
    $UserDataDirCheck = if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA "halfcut" } else { "" }
    if (-not [string]::IsNullOrWhiteSpace($UserDataDirCheck) -and (Test-Path -LiteralPath $UserDataDirCheck)) {
        try {
            Add-Type -AssemblyName System.Windows.Forms
            $ConfirmBody = [regex]::Unescape('Halfcut Japanese IME \u3092\u30A2\u30F3\u30A4\u30F3\u30B9\u30C8\u30FC\u30EB\u3057\u307E\u3059\u304B\uFF1F')
            $ConfirmTitle = [regex]::Unescape('Halfcut Japanese IME \u306E\u30A2\u30F3\u30A4\u30F3\u30B9\u30C8\u30FC\u30EB')
            $Confirm = [System.Windows.Forms.MessageBox]::Show(
                $ConfirmBody,
                $ConfirmTitle,
                [System.Windows.Forms.MessageBoxButtons]::OKCancel,
                [System.Windows.Forms.MessageBoxIcon]::Question)
            if ($Confirm -ne [System.Windows.Forms.DialogResult]::OK) {
                exit 0
            }
            $PurgeBody = [regex]::Unescape('\u30E6\u30FC\u30B6\u30FC\u8F9E\u66F8 (user_lexicon.tsv) \u304A\u3088\u3073\u5B66\u7FD2\u30C7\u30FC\u30BF (user_zbt.hczbt) \u3082\u524A\u9664\u3057\u307E\u3059\u304B\uFF1F\n\n\u30FB\u300C\u306F\u3044\u300D: \u5B66\u7FD2\u30C7\u30FC\u30BF\u3082\u542B\u3081\u3066\u524A\u9664\n\u30FB\u300C\u3044\u3044\u3048\u300D: \u5B66\u7FD2\u30C7\u30FC\u30BF\u3092\u4FDD\u6301 (\u518D\u30A4\u30F3\u30B9\u30C8\u30FC\u30EB\u6642\u306B\u5F15\u304D\u7D99\u304E)')
            $PurgeTitle = [regex]::Unescape('Halfcut \u30E6\u30FC\u30B6\u30FC\u30C7\u30FC\u30BF\u306E\u4FDD\u6301\u78BA\u8A8D')
            $PurgeAns = [System.Windows.Forms.MessageBox]::Show(
                $PurgeBody,
                $PurgeTitle,
                [System.Windows.Forms.MessageBoxButtons]::YesNo,
                [System.Windows.Forms.MessageBoxIcon]::Question,
                [System.Windows.Forms.MessageBoxDefaultButton]::Button2)
            if ($PurgeAns -eq [System.Windows.Forms.DialogResult]::Yes) {
                $PurgeUserData = $true
            }
        } catch {}
    }
}

if (-not (Test-IsAdmin)) {
    if ($SelfElevate) {
        Remove-HalfcutUserSessionArtifacts
        if ($PurgeUserData -and $env:LOCALAPPDATA) {
            $UserDirPre = Join-Path $env:LOCALAPPDATA "halfcut"
            $CliPre = Join-Path $InstallRoot "bin\halfcut.exe"
            if (Test-Path $CliPre) {
                try { & $CliPre daemon-stop | Out-Null } catch {}
            }
            Get-Process -Name "halfcutd" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
            if (Test-Path -LiteralPath $UserDirPre) {
                Remove-Item -LiteralPath $UserDirPre -Recurse -Force -ErrorAction SilentlyContinue
            }
        }

        # Copy uninstall.ps1 to %TEMP% before elevating so removing $InstallRoot never locks its own script folder.
        $TempScript = Join-Path ([IO.Path]::GetTempPath()) ("halfcut-uninstall-" + [Guid]::NewGuid().ToString("N").Substring(0, 8) + ".ps1")
        Copy-Item -LiteralPath $PSCommandPath -Destination $TempScript -Force
        try {
            $ArgList = @(
                "-NoProfile",
                "-ExecutionPolicy", "Bypass",
                "-File", "`"$TempScript`"",
                "-InstallRoot", "`"$InstallRoot`""
            )
            if ($PurgeUserData) { $ArgList += "-PurgeUserData" }
            if ($Silent) { $ArgList += "-Silent" }
            $WinStyle = if ($Silent -or $Interactive) { "Hidden" } else { "Normal" }
            $ElevatedProc = Start-Process -FilePath "powershell.exe" -Verb RunAs -WindowStyle $WinStyle -ArgumentList $ArgList -Wait -PassThru
            Remove-HalfcutUserSessionArtifacts
            exit $ElevatedProc.ExitCode
        } finally {
            Remove-Item -LiteralPath $TempScript -Force -ErrorAction SilentlyContinue
        }
    }
    Write-Error "Administrator privileges are required to unregister Halfcut TSF from HKLM. Re-run elevated or pass -SelfElevate."
    exit 1
}

# 1. Stop halfcutd.exe, halfcut_settings.exe, and halfcut_ui_host.exe gracefully.
$CliExe = Join-Path $InstallRoot "bin\halfcut.exe"
if ((Test-Path -LiteralPath $CliExe) -and (Get-Process -Name "halfcutd" -ErrorAction SilentlyContinue)) {
    try { & $CliExe daemon-stop 2>$null | Out-Null } catch {}
    if (Get-Process -Name "halfcutd" -ErrorAction SilentlyContinue) {
        try { & $CliExe daemon-stop --daemon "127.0.0.1:41919" 2>$null | Out-Null } catch {}
    }
}
Start-Sleep -Milliseconds 150
Get-Process -Name "halfcut_settings" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Get-Process -Name "halfcut_ui_host" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Get-Process -Name "halfcutd" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

Remove-HalfcutUserSessionArtifacts

# 2. Remove Start Menu shortcut and Windows Installed Apps HKLM entry.
$ShortcutLeafAdmin = [regex]::Unescape('Halfcut \u306E\u8A2D\u5B9A.lnk')
$CommonLnk = Join-Path $env:ProgramData ("Microsoft\Windows\Start Menu\Programs\" + $ShortcutLeafAdmin)
if (Test-Path -LiteralPath $CommonLnk) {
    Remove-Item -LiteralPath $CommonLnk -Force -ErrorAction SilentlyContinue
}
$HklmUninstall = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Halfcut"
if (Test-Path -LiteralPath $HklmUninstall) {
    Remove-Item -LiteralPath $HklmUninstall -Recurse -Force -ErrorAction SilentlyContinue
}

# 3. Unregister 64-bit and 32-bit (WOW64) TSF loaders and all TSF DLL slots via regsvr32 /u /s.
$Sys32Regsvr32 = Join-Path $env:SystemRoot "System32\regsvr32.exe"
if (-not (Test-Path -LiteralPath $Sys32Regsvr32)) { $Sys32Regsvr32 = "regsvr32.exe" }
$Wow64Regsvr32 = Join-Path $env:SystemRoot "SysWOW64\regsvr32.exe"
$TsfRoot = Join-Path $InstallRoot "tsf"
if (Test-Path $TsfRoot) {
    $LoaderDll = Join-Path $TsfRoot "halfcut_tsf_loader.dll"
    if (Test-Path $LoaderDll) {
        Start-Process -FilePath $Sys32Regsvr32 -ArgumentList @("/u", "/s", "`"$LoaderDll`"") -Wait | Out-Null
    }
    $X86LoaderDll = Join-Path $TsfRoot "x86\halfcut_tsf_loader.dll"
    if ((Test-Path -LiteralPath $X86LoaderDll) -and (Test-Path -LiteralPath $Wow64Regsvr32)) {
        Start-Process -FilePath $Wow64Regsvr32 -ArgumentList @("/u", "/s", "`"$X86LoaderDll`"") -Wait | Out-Null
    }
    foreach ($Dll in Get-ChildItem -Path $TsfRoot -Filter "halfcut_win_tsf.dll" -Recurse -File -ErrorAction SilentlyContinue) {
        $RegExe = if (($Dll.FullName -match '\\x86\\') -and (Test-Path -LiteralPath $Wow64Regsvr32)) {
            $Wow64Regsvr32
        } else {
            $Sys32Regsvr32
        }
        Start-Process -FilePath $RegExe -ArgumentList @("/u", "/s", "`"$($Dll.FullName)`"") -Wait | Out-Null
    }
}
$FlatDll = Join-Path $InstallRoot "bin\halfcut_win_tsf.dll"
if (Test-Path $FlatDll) {
    Start-Process -FilePath $Sys32Regsvr32 -ArgumentList @("/u", "/s", "`"$FlatDll`"") -Wait | Out-Null
}

# 4. Remove files; if any TSF DLL is still mapped inside open GUI processes, schedule cleanup on reboot.
if (Test-Path $InstallRoot) {
    Remove-Item -Recurse -Force $InstallRoot -ErrorAction SilentlyContinue
}

if (Test-Path $InstallRoot) {
    Add-Type -Namespace HalfcutWin32 -Name NativeMove -MemberDefinition @"
[System.Runtime.InteropServices.DllImport("kernel32.dll", SetLastError = true, CharSet = System.Runtime.InteropServices.CharSet.Unicode)]
public static extern bool MoveFileExW(string lpExistingFileName, string lpNewFileName, int dwFlags);
"@ -ErrorAction SilentlyContinue

    $MOVEFILE_DELAY_UNTIL_REBOOT = 0x4
    foreach ($Remaining in Get-ChildItem -Path $InstallRoot -Recurse -Force -ErrorAction SilentlyContinue | Sort-Object { $_.FullName.Length } -Descending) {
        [void][HalfcutWin32.NativeMove]::MoveFileExW($Remaining.FullName, $null, $MOVEFILE_DELAY_UNTIL_REBOOT)
    }
    [void][HalfcutWin32.NativeMove]::MoveFileExW($InstallRoot, $null, $MOVEFILE_DELAY_UNTIL_REBOOT)
    Write-Host "[Halfcut] Halfcut TSF has been unregistered. Remaining in-use TSF DLL files are scheduled for automatic deletion on next reboot."
} else {
    Write-Host "[Halfcut] Uninstalled Halfcut cleanly from $InstallRoot."
}

if ($PurgeUserData -and $env:LOCALAPPDATA) {
    $UserDataDir = Join-Path $env:LOCALAPPDATA "halfcut"
    if (Test-Path $UserDataDir) {
        Remove-Item -Recurse -Force $UserDataDir -ErrorAction SilentlyContinue
        Write-Host "[Halfcut] Removed user dictionary & ZBT data under $UserDataDir."
    }
}
