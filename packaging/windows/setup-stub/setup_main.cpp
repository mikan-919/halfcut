#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif

#include <windows.h>
#include <commctrl.h>
#include <bcrypt.h>
#include <shellapi.h>

#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <cwchar>
#include <string>
#include <thread>
#include <vector>

#if __has_include("setup_version.h")
#include "setup_version.h"
#endif
#ifndef HALFCUT_SETUP_VERSION_W
#define HALFCUT_SETUP_VERSION_W L"0.1.19"
#endif

namespace {

constexpr uint8_t kTrailerMagic[8] = {'H', 'C', 'S', 'E', 'T', 'U', 'P', '1'};
constexpr uint64_t kTrailerSize = 56;
constexpr int kBtnInstallAction = 1001;

struct PayloadTrailer {
    uint64_t zip_offset = 0;
    uint64_t zip_size = 0;
    uint8_t sha256[32] = {};
};

void WriteStdoutAscii(const std::string& text) {
    HANDLE hOut = GetStdHandle(STD_OUTPUT_HANDLE);
    if (hOut != nullptr && hOut != INVALID_HANDLE_VALUE) {
        DWORD written = 0;
        WriteFile(hOut, text.data(), static_cast<DWORD>(text.size()), &written, nullptr);
    }
}

std::string BytesToHexLower(const uint8_t* data, size_t len) {
    static constexpr char kHex[] = "0123456789abcdef";
    std::string out;
    out.reserve(len * 2);
    for (size_t i = 0; i < len; ++i) {
        out.push_back(kHex[(data[i] >> 4) & 0x0F]);
        out.push_back(kHex[data[i] & 0x0F]);
    }
    return out;
}

std::wstring GetSelfExePath() {
    std::vector<wchar_t> buf(32768, L'\0');
    DWORD n = GetModuleFileNameW(nullptr, buf.data(), static_cast<DWORD>(buf.size()));
    if (n == 0 || n >= buf.size()) {
        return L"";
    }
    return std::wstring(buf.data(), n);
}

bool ReadExactAt(HANDLE hFile, uint64_t offset, void* dst, DWORD len) {
    LARGE_INTEGER li{};
    li.QuadPart = static_cast<LONGLONG>(offset);
    if (!SetFilePointerEx(hFile, li, nullptr, FILE_BEGIN)) {
        return false;
    }
    uint8_t* p = static_cast<uint8_t*>(dst);
    DWORD rem = len;
    while (rem > 0) {
        DWORD got = 0;
        if (!ReadFile(hFile, p, rem, &got, nullptr) || got == 0) {
            return false;
        }
        p += got;
        rem -= got;
    }
    return true;
}

uint64_t ReadLeU64(const uint8_t* p) {
    uint64_t v = 0;
    for (int i = 0; i < 8; ++i) {
        v |= static_cast<uint64_t>(p[i]) << (i * 8);
    }
    return v;
}

bool InspectAndVerifyPayload(
    const std::wstring& exePath,
    PayloadTrailer& outTrailer,
    std::wstring& outErr) {
    HANDLE hFile = CreateFileW(
        exePath.c_str(),
        GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_DELETE,
        nullptr,
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);
    if (hFile == INVALID_HANDLE_VALUE) {
        outErr = L"インストーラー本体を開けませんでした。";
        return false;
    }

    LARGE_INTEGER fileSizeLi{};
    if (!GetFileSizeEx(hFile, &fileSizeLi) || fileSizeLi.QuadPart <= static_cast<LONGLONG>(kTrailerSize)) {
        CloseHandle(hFile);
        outErr = L"インストーラーのサイズが不正です。";
        return false;
    }
    const uint64_t fileSize = static_cast<uint64_t>(fileSizeLi.QuadPart);

    uint8_t rawTrailer[kTrailerSize] = {};
    if (!ReadExactAt(hFile, fileSize - kTrailerSize, rawTrailer, static_cast<DWORD>(kTrailerSize))) {
        CloseHandle(hFile);
        outErr = L"ペイロードヘッダーを読み取れませんでした。";
        return false;
    }

    if (std::memcmp(rawTrailer, kTrailerMagic, 8) != 0) {
        CloseHandle(hFile);
        outErr = L"有効な Halfcut セットアップペイロードが含まれていません (HCSETUP1 magic mismatch)。";
        return false;
    }

    outTrailer.zip_offset = ReadLeU64(rawTrailer + 8);
    outTrailer.zip_size = ReadLeU64(rawTrailer + 16);
    std::memcpy(outTrailer.sha256, rawTrailer + 24, 32);

    if (outTrailer.zip_size == 0 ||
        outTrailer.zip_offset > fileSize - kTrailerSize ||
        outTrailer.zip_offset + outTrailer.zip_size + kTrailerSize != fileSize) {
        CloseHandle(hFile);
        outErr = L"埋め込みアーカイブのオフセット境界が不正です。";
        return false;
    }

    BCRYPT_ALG_HANDLE hAlg = nullptr;
    BCRYPT_HASH_HANDLE hHash = nullptr;
    if (BCryptOpenAlgorithmProvider(&hAlg, BCRYPT_SHA256_ALGORITHM, nullptr, 0) < 0) {
        CloseHandle(hFile);
        outErr = L"Windows CNG SHA-256 プロバイダーの初期化に失敗しました。";
        return false;
    }

    DWORD objLen = 0;
    DWORD cbRes = 0;
    if (BCryptGetProperty(
            hAlg,
            BCRYPT_OBJECT_LENGTH,
            reinterpret_cast<PUCHAR>(&objLen),
            sizeof(objLen),
            &cbRes,
            0) < 0 ||
        objLen == 0) {
        BCryptCloseAlgorithmProvider(hAlg, 0);
        CloseHandle(hFile);
        outErr = L"SHA-256 オブジェクトサイズの取得に失敗しました。";
        return false;
    }

    std::vector<uint8_t> hashObj(objLen, 0);
    if (BCryptCreateHash(hAlg, &hHash, hashObj.data(), objLen, nullptr, 0, 0) < 0) {
        BCryptCloseAlgorithmProvider(hAlg, 0);
        CloseHandle(hFile);
        outErr = L"SHA-256 ハッシュコンテキストの作成に失敗しました。";
        return false;
    }

    LARGE_INTEGER seekPos{};
    seekPos.QuadPart = static_cast<LONGLONG>(outTrailer.zip_offset);
    if (!SetFilePointerEx(hFile, seekPos, nullptr, FILE_BEGIN)) {
        BCryptDestroyHash(hHash);
        BCryptCloseAlgorithmProvider(hAlg, 0);
        CloseHandle(hFile);
        outErr = L"ペイロード位置へのシークに失敗しました。";
        return false;
    }

    std::vector<uint8_t> chunk(1024 * 1024);
    uint64_t remaining = outTrailer.zip_size;
    while (remaining > 0) {
        const DWORD toRead = static_cast<DWORD>(
            remaining > chunk.size() ? chunk.size() : remaining);
        DWORD got = 0;
        if (!ReadFile(hFile, chunk.data(), toRead, &got, nullptr) || got == 0) {
            BCryptDestroyHash(hHash);
            BCryptCloseAlgorithmProvider(hAlg, 0);
            CloseHandle(hFile);
            outErr = L"ペイロード検証中の読み取りに失敗しました。";
            return false;
        }
        if (BCryptHashData(hHash, chunk.data(), got, 0) < 0) {
            BCryptDestroyHash(hHash);
            BCryptCloseAlgorithmProvider(hAlg, 0);
            CloseHandle(hFile);
            outErr = L"SHA-256 計算中にエラーが発生しました。";
            return false;
        }
        remaining -= got;
    }

    uint8_t actualSha[32] = {};
    const bool finishOk = BCryptFinishHash(hHash, actualSha, 32, 0) >= 0;
    BCryptDestroyHash(hHash);
    BCryptCloseAlgorithmProvider(hAlg, 0);
    CloseHandle(hFile);

    if (!finishOk || std::memcmp(actualSha, outTrailer.sha256, 32) != 0) {
        outErr = L"埋め込みアーカイブの SHA-256 チェックサムが一致しません。再ダウンロードしてください。";
        return false;
    }
    return true;
}

void RemoveDirectoryRecursive(const std::wstring& dir) {
    if (dir.empty()) {
        return;
    }
    std::wstring pattern = dir + L"\\*";
    WIN32_FIND_DATAW fd{};
    HANDLE hFind = FindFirstFileW(pattern.c_str(), &fd);
    if (hFind != INVALID_HANDLE_VALUE) {
        do {
            if (std::wcscmp(fd.cFileName, L".") == 0 || std::wcscmp(fd.cFileName, L"..") == 0) {
                continue;
            }
            std::wstring child = dir + L"\\" + fd.cFileName;
            if ((fd.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != 0) {
                RemoveDirectoryRecursive(child);
            } else {
                SetFileAttributesW(child.c_str(), FILE_ATTRIBUTE_NORMAL);
                DeleteFileW(child.c_str());
            }
        } while (FindNextFileW(hFind, &fd));
        FindClose(hFind);
    }
    RemoveDirectoryW(dir.c_str());
}

std::wstring GetDefaultInstallRoot() {
    wchar_t buf[MAX_PATH] = {};
    DWORD n = GetEnvironmentVariableW(L"ProgramFiles", buf, MAX_PATH);
    if (n > 0 && n < MAX_PATH) {
        return std::wstring(buf, n) + L"\\halfcut";
    }
    return L"C:\\Program Files\\halfcut";
}

struct ExistingInstallState {
    bool installed = false;
    bool zero_uac_ready = false;
    std::wstring active_slot;
};

ExistingInstallState DetectExistingInstall(const std::wstring& installRoot) {
    ExistingInstallState st{};
    std::wstring slotFile = installRoot + L"\\current_slot.txt";
    HANDLE hSlot = CreateFileW(
        slotFile.c_str(),
        GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        nullptr,
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);
    if (hSlot != INVALID_HANDLE_VALUE) {
        char buf[128] = {};
        DWORD got = 0;
        if (ReadFile(hSlot, buf, sizeof(buf) - 1, &got, nullptr) && got > 0) {
            std::string s(buf, got);
            while (!s.empty() && (s.back() == '\r' || s.back() == '\n' || s.back() == ' ')) {
                s.pop_back();
            }
            int wlen = MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
            if (wlen > 0) {
                st.active_slot.resize(static_cast<size_t>(wlen));
                MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), st.active_slot.data(), wlen);
            }
        }
        CloseHandle(hSlot);
        st.installed = true;
    }

    HKEY hKey = nullptr;
    bool clsidMatchesLoader = false;
    if (RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            L"SOFTWARE\\Classes\\CLSID\\{7A4C5E10-9B31-4F2D-A862-1148616C6601}\\InprocServer32",
            0,
            KEY_READ,
            &hKey) == ERROR_SUCCESS) {
        wchar_t val[MAX_PATH * 2] = {};
        DWORD cb = sizeof(val);
        DWORD type = 0;
        if (RegQueryValueExW(hKey, nullptr, nullptr, &type, reinterpret_cast<LPBYTE>(val), &cb) == ERROR_SUCCESS &&
            (type == REG_SZ || type == REG_EXPAND_SZ)) {
            std::wstring expected = installRoot + L"\\tsf\\halfcut_tsf_loader.dll";
            if (_wcsicmp(val, expected.c_str()) == 0 && GetFileAttributesW(expected.c_str()) != INVALID_FILE_ATTRIBUTES) {
                clsidMatchesLoader = true;
                st.installed = true;
            }
        }
        RegCloseKey(hKey);
    }

    if (clsidMatchesLoader) {
        std::wstring probe = installRoot + L"\\.halfcut_write_probe_" + std::to_wstring(GetCurrentProcessId());
        HANDLE hProbe = CreateFileW(
            probe.c_str(),
            GENERIC_WRITE,
            0,
            nullptr,
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE,
            nullptr);
        if (hProbe != INVALID_HANDLE_VALUE) {
            CloseHandle(hProbe);
            st.zero_uac_ready = true;
        }
    }
    return st;
}

std::wstring ReadTailUtf8AsWide(const std::wstring& logPath, size_t maxBytes = 2048) {
    HANDLE h = CreateFileW(
        logPath.c_str(),
        GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        nullptr,
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);
    if (h == INVALID_HANDLE_VALUE) {
        return L"";
    }
    LARGE_INTEGER sz{};
    std::string raw;
    if (GetFileSizeEx(h, &sz) && sz.QuadPart > 0) {
        uint64_t total = static_cast<uint64_t>(sz.QuadPart);
        uint64_t off = total > maxBytes ? (total - maxBytes) : 0;
        LARGE_INTEGER li{};
        li.QuadPart = static_cast<LONGLONG>(off);
        SetFilePointerEx(h, li, nullptr, FILE_BEGIN);
        raw.resize(static_cast<size_t>(total - off));
        DWORD got = 0;
        if (ReadFile(h, raw.data(), static_cast<DWORD>(raw.size()), &got, nullptr)) {
            raw.resize(got);
        }
    }
    CloseHandle(h);
    if (raw.empty()) {
        return L"";
    }
    int wlen = MultiByteToWideChar(CP_UTF8, 0, raw.data(), static_cast<int>(raw.size()), nullptr, 0);
    if (wlen <= 0) {
        wlen = MultiByteToWideChar(CP_ACP, 0, raw.data(), static_cast<int>(raw.size()), nullptr, 0);
        if (wlen <= 0) {
            return L"";
        }
        std::wstring out(static_cast<size_t>(wlen), L'\0');
        MultiByteToWideChar(CP_ACP, 0, raw.data(), static_cast<int>(raw.size()), out.data(), wlen);
        return out;
    }
    std::wstring out(static_cast<size_t>(wlen), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, raw.data(), static_cast<int>(raw.size()), out.data(), wlen);
    return out;
}

int ExtractAndRunInstall(
    const std::wstring& exePath,
    const PayloadTrailer& trailer,
    std::wstring& outLogSnippet) {
    wchar_t tmpBase[MAX_PATH] = {};
    DWORD tmpLen = GetTempPathW(MAX_PATH, tmpBase);
    if (tmpLen == 0 || tmpLen >= MAX_PATH) {
        outLogSnippet = L"%TEMP% パスを取得できませんでした。";
        return 2;
    }

    std::wstring workDir = std::wstring(tmpBase, tmpLen) + L"halfcut-setup-" +
        std::to_wstring(GetCurrentProcessId()) + L"-" + std::to_wstring(GetTickCount64());
    std::wstring stageDir = workDir + L"\\stage";
    std::wstring zipPath = workDir + L"\\halfcut-windows-x86_64.zip";
    std::wstring logPath = workDir + L"\\install.log";

    if (!CreateDirectoryW(workDir.c_str(), nullptr) || !CreateDirectoryW(stageDir.c_str(), nullptr)) {
        outLogSnippet = L"一時作業ディレクトリを作成できませんでした。";
        RemoveDirectoryRecursive(workDir);
        return 3;
    }

    HANDLE hExe = CreateFileW(
        exePath.c_str(),
        GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_DELETE,
        nullptr,
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);
    if (hExe == INVALID_HANDLE_VALUE) {
        outLogSnippet = L"インストーラー本体を再オープンできませんでした。";
        RemoveDirectoryRecursive(workDir);
        return 4;
    }

    HANDLE hZip = CreateFileW(
        zipPath.c_str(),
        GENERIC_WRITE,
        0,
        nullptr,
        CREATE_ALWAYS,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);
    if (hZip == INVALID_HANDLE_VALUE) {
        CloseHandle(hExe);
        outLogSnippet = L"一時アーカイブを書き込めませんでした。";
        RemoveDirectoryRecursive(workDir);
        return 5;
    }

    LARGE_INTEGER seekPos{};
    seekPos.QuadPart = static_cast<LONGLONG>(trailer.zip_offset);
    if (!SetFilePointerEx(hExe, seekPos, nullptr, FILE_BEGIN)) {
        CloseHandle(hZip);
        CloseHandle(hExe);
        outLogSnippet = L"アーカイブオフセットへのシークに失敗しました。";
        RemoveDirectoryRecursive(workDir);
        return 6;
    }

    std::vector<uint8_t> buf(1024 * 1024);
    uint64_t rem = trailer.zip_size;
    bool copyOk = true;
    while (rem > 0) {
        DWORD toRead = static_cast<DWORD>(rem > buf.size() ? buf.size() : rem);
        DWORD got = 0;
        if (!ReadFile(hExe, buf.data(), toRead, &got, nullptr) || got == 0) {
            copyOk = false;
            break;
        }
        DWORD written = 0;
        if (!WriteFile(hZip, buf.data(), got, &written, nullptr) || written != got) {
            copyOk = false;
            break;
        }
        rem -= got;
    }
    CloseHandle(hZip);
    CloseHandle(hExe);

    if (!copyOk) {
        outLogSnippet = L"アーカイブの展開準備中に I/O エラーが発生しました。";
        RemoveDirectoryRecursive(workDir);
        return 7;
    }

    SetEnvironmentVariableW(L"HALFCUT_SETUP_ZIP", zipPath.c_str());
    SetEnvironmentVariableW(L"HALFCUT_SETUP_STAGE", stageDir.c_str());

    SECURITY_ATTRIBUTES sa{};
    sa.nLength = sizeof(sa);
    sa.bInheritHandle = TRUE;
    HANDLE hLog = CreateFileW(
        logPath.c_str(),
        GENERIC_WRITE,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        &sa,
        CREATE_ALWAYS,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);

    std::wstring cmdLine =
        L"powershell.exe -NoProfile -ExecutionPolicy Bypass -Command \""
        L"$ErrorActionPreference='Stop'; "
        L"[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; "
        L"Add-Type -AssemblyName System.IO.Compression.FileSystem; "
        L"[System.IO.Compression.ZipFile]::ExtractToDirectory($env:HALFCUT_SETUP_ZIP, $env:HALFCUT_SETUP_STAGE); "
        L"& (Join-Path $env:HALFCUT_SETUP_STAGE 'install.ps1') -SourceDir $env:HALFCUT_SETUP_STAGE -SelfElevate -Silent; "
        L"exit $LASTEXITCODE\"";

    STARTUPINFOW si{};
    si.cb = sizeof(si);
    if (hLog != INVALID_HANDLE_VALUE) {
        si.dwFlags = STARTF_USESTDHANDLES;
        si.hStdOutput = hLog;
        si.hStdError = hLog;
        si.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
    }

    PROCESS_INFORMATION pi{};
    std::vector<wchar_t> mutableCmd(cmdLine.begin(), cmdLine.end());
    mutableCmd.push_back(L'\0');

    BOOL launched = CreateProcessW(
        nullptr,
        mutableCmd.data(),
        nullptr,
        nullptr,
        hLog != INVALID_HANDLE_VALUE ? TRUE : FALSE,
        CREATE_NO_WINDOW,
        nullptr,
        workDir.c_str(),
        &si,
        &pi);

    if (hLog != INVALID_HANDLE_VALUE) {
        CloseHandle(hLog);
    }

    DWORD exitCode = 1;
    if (!launched) {
        outLogSnippet = L"PowerShell インストーラーの起動に失敗しました。";
        RemoveDirectoryRecursive(workDir);
        return 8;
    }

    WaitForSingleObject(pi.hProcess, INFINITE);
    GetExitCodeProcess(pi.hProcess, &exitCode);
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);

    if (exitCode != 0) {
        outLogSnippet = ReadTailUtf8AsWide(logPath);
    }

    RemoveDirectoryRecursive(workDir);
    return static_cast<int>(exitCode);
}

struct WorkerContext {
    std::wstring exe_path;
    PayloadTrailer trailer;
    std::atomic<bool> done{false};
    int exit_code = 1;
    std::wstring log_snippet;
};

HRESULT CALLBACK ProgressDialogCallback(
    HWND hwnd,
    UINT msg,
    WPARAM /*wParam*/,
    LPARAM /*lParam*/,
    LONG_PTR lpRefData) {
    auto* ctx = reinterpret_cast<WorkerContext*>(lpRefData);
    if (msg == TDN_CREATED) {
        SendMessageW(hwnd, TDM_SET_MARQUEE_PROGRESS_BAR, TRUE, 0);
        SendMessageW(hwnd, TDM_SET_PROGRESS_BAR_MARQUEE, TRUE, 30);
    } else if (msg == TDN_TIMER) {
        if (ctx != nullptr && ctx->done.load(std::memory_order_acquire)) {
            SendMessageW(hwnd, TDM_CLICK_BUTTON, IDOK, 0);
        }
    }
    return S_OK;
}

} // namespace

int WINAPI wWinMain(HINSTANCE hInst, HINSTANCE, PWSTR, int) {
    int argc = 0;
    LPWSTR* argv = CommandLineToArgvW(GetCommandLineW(), &argc);
    bool verifyOnly = false;
    bool silentMode = false;
    if (argv != nullptr) {
        for (int i = 1; i < argc; ++i) {
            if (_wcsicmp(argv[i], L"--verify-payload") == 0) {
                verifyOnly = true;
            } else if (
                _wcsicmp(argv[i], L"/S") == 0 ||
                _wcsicmp(argv[i], L"-s") == 0 ||
                _wcsicmp(argv[i], L"--silent") == 0 ||
                _wcsicmp(argv[i], L"/quiet") == 0) {
                silentMode = true;
            }
        }
        LocalFree(argv);
    }

    const std::wstring selfPath = GetSelfExePath();
    PayloadTrailer trailer{};
    std::wstring verifyErr;
    if (!InspectAndVerifyPayload(selfPath, trailer, verifyErr)) {
        if (verifyOnly) {
            WriteStdoutAscii("HALFCUT_SETUP_VERIFY_FAIL\n");
            return 1;
        }
        if (!silentMode) {
            MessageBoxW(
                nullptr,
                verifyErr.c_str(),
                L"Halfcut セットアップ エラー",
                MB_ICONERROR | MB_OK);
        }
        return 1;
    }

    if (verifyOnly) {
        std::string msg = "HALFCUT_SETUP_VERIFY_OK size=" + std::to_string(trailer.zip_size) +
            " sha256=" + BytesToHexLower(trailer.sha256, 32) + "\n";
        WriteStdoutAscii(msg);
        return 0;
    }

    if (silentMode) {
        std::wstring logSnippet;
        return ExtractAndRunInstall(selfPath, trailer, logSnippet);
    }

    INITCOMMONCONTROLSEX icc{};
    icc.dwSize = sizeof(icc);
    icc.dwICC = ICC_STANDARD_CLASSES | ICC_PROGRESS_CLASS;
    InitCommonControlsEx(&icc);

    const std::wstring installRoot = GetDefaultInstallRoot();
    const ExistingInstallState existing = DetectExistingInstall(installRoot);

    std::wstring windowTitle = L"Halfcut Japanese IME セットアップ";
    std::wstring mainHeader = existing.installed
        ? (std::wstring(L"Halfcut Japanese IME v") + HALFCUT_SETUP_VERSION_W + L" にアップデートします")
        : (std::wstring(L"Halfcut Japanese IME v") + HALFCUT_SETUP_VERSION_W + L" のインストール");

    std::wstring bodyText;
    std::wstring actionBtnLabel;
    if (existing.installed) {
        bodyText = L"インストール先: " + installRoot;
        if (!existing.active_slot.empty()) {
            bodyText += L"\n現在のスロット: " + existing.active_slot;
        }
        bodyText += existing.zero_uac_ready
            ? L"\n\n管理者確認（UAC）なしで、起動中のアプリや学習辞書を維持したまま高速ホットスワップ更新します。"
            : L"\n\n今回一度だけ管理者権限（UAC）で更新権限を設定します。次回以降のアップデートでは UAC は不要になります。";
        actionBtnLabel =
            L"今すぐアップデートする\n起動中のアプリを閉じず、ユーザー辞書・学習データ（ZBT）を保持したまま更新します";
    } else {
        bodyText = L"インストール先: " + installRoot +
            L"\n\nGalois-03a ニューラル日本語 IME（TSF ローダー・常駐デーモン・純正 WinUI 3 設定 & 入力オーバーレイ）をセットアップします。"
            L"\n初回登録のみ管理者権限（UAC）を使用します。次回以降のアップデートでは UAC は不要です。";
        actionBtnLabel =
            L"インストールを開始する\nWindows の入力方式（Win + Space）に Halfcut Japanese IME を登録します";
    }

    const TASKDIALOG_BUTTON welcomeButtons[] = {
        {kBtnInstallAction, actionBtnLabel.c_str()},
    };

    TASKDIALOGCONFIG welcomeCfg{};
    welcomeCfg.cbSize = sizeof(welcomeCfg);
    welcomeCfg.hInstance = hInst;
    welcomeCfg.dwFlags = TDF_USE_COMMAND_LINKS | TDF_ALLOW_DIALOG_CANCELLATION | TDF_POSITION_RELATIVE_TO_WINDOW;
    welcomeCfg.dwCommonButtons = TDCBF_CANCEL_BUTTON;
    welcomeCfg.pszWindowTitle = windowTitle.c_str();
    welcomeCfg.pszMainIcon = MAKEINTRESOURCEW(1);
    welcomeCfg.pszMainInstruction = mainHeader.c_str();
    welcomeCfg.pszContent = bodyText.c_str();
    welcomeCfg.pButtons = welcomeButtons;
    welcomeCfg.cButtons = 1;
    welcomeCfg.nDefaultButton = kBtnInstallAction;

    int clickedBtn = 0;
    if (FAILED(TaskDialogIndirect(&welcomeCfg, &clickedBtn, nullptr, nullptr)) ||
        clickedBtn != kBtnInstallAction) {
        return 0;
    }

    WorkerContext workerCtx{};
    workerCtx.exe_path = selfPath;
    workerCtx.trailer = trailer;

    std::thread worker([&workerCtx]() {
        workerCtx.exit_code = ExtractAndRunInstall(
            workerCtx.exe_path,
            workerCtx.trailer,
            workerCtx.log_snippet);
        workerCtx.done.store(true, std::memory_order_release);
    });

    std::wstring progressHeader = existing.installed
        ? L"Halfcut Japanese IME をアップデートしています..."
        : L"Halfcut Japanese IME をインストールしています...";
    std::wstring progressBody = existing.zero_uac_ready
        ? L"バイナリ・モデルと TSF スロットをホットスワップしています。数秒で完了します。"
        : L"ファイルの展開と Windows TSF / WinUI 3 ランタイムの確認を行っています。UAC が表示された場合は「はい」を選択してください。";

    TASKDIALOGCONFIG progCfg{};
    progCfg.cbSize = sizeof(progCfg);
    progCfg.hInstance = hInst;
    progCfg.dwFlags = TDF_SHOW_MARQUEE_PROGRESS_BAR | TDF_CALLBACK_TIMER;
    progCfg.dwCommonButtons = 0;
    progCfg.pszWindowTitle = windowTitle.c_str();
    progCfg.pszMainIcon = MAKEINTRESOURCEW(1);
    progCfg.pszMainInstruction = progressHeader.c_str();
    progCfg.pszContent = progressBody.c_str();
    progCfg.pfCallback = ProgressDialogCallback;
    progCfg.lpCallbackData = reinterpret_cast<LONG_PTR>(&workerCtx);

    TaskDialogIndirect(&progCfg, nullptr, nullptr, nullptr);
    if (worker.joinable()) {
        worker.join();
    }

    if (workerCtx.exit_code != 0) {
        std::wstring errDetail = L"セットアップが中断または失敗しました（終了コード: " +
            std::to_wstring(workerCtx.exit_code) + L"）。";
        if (!workerCtx.log_snippet.empty()) {
            errDetail += L"\n\n" + workerCtx.log_snippet;
        }
        TASKDIALOGCONFIG errCfg{};
        errCfg.cbSize = sizeof(errCfg);
        errCfg.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION;
        errCfg.dwCommonButtons = TDCBF_CLOSE_BUTTON;
        errCfg.pszWindowTitle = windowTitle.c_str();
        errCfg.pszMainIcon = TD_ERROR_ICON;
        errCfg.pszMainInstruction = L"セットアップを完了できませんでした";
        errCfg.pszContent = errDetail.c_str();
        TaskDialogIndirect(&errCfg, nullptr, nullptr, nullptr);
        return workerCtx.exit_code;
    }

    std::wstring doneHeader = existing.installed
        ? (std::wstring(L"Halfcut Japanese IME v") + HALFCUT_SETUP_VERSION_W + L" へのアップデートが完了しました")
        : (std::wstring(L"Halfcut Japanese IME v") + HALFCUT_SETUP_VERSION_W + L" のインストールが完了しました");
    std::wstring doneBody =
        L"タスクバーのトレイに Halfcut が常駐しました。\n"
        L"「Win + Space」キー（またはタスクバー右下の入力方式アイコン）で「Halfcut Japanese IME」に切り替えられます。";

    BOOL openSettingsChecked = TRUE;
    TASKDIALOGCONFIG doneCfg{};
    doneCfg.cbSize = sizeof(doneCfg);
    doneCfg.hInstance = hInst;
    doneCfg.dwFlags = TDF_ALLOW_DIALOG_CANCELLATION | TDF_VERIFICATION_FLAG_CHECKED;
    doneCfg.dwCommonButtons = TDCBF_OK_BUTTON;
    doneCfg.pszWindowTitle = windowTitle.c_str();
    doneCfg.pszMainIcon = MAKEINTRESOURCEW(1);
    doneCfg.pszMainInstruction = doneHeader.c_str();
    doneCfg.pszContent = doneBody.c_str();
    doneCfg.pszVerificationText = L"Halfcut の設定画面（WinUI 3）を今すぐ開く";

    TaskDialogIndirect(&doneCfg, nullptr, nullptr, &openSettingsChecked);
    if (openSettingsChecked) {
        std::wstring settingsExe = installRoot + L"\\bin\\halfcut_settings.exe";
        if (GetFileAttributesW(settingsExe.c_str()) != INVALID_FILE_ATTRIBUTES) {
            ShellExecuteW(nullptr, L"open", settingsExe.c_str(), nullptr, installRoot.c_str(), SW_SHOWNORMAL);
        }
    }
    return 0;
}
