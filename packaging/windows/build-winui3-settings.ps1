[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$OutDir,
    [switch]$SkipSmokeTest
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$SrcDir = (Resolve-Path (Join-Path $PSScriptRoot "winui3-settings")).ProviderPath
$MainCpp = Join-Path $SrcDir "main.cpp"
$MainXaml = Join-Path $SrcDir "MainWindow.xaml"
$ResourceRc = Join-Path $SrcDir "resource.rc"
$ManifestPath = Join-Path $SrcDir "app.manifest"

$CacheRoot = Join-Path $env:LOCALAPPDATA "halfcut-build-cache\winappsdk-1.8"
New-Item -ItemType Directory -Force -Path $CacheRoot | Out-Null

$Pkgs = @(
    @{ Id = "microsoft.windowsappsdk.base"; Ver = "1.8.251216001" },
    @{ Id = "microsoft.windowsappsdk.foundation"; Ver = "1.8.260709000" },
    @{ Id = "microsoft.windowsappsdk.interactiveexperiences"; Ver = "1.8.260708001" },
    @{ Id = "microsoft.windowsappsdk.winui"; Ver = "1.8.260709004" },
    @{ Id = "microsoft.web.webview2"; Ver = "1.0.3179.45" }
)

foreach ($P in $Pkgs) {
    $Dest = Join-Path $CacheRoot $P.Id
    $Marker = Join-Path $Dest ".extracted"
    if (-not (Test-Path $Marker)) {
        if (Test-Path $Dest) { Remove-Item -Recurse -Force $Dest }
        New-Item -ItemType Directory -Force -Path $Dest | Out-Null
        $Zip = Join-Path $CacheRoot "$($P.Id).zip"
        $Url = "https://api.nuget.org/v3-flatcontainer/$($P.Id)/$($P.Ver)/$($P.Id).$($P.Ver).nupkg"
        Write-Host "[Halfcut WinUI3] Downloading $($P.Id) $($P.Ver)..."
        & curl.exe -sSL $Url -o $Zip
        if ($LASTEXITCODE -ne 0) { throw "Failed to download $Url" }
        & tar.exe -xf $Zip -C $Dest
        if ($LASTEXITCODE -ne 0) { throw "Failed to extract $Zip" }
        Remove-Item -Force $Zip
        Set-Content -Path $Marker -Value "ok"
    }
}

# Locate cppwinrt.exe and mt.exe from Windows 10/11 SDK
$KitsBinRoot = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
$SdkVerDir = Get-ChildItem -Path $KitsBinRoot -Directory |
    Where-Object { $_.Name -match '^10\.0\.\d+\.0$' -and (Test-Path (Join-Path $_.FullName "x64\cppwinrt.exe")) } |
    Sort-Object Name -Descending |
    Select-Object -First 1
if (-not $SdkVerDir) {
    throw "Windows 10/11 SDK (cppwinrt.exe) not found under '$KitsBinRoot'."
}
$CppWinRt = Join-Path $SdkVerDir.FullName "x64\cppwinrt.exe"

$GenOut = Join-Path $CacheRoot "cppwinrt_gen"
if (-not (Test-Path (Join-Path $GenOut "winrt\Microsoft.UI.Xaml.Controls.h"))) {
    Write-Host "[Halfcut WinUI3] Generating C++/WinRT projections ($($SdkVerDir.Name))..."
    New-Item -ItemType Directory -Force -Path $GenOut | Out-Null
    $WvWinmd = (Get-ChildItem -Recurse (Join-Path $CacheRoot "microsoft.web.webview2") -Filter "Microsoft.Web.WebView2.Core.winmd" | Select-Object -First 1).FullName
    & $CppWinRt `
        -input $SdkVerDir.Name `
        -input "$CacheRoot\microsoft.windowsappsdk.foundation\metadata" `
        -input "$CacheRoot\microsoft.windowsappsdk.interactiveexperiences\metadata\10.0.18362.0" `
        -input "$CacheRoot\microsoft.windowsappsdk.winui\metadata" `
        -input $WvWinmd `
        -output $GenOut
    if ($LASTEXITCODE -ne 0) { throw "cppwinrt.exe failed with exit code $LASTEXITCODE" }
}

# Locate MSVC vcvars64.bat via vswhere
$VsWhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$VsPath = $null
if (Test-Path $VsWhere) {
    $VsPath = (& $VsWhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath | Select-Object -First 1)
}
if (-not $VsPath) {
    $VsPath = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\2022\BuildTools"
}
$VcVars = Join-Path $VsPath "VC\Auxiliary\Build\vcvars64.bat"
if (-not (Test-Path $VcVars)) {
    throw "MSVC vcvars64.bat not found at '$VcVars'."
}

$IcoGenScript = Join-Path $PSScriptRoot "gen-halfcut-ico.ps1"
$CachedIco = Join-Path $CacheRoot "halfcut.ico"
if (-not (Test-Path $CachedIco)) {
    & $IcoGenScript -OutPath $CachedIco
}

# Compile in a local Windows %TEMP% directory (avoiding cmd.exe UNC working-directory warnings)
$BuildTmp = Join-Path ([IO.Path]::GetTempPath()) "halfcut-winui3-build"
New-Item -ItemType Directory -Force -Path $BuildTmp | Out-Null
Copy-Item -Force $MainCpp (Join-Path $BuildTmp "main.cpp")
Copy-Item -Force $MainXaml (Join-Path $BuildTmp "MainWindow.xaml")
Copy-Item -Force $ResourceRc (Join-Path $BuildTmp "resource.rc")
Copy-Item -Force $ManifestPath (Join-Path $BuildTmp "app.manifest")
Copy-Item -Force $CachedIco (Join-Path $BuildTmp "halfcut.ico")

$BuiltExe = Join-Path $BuildTmp "halfcut_settings.exe"
$BootstrapDll = Join-Path $CacheRoot "microsoft.windowsappsdk.foundation\runtimes\win-x64\native\Microsoft.WindowsAppRuntime.Bootstrap.dll"
$BootstrapLib = Join-Path $CacheRoot "microsoft.windowsappsdk.foundation\lib\native\x64\Microsoft.WindowsAppRuntime.Bootstrap.lib"
$ControlsPri = Join-Path $CacheRoot "microsoft.windowsappsdk.winui\runtimes-framework\win-x64\native\Microsoft.UI.Xaml.Controls.pri"

$BatContent = @"
@echo off
call "$VcVars" >nul
if errorlevel 1 exit /b 1
rc.exe /nologo /fo "$BuildTmp\resource.res" "$BuildTmp\resource.rc"
if errorlevel 1 exit /b 1
cl.exe /nologo /std:c++20 /EHsc /utf-8 /O2 /W3 /bigobj ^
  /I"$GenOut" ^
  /I"$CacheRoot\microsoft.windowsappsdk.foundation\include" ^
  /I"$CacheRoot\microsoft.windowsappsdk.interactiveexperiences\include" ^
  /I"$CacheRoot\microsoft.windowsappsdk.winui\include" ^
  "$BuildTmp\main.cpp" ^
  /Fe:"$BuiltExe" ^
  /Fo:"$BuildTmp\main.obj" ^
  /link /SUBSYSTEM:WINDOWS /MANIFEST:EMBED /MANIFESTINPUT:"$BuildTmp\app.manifest" ^
  "$BuildTmp\resource.res" "$BootstrapLib" WindowsApp.lib ws2_32.lib winhttp.lib user32.lib gdi32.lib shell32.lib comdlg32.lib advapi32.lib
"@
$BatPath = Join-Path $BuildTmp "compile_winui3.bat"
Set-Content -Encoding ASCII -Path $BatPath -Value $BatContent

Write-Host "[Halfcut WinUI3] Compiling native WinUI 3 HalfcutSettings (halfcut_settings.exe)..."
Push-Location $BuildTmp
try {
    & cmd.exe /c "`"$BatPath`""
    if ($LASTEXITCODE -ne 0) {
        throw "WinUI 3 C++/WinRT compilation failed with exit code $LASTEXITCODE"
    }
    Copy-Item -Force $BootstrapDll (Join-Path $BuildTmp "Microsoft.WindowsAppRuntime.Bootstrap.dll")
    Copy-Item -Force $ControlsPri (Join-Path $BuildTmp "resources.pri")

    if (-not $SkipSmokeTest) {
        $SmokeOut = & $BuiltExe --smoke-test 2>&1 | Out-String
        if ($LASTEXITCODE -ne 0 -or $SmokeOut -notmatch "HALFCUT_WINUI3_XAML_VERIFIED") {
            throw "WinUI 3 XAML runtime verification failed (exit=$LASTEXITCODE): $SmokeOut"
        }
        Write-Host "[Halfcut WinUI3] Verified live WinUI 3 XAML tree & Windows App Runtime bootstrap."
    }
} finally {
    Pop-Location
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
Copy-Item -Force $BuiltExe (Join-Path $OutDir "halfcut_settings.exe")
Copy-Item -Force $CachedIco (Join-Path $OutDir "halfcut.ico")
Copy-Item -Force $BootstrapDll (Join-Path $OutDir "Microsoft.WindowsAppRuntime.Bootstrap.dll")
Copy-Item -Force $ControlsPri (Join-Path $OutDir "resources.pri")
