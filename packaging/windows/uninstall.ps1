[CmdletBinding()]
param(
    [string]$InstallRoot = "$env:ProgramFiles\halfcut",
    [switch]$PurgeUserData,
    [switch]$SelfElevate
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Test-IsAdmin {
    $Identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $Principal = New-Object Security.Principal.WindowsPrincipal($Identity)
    return $Principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Remove-HalfcutWinUserLanguageList {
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
}

if (-not (Test-IsAdmin)) {
    if ($SelfElevate) {
        Remove-HalfcutWinUserLanguageList
        $ArgList = @(
            "-NoProfile",
            "-ExecutionPolicy", "Bypass",
            "-File", "`"$PSCommandPath`"",
            "-InstallRoot", "`"$InstallRoot`""
        )
        if ($PurgeUserData) {
            $ArgList += "-PurgeUserData"
        }
        $ElevatedProc = Start-Process -FilePath "powershell.exe" -Verb RunAs -ArgumentList $ArgList -Wait -PassThru
        Remove-HalfcutWinUserLanguageList
        exit $ElevatedProc.ExitCode
    }
    Write-Error "Administrator privileges are required to unregister Halfcut TSF from HKLM. Re-run elevated or pass -SelfElevate."
    exit 1
}

# 1. Stop halfcutd.exe gracefully (saving user ZBT delta) and remove logon auto-start.
$CliExe = Join-Path $InstallRoot "bin\halfcut.exe"
if (Test-Path $CliExe) {
    try { & $CliExe daemon-stop | Out-Null } catch {}
}
Start-Sleep -Milliseconds 150
Get-Process -Name "halfcut_settings" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Get-Process -Name "halfcut_ui_host" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Get-Process -Name "halfcutd" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

Remove-HalfcutWinUserLanguageList

# 2. Unregister TSF loader and all TSF DLL slots via regsvr32 /u /s.
$TsfRoot = Join-Path $InstallRoot "tsf"
if (Test-Path $TsfRoot) {
    $LoaderDll = Join-Path $TsfRoot "halfcut_tsf_loader.dll"
    if (Test-Path $LoaderDll) {
        Start-Process -FilePath "regsvr32.exe" -ArgumentList @("/u", "/s", "`"$LoaderDll`"") -Wait | Out-Null
    }
    foreach ($Dll in Get-ChildItem -Path $TsfRoot -Filter "halfcut_win_tsf.dll" -Recurse -File -ErrorAction SilentlyContinue) {
        Start-Process -FilePath "regsvr32.exe" -ArgumentList @("/u", "/s", "`"$($Dll.FullName)`"") -Wait | Out-Null
    }
}
$FlatDll = Join-Path $InstallRoot "bin\halfcut_win_tsf.dll"
if (Test-Path $FlatDll) {
    Start-Process -FilePath "regsvr32.exe" -ArgumentList @("/u", "/s", "`"$FlatDll`"") -Wait | Out-Null
}

# 3. Remove files; if any TSF DLL is still mapped inside open GUI processes, schedule cleanup on reboot.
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

if ($PurgeUserData) {
    $UserDataDir = Join-Path $env:LOCALAPPDATA "halfcut"
    if (Test-Path $UserDataDir) {
        Remove-Item -Recurse -Force $UserDataDir -ErrorAction SilentlyContinue
        Write-Host "[Halfcut] Removed user ZBT data under $UserDataDir."
    }
}
