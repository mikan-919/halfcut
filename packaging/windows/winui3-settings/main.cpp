// Genuine Microsoft WinUI 3 / Windows App SDK 1.8 Settings Application for Halfcut IME v0.1.20.
// Communicates with halfcutd over the HCIP protocol via per-user Named Pipe (with TCP fallback)
// and optional 32-byte %LOCALAPPDATA%\halfcut\ipc.token authentication handshake.

#define UNICODE
#define _UNICODE
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <commdlg.h>
#include <winhttp.h>
#include <shellapi.h>
#include <shobjidl.h>
#include <MddBootstrap.h>
#include <microsoft.ui.xaml.window.h>
#undef GetCurrentTime

#pragma comment(lib, "comdlg32.lib")
#pragma comment(lib, "advapi32.lib")
#pragma comment(lib, "ws2_32.lib")
#pragma comment(lib, "winhttp.lib")
#pragma comment(lib, "shell32.lib")
#pragma comment(lib, "user32.lib")
#pragma comment(lib, "gdi32.lib")

#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Graphics.h>
#include <winrt/Windows.System.h>
#include <winrt/Windows.UI.Xaml.Interop.h>
#include <winrt/Microsoft.UI.h>
#include <winrt/Microsoft.UI.Interop.h>
#include <winrt/Microsoft.UI.Dispatching.h>
#include <winrt/Microsoft.UI.Windowing.h>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>
#include <winrt/Microsoft.UI.Xaml.Input.h>
#include <winrt/Microsoft.UI.Xaml.Markup.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>
#include <winrt/Microsoft.UI.Xaml.Shapes.h>
#include <winrt/Microsoft.UI.Xaml.XamlTypeInfo.h>

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cwctype>
#include <filesystem>
#include <fstream>
#include <functional>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

using namespace winrt;
using namespace Microsoft::UI::Dispatching;
using namespace Microsoft::UI::Windowing;
using namespace Microsoft::UI::Xaml;
using namespace Microsoft::UI::Xaml::Controls;
using namespace Microsoft::UI::Xaml::Input;
using namespace Microsoft::UI::Xaml::Markup;
using namespace Microsoft::UI::Xaml::Media;
using namespace Microsoft::UI::Xaml::Shapes;

namespace fs = std::filesystem;

namespace {

constexpr UINT WM_WINUI_ACTIVATE = WM_APP + 1;
constexpr wchar_t kActivatorClass[] = L"HalfcutWinUI3SettingsActivator";
constexpr wchar_t kSingleInstanceMutex[] = L"Local\\HalfcutWinUI3SettingsMutex";
constexpr char kFallbackTcpEndpoint[] = "127.0.0.1:41919";
constexpr size_t kAuthTokenLen = 32;
constexpr uint32_t kMaxFrameLen = 1024u * 1024u;

// HCIP request/response wire tags (must match crates/halfcut-ipc/src/codec.rs)
constexpr uint8_t REQ_RESET_SESSION = 0x06;
constexpr uint8_t REQ_SAVE_DELTA = 0x08;
constexpr uint8_t REQ_SHUTDOWN = 0x09;
constexpr uint8_t REQ_GET_DAEMON_INFO = 0x0A;
constexpr uint8_t REQ_RELOAD_MODEL = 0x0B;
constexpr uint8_t REQ_GET_IME_MODE = 0x0C;
constexpr uint8_t REQ_SET_IME_MODE = 0x0D;
constexpr uint8_t REQ_GET_FORCED_INPUT_MODE = 0x10;
constexpr uint8_t REQ_SET_FORCED_INPUT_MODE = 0x11;
constexpr uint8_t REQ_AUTHENTICATE = 0x12;
constexpr uint8_t REQ_RESET_LEARNING = 0x17;
constexpr uint8_t REQ_GET_CONFIG = 0x18;
constexpr uint8_t REQ_SET_CONFIG = 0x19;
constexpr uint8_t REQ_LIST_USER_LEXICON = 0x1A;
constexpr uint8_t REQ_ADD_USER_LEXICON_ENTRY = 0x1B;
constexpr uint8_t REQ_REMOVE_USER_LEXICON_ENTRY = 0x1C;
constexpr uint8_t REQ_IMPORT_USER_LEXICON = 0x1D;
constexpr uint8_t REQ_EXPORT_USER_LEXICON = 0x1E;

constexpr uint8_t RESP_ACK = 0x85;
constexpr uint8_t RESP_ERROR = 0x86;
constexpr uint8_t RESP_DAEMON_INFO = 0x87;
constexpr uint8_t RESP_IME_MODE = 0x88;
constexpr uint8_t RESP_FORCED_INPUT_MODE = 0x89;
constexpr uint8_t RESP_CONFIG = 0x8A;
constexpr uint8_t RESP_USER_LEXICON = 0x8B;
constexpr uint8_t RESP_EXPORTED_TEXT = 0x8C;
constexpr uint8_t RESP_IMPORTED_COUNT = 0x8D;

std::string g_cliEndpoint;
std::string g_activeEndpoint;
bool g_smokeTest = false;
WNDPROC g_origWinUiWndProc = nullptr;

std::wstring Utf8ToWide(std::string_view s) {
    if (s.empty()) return {};
    int needed = MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), nullptr, 0);
    if (needed <= 0) return {};
    std::wstring out(static_cast<size_t>(needed), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, s.data(), static_cast<int>(s.size()), out.data(), needed);
    return out;
}

std::string WideToUtf8(std::wstring_view ws) {
    if (ws.empty()) return {};
    int needed = WideCharToMultiByte(CP_UTF8, 0, ws.data(), static_cast<int>(ws.size()), nullptr, 0, nullptr, nullptr);
    if (needed <= 0) return {};
    std::string out(static_cast<size_t>(needed), '\0');
    WideCharToMultiByte(CP_UTF8, 0, ws.data(), static_cast<int>(ws.size()), out.data(), needed, nullptr, nullptr);
    return out;
}

std::string TrimAscii(std::string_view s) {
    size_t start = 0;
    while (start < s.size() && static_cast<unsigned char>(s[start]) <= ' ') ++start;
    size_t end = s.size();
    while (end > start && static_cast<unsigned char>(s[end - 1]) <= ' ') --end;
    return std::string(s.substr(start, end - start));
}

std::wstring TrimWide(std::wstring_view s) {
    size_t start = 0;
    while (start < s.size() && std::iswspace(s[start])) ++start;
    size_t end = s.size();
    while (end > start && std::iswspace(s[end - 1])) --end;
    return std::wstring(s.substr(start, end - start));
}

std::optional<std::string> GetEnvUtf8(wchar_t const* name) {
    DWORD needed = GetEnvironmentVariableW(name, nullptr, 0);
    if (needed == 0) return std::nullopt;
    std::wstring buf(needed, L'\0');
    DWORD got = GetEnvironmentVariableW(name, buf.data(), needed);
    if (got == 0 || got >= needed) return std::nullopt;
    buf.resize(got);
    std::string trimmed = TrimAscii(WideToUtf8(buf));
    if (trimmed.empty()) return std::nullopt;
    return trimmed;
}

std::optional<std::wstring> GetEnvWide(wchar_t const* name) {
    DWORD needed = GetEnvironmentVariableW(name, nullptr, 0);
    if (needed == 0) return std::nullopt;
    std::wstring buf(needed, L'\0');
    DWORD got = GetEnvironmentVariableW(name, buf.data(), needed);
    if (got == 0 || got >= needed) return std::nullopt;
    buf.resize(got);
    std::wstring trimmed = TrimWide(buf);
    if (trimmed.empty()) return std::nullopt;
    return trimmed;
}

uint64_t Fnv1a64(std::string_view bytes) {
    uint64_t hash = 0xcbf29ce484222325ULL;
    for (unsigned char b : bytes) {
        hash ^= static_cast<uint64_t>(b);
        hash *= 0x00000100000001b3ULL;
    }
    return hash;
}

std::string DefaultNamedPipeEndpoint() {
    std::string user = "default";
    if (auto envUser = GetEnvUtf8(L"USERNAME")) {
        std::string lower;
        lower.reserve(envUser->size());
        for (char c : *envUser) {
            if (c >= 'A' && c <= 'Z') lower.push_back(static_cast<char>(c - 'A' + 'a'));
            else lower.push_back(c);
        }
        if (!lower.empty()) user = std::move(lower);
    }
    char hex[17]{};
    std::snprintf(hex, sizeof(hex), "%016llx", static_cast<unsigned long long>(Fnv1a64(user)));
    return std::string("\\\\.\\pipe\\halfcutd-") + hex;
}

struct EndpointTarget {
    std::string endpoint;
    bool allowTcpFallback = false;
};

EndpointTarget ResolveEndpointTarget() {
    if (!g_cliEndpoint.empty()) {
        return { TrimAscii(g_cliEndpoint), false };
    }
    if (auto envEp = GetEnvUtf8(L"HALFCUT_ENDPOINT")) {
        return { *envEp, false };
    }
    return { DefaultNamedPipeEndpoint(), true };
}

bool IsPipeEndpoint(std::string_view ep) {
    return ep.rfind("pipe://", 0) == 0 || ep.rfind("\\\\.\\pipe\\", 0) == 0;
}

std::string NormalizePipeName(std::string_view ep) {
    if (ep.rfind("pipe://", 0) == 0) {
        std::string_view rest = ep.substr(7);
        if (rest.rfind("\\\\.\\pipe\\", 0) == 0) return std::string(rest);
        while (!rest.empty() && rest.front() == '\\') rest.remove_prefix(1);
        return std::string("\\\\.\\pipe\\") + std::string(rest);
    }
    return std::string(ep);
}

bool IsAsciiOnly(std::string_view s) {
    for (unsigned char c : s) {
        if (c >= 0x80) return false;
    }
    return true;
}

std::wstring PosLabel(uint8_t pos) {
    static constexpr wchar_t const* kLabels[17] = {
        L"名詞",
        L"固有名詞",
        L"サ変名詞",
        L"五段カ行",
        L"五段ガ行",
        L"五段サ行",
        L"五段タ行",
        L"五段ナ行",
        L"五段バ行",
        L"五段マ行",
        L"五段ラ行",
        L"五段ワ行",
        L"一段動詞",
        L"イ形容詞",
        L"ナ形容詞",
        L"副詞",
        L"抑制単語",
    };
    return pos < 17 ? kLabels[pos] : L"名詞";
}

struct SemVer {
    int major = 0;
    int minor = 0;
    int patch = 0;

    bool operator<(SemVer const& o) const {
        if (major != o.major) return major < o.major;
        if (minor != o.minor) return minor < o.minor;
        return patch < o.patch;
    }
};

SemVer ParseSemVer(std::string s) {
    if (!s.empty() && (s[0] == 'v' || s[0] == 'V')) s.erase(s.begin());
    SemVer v{};
    sscanf_s(s.c_str(), "%d.%d.%d", &v.major, &v.minor, &v.patch);
    return v;
}

struct UpdateCheckOutcome {
    bool ok = false;
    bool noReleasesYet = false;
    std::string latestTag;
    std::string errorMsg;
};

UpdateCheckOutcome QueryGitHubLatestReleaseTag() {
    UpdateCheckOutcome out;
    HINTERNET hSession = WinHttpOpen(
        L"Halfcut-WinUI3-Settings/0.1.20",
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        WINHTTP_NO_PROXY_NAME,
        WINHTTP_NO_PROXY_BYPASS,
        0);
    if (!hSession) {
        out.errorMsg = "WinHTTP セッションの初期化に失敗しました";
        return out;
    }
    WinHttpSetTimeouts(hSession, 4000, 4000, 6000, 6000);

    HINTERNET hConnect = WinHttpConnect(hSession, L"api.github.com", INTERNET_DEFAULT_HTTPS_PORT, 0);
    if (!hConnect) {
        WinHttpCloseHandle(hSession);
        out.errorMsg = "api.github.com への接続に失敗しました";
        return out;
    }

    HINTERNET hReq = WinHttpOpenRequest(
        hConnect,
        L"GET",
        L"/repos/mikan-919/halfcut/releases/latest",
        nullptr,
        WINHTTP_NO_REFERER,
        WINHTTP_DEFAULT_ACCEPT_TYPES,
        WINHTTP_FLAG_SECURE);
    if (!hReq) {
        WinHttpCloseHandle(hConnect);
        WinHttpCloseHandle(hSession);
        out.errorMsg = "HTTPS リクエストの作成に失敗しました";
        return out;
    }

    LPCWSTR hdrs = L"Accept: application/vnd.github+json\r\n";
    BOOL sent = WinHttpSendRequest(hReq, hdrs, static_cast<DWORD>(-1L), WINHTTP_NO_REQUEST_DATA, 0, 0, 0);
    if (!sent || !WinHttpReceiveResponse(hReq, nullptr)) {
        WinHttpCloseHandle(hReq);
        WinHttpCloseHandle(hConnect);
        WinHttpCloseHandle(hSession);
        out.errorMsg = "GitHub Releases への通信に失敗しました（ネットワークを確認してください）";
        return out;
    }

    DWORD statusCode = 0;
    DWORD statusSize = sizeof(statusCode);
    WinHttpQueryHeaders(
        hReq,
        WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_HEADER_NAME_BY_INDEX,
        &statusCode,
        &statusSize,
        WINHTTP_NO_HEADER_INDEX);

    if (statusCode == 404) {
        out.ok = true;
        out.noReleasesYet = true;
        WinHttpCloseHandle(hReq);
        WinHttpCloseHandle(hConnect);
        WinHttpCloseHandle(hSession);
        return out;
    }
    if (statusCode != 200) {
        out.errorMsg = "GitHub API がステータス " + std::to_string(statusCode) + " を返しました";
        WinHttpCloseHandle(hReq);
        WinHttpCloseHandle(hConnect);
        WinHttpCloseHandle(hSession);
        return out;
    }

    std::string body;
    DWORD avail = 0;
    while (WinHttpQueryDataAvailable(hReq, &avail) && avail > 0) {
        if (body.size() + avail > 512 * 1024) break;
        size_t oldSz = body.size();
        body.resize(oldSz + avail);
        DWORD read = 0;
        if (!WinHttpReadData(hReq, body.data() + oldSz, avail, &read)) break;
        body.resize(oldSz + read);
    }

    WinHttpCloseHandle(hReq);
    WinHttpCloseHandle(hConnect);
    WinHttpCloseHandle(hSession);

    auto keyPos = body.find("\"tag_name\"");
    if (keyPos == std::string::npos) {
        out.errorMsg = "リリース情報の解析に失敗しました";
        return out;
    }
    auto colonPos = body.find(':', keyPos + 10);
    auto q1 = (colonPos != std::string::npos) ? body.find('"', colonPos + 1) : std::string::npos;
    auto q2 = (q1 != std::string::npos) ? body.find('"', q1 + 1) : std::string::npos;
    if (q1 == std::string::npos || q2 == std::string::npos || q2 <= q1 + 1) {
        out.errorMsg = "リリースタグが見つかりませんでした";
        return out;
    }
    out.ok = true;
    out.latestTag = body.substr(q1 + 1, q2 - q1 - 1);
    return out;
}

fs::path ResolveHalfcutUpdateScriptPath() {
    wchar_t exeBuf[MAX_PATH * 2]{};
    DWORD n = GetModuleFileNameW(nullptr, exeBuf, static_cast<DWORD>(std::size(exeBuf)));
    if (n > 0 && n < std::size(exeBuf)) {
        fs::path exeDir = fs::path(exeBuf).parent_path();
        std::error_code ec;
        if (fs::exists(exeDir / L"update.ps1", ec)) return exeDir / L"update.ps1";
        if (exeDir.has_parent_path() && fs::exists(exeDir.parent_path() / L"update.ps1", ec)) {
            return exeDir.parent_path() / L"update.ps1";
        }
    }
    wchar_t pfBuf[MAX_PATH * 2]{};
    DWORD pn = GetEnvironmentVariableW(L"ProgramFiles", pfBuf, static_cast<DWORD>(std::size(pfBuf)));
    if (pn > 0 && pn < std::size(pfBuf)) {
        return fs::path(pfBuf) / L"halfcut" / L"update.ps1";
    }
    return L"C:\\Program Files\\halfcut\\update.ps1";
}

fs::path ResolveUserDataDir() {
    if (auto lad = GetEnvWide(L"LOCALAPPDATA")) {
        return fs::path(*lad) / L"halfcut";
    }
    return fs::temp_directory_path() / L"halfcut";
}

fs::path ResolveAuthTokenPath() {
    if (auto tp = GetEnvWide(L"HALFCUT_TOKEN_PATH")) {
        return fs::path(*tp);
    }
    return ResolveUserDataDir() / L"ipc.token";
}

enum class TokenLoadStatus {
    Ok,
    NotFound,
    Error,
};

struct TokenLoadResult {
    TokenLoadStatus status = TokenLoadStatus::NotFound;
    std::array<uint8_t, kAuthTokenLen> token{};
    std::string errorMsg;
};

TokenLoadResult LoadAuthToken() {
    TokenLoadResult res;
    fs::path path = ResolveAuthTokenPath();
    std::error_code ec;
    if (!fs::exists(path, ec) || ec) {
        res.status = TokenLoadStatus::NotFound;
        return res;
    }
    std::ifstream ifs(path, std::ios::binary | std::ios::ate);
    if (!ifs) {
        res.status = TokenLoadStatus::Error;
        res.errorMsg = "ipc.token を読み取れませんでした";
        return res;
    }
    std::streamsize sz = ifs.tellg();
    if (sz != static_cast<std::streamsize>(kAuthTokenLen)) {
        res.status = TokenLoadStatus::Error;
        res.errorMsg = "ipc.token のサイズが不正です（32バイト必要）";
        return res;
    }
    ifs.seekg(0, std::ios::beg);
    if (!ifs.read(reinterpret_cast<char*>(res.token.data()), static_cast<std::streamsize>(kAuthTokenLen))) {
        res.status = TokenLoadStatus::Error;
        res.errorMsg = "ipc.token の読み込みに失敗しました";
        return res;
    }
    res.status = TokenLoadStatus::Ok;
    return res;
}

size_t CountUserLexiconEntries(fs::path const& tsvPath) {
    std::ifstream ifs(tsvPath, std::ios::binary);
    if (!ifs) return 0;
    size_t count = 0;
    std::string line;
    while (std::getline(ifs, line)) {
        if (!line.empty() && line.back() == '\r') line.pop_back();
        if (line.size() >= 3 &&
            static_cast<uint8_t>(line[0]) == 0xEF &&
            static_cast<uint8_t>(line[1]) == 0xBB &&
            static_cast<uint8_t>(line[2]) == 0xBF) {
            line.erase(0, 3);
        }
        if (line.empty() || line[0] == '#' || line[0] == '!') continue;
        if (line.find('\t') != std::string::npos) {
            ++count;
        }
    }
    return count;
}

void EnsureUserLexiconExists(fs::path const& tsvPath) {
    std::error_code ec;
    fs::create_directories(tsvPath.parent_path(), ec);
    if (!fs::exists(tsvPath, ec)) {
        std::ofstream ofs(tsvPath, std::ios::binary);
        if (ofs) {
            ofs << "# halfcut-user-lexicon v2\n"
                   "# 書式: <ローマ字><TAB><よみ(ひらがな)><TAB><変換後表記><TAB><品詞><TAB><コメント><TAB><学習回数>\n"
                   "# 手動追記は 2列 (<よみ または ローマ字><TAB><変換後表記>) でも認識されます。\n";
        }
    }
}

void EnsureRomajiTableExists(fs::path const& tsvPath) {
    std::error_code ec;
    fs::create_directories(tsvPath.parent_path(), ec);
    if (!fs::exists(tsvPath, ec)) {
        std::ofstream ofs(tsvPath, std::ios::binary);
        if (ofs) {
            ofs << "# Halfcut カスタムローマ字テーブル (romaji_table.tsv)\n"
                   "# 書式: <キー><TAB><出力>  （空行および # で始まる行は無視されます）\n"
                   "# 例:\n"
                   "# kda\tこんだ\n"
                   "# ;\tん\n";
        }
    }
}

std::optional<std::string> ReadTextFileAsUtf8(fs::path const& path, std::string& errOut) {
    std::ifstream ifs(path, std::ios::binary | std::ios::ate);
    if (!ifs) {
        errOut = "ファイルを開けませんでした";
        return std::nullopt;
    }
    std::streamsize sz = ifs.tellg();
    if (sz < 0) {
        errOut = "ファイルサイズを取得できませんでした";
        return std::nullopt;
    }
    if (sz > 4 * 1024 * 1024) {
        errOut = "ファイルが大きすぎます（4 MiB 以下にしてください）";
        return std::nullopt;
    }
    std::vector<uint8_t> raw(static_cast<size_t>(sz));
    ifs.seekg(0, std::ios::beg);
    if (sz > 0 && !ifs.read(reinterpret_cast<char*>(raw.data()), sz)) {
        errOut = "ファイルの読み込みに失敗しました";
        return std::nullopt;
    }
    if (raw.empty()) return std::string{};

    // UTF-16LE BOM
    if (raw.size() >= 2 && raw[0] == 0xFF && raw[1] == 0xFE) {
        size_t wlen = (raw.size() - 2) / 2;
        std::wstring ws(wlen, L'\0');
        std::memcpy(ws.data(), raw.data() + 2, wlen * 2);
        return WideToUtf8(ws);
    }
    // UTF-16BE BOM
    if (raw.size() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF) {
        size_t wlen = (raw.size() - 2) / 2;
        std::wstring ws(wlen, L'\0');
        for (size_t i = 0; i < wlen; ++i) {
            ws[i] = static_cast<wchar_t>((static_cast<uint16_t>(raw[2 + i * 2]) << 8) |
                                         static_cast<uint16_t>(raw[2 + i * 2 + 1]));
        }
        return WideToUtf8(ws);
    }
    // UTF-8 BOM
    size_t offset = 0;
    if (raw.size() >= 3 && raw[0] == 0xEF && raw[1] == 0xBB && raw[2] == 0xBF) {
        offset = 3;
    }

    size_t bodyLen = raw.size() - offset;
    char const* bodyPtr = reinterpret_cast<char const*>(raw.data() + offset);

    // Check strict UTF-8 validity first (when no BOM was explicitly UTF-16).
    int validUtf8 = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, bodyPtr, static_cast<int>(bodyLen), nullptr, 0);
    if (validUtf8 > 0) {
        bool looksUtf16LeNoBom = false;
        if (offset == 0 && (bodyLen % 2 == 0) && bodyLen >= 4) {
            size_t zerosOdd = 0;
            size_t pairs = bodyLen / 2;
            for (size_t i = 0; i < pairs; ++i) {
                if (raw[i * 2 + 1] == 0x00) ++zerosOdd;
            }
            if (zerosOdd * 4 >= pairs) looksUtf16LeNoBom = true;
        }
        if (!looksUtf16LeNoBom) {
            return std::string(bodyPtr, bodyLen);
        }
    }

    // Heuristic: BOM-less UTF-16LE
    if (offset == 0 && (bodyLen % 2 == 0) && bodyLen >= 2) {
        size_t zeros = 0;
        for (uint8_t b : raw) {
            if (b == 0x00) ++zeros;
        }
        if (zeros > 0) {
            size_t wlen = bodyLen / 2;
            std::wstring ws(wlen, L'\0');
            std::memcpy(ws.data(), raw.data(), wlen * 2);
            return WideToUtf8(ws);
        }
    }

    // Fallback: Windows ANSI / Shift-JIS (CP_ACP) -> UTF-8
    int wneeded = MultiByteToWideChar(CP_ACP, 0, bodyPtr, static_cast<int>(bodyLen), nullptr, 0);
    if (wneeded > 0) {
        std::wstring ws(static_cast<size_t>(wneeded), L'\0');
        MultiByteToWideChar(CP_ACP, 0, bodyPtr, static_cast<int>(bodyLen), ws.data(), wneeded);
        return WideToUtf8(ws);
    }

    errOut = "文字コードの変換に失敗しました（UTF-8 / UTF-16LE 形式を使用してください）";
    return std::nullopt;
}

std::string NormalizeCrlf(std::string_view s) {
    std::string out;
    out.reserve(s.size() + 64);
    for (size_t i = 0; i < s.size(); ++i) {
        if (s[i] == '\n' && (i == 0 || s[i - 1] != '\r')) {
            out.push_back('\r');
        }
        out.push_back(s[i]);
    }
    return out;
}

bool WriteExportedFile(fs::path const& path, std::string const& utf8Text, bool asUtf16LeBom, std::string& errOut) {
    std::ofstream ofs(path, std::ios::binary | std::ios::trunc);
    if (!ofs) {
        errOut = "保存先ファイルを作成できませんでした";
        return false;
    }
    std::string crlf = NormalizeCrlf(utf8Text);
    if (asUtf16LeBom) {
        std::wstring ws = Utf8ToWide(crlf);
        uint8_t bom[2] = { 0xFF, 0xFE };
        ofs.write(reinterpret_cast<char const*>(bom), 2);
        if (!ws.empty()) {
            ofs.write(reinterpret_cast<char const*>(ws.data()), static_cast<std::streamsize>(ws.size() * 2));
        }
    } else {
        ofs.write(utf8Text.data(), static_cast<std::streamsize>(utf8Text.size()));
    }
    if (!ofs.good()) {
        errOut = "ファイルの書き込みに失敗しました";
        return false;
    }
    return true;
}

// 4x4 supersampled Halfcut 'H' badge icon matching halfcutd::tray_assets
HICON CreateHalfcutIcon(int dim) {
    dim = std::clamp(dim, 16, 64);
    std::vector<uint8_t> bgra(static_cast<size_t>(dim * dim * 4), 0);
    int maskStride = ((dim + 15) / 16) * 2;
    std::vector<uint8_t> andMask(static_cast<size_t>(maskStride * dim), 0);
    float fdim = static_cast<float>(dim);

    auto sample = [](float nx, float ny, float& r, float& g, float& b, float& a) {
        float dx = std::fabs(nx - 0.5f) - 0.24f;
        float dy = std::fabs(ny - 0.5f) - 0.24f;
        float qx = std::max(dx, 0.0f);
        float qy = std::max(dy, 0.0f);
        float outside = std::sqrt(qx * qx + qy * qy) + std::min(std::max(dx, dy), 0.0f) - 0.20f;
        if (outside > 0.0f) { r = g = b = a = 0.0f; return; }
        float t = std::clamp(ny, 0.0f, 1.0f);
        r = 0.145f * (1.0f - t) + 0.118f * t;
        g = 0.388f * (1.0f - t) + 0.227f * t;
        b = 0.922f * (1.0f - t) + 0.541f * t;
        if (outside > -0.045f) {
            r = std::min(r + 0.16f, 1.0f);
            g = std::min(g + 0.20f, 1.0f);
            b = std::min(b + 0.18f, 1.0f);
        }
        bool inY = ny >= 0.23f && ny <= 0.77f;
        bool inL = inY && nx >= 0.25f && nx <= 0.38f;
        bool inR = inY && nx >= 0.62f && nx <= 0.75f;
        bool inB = nx >= 0.36f && nx <= 0.64f && ny >= 0.44f && ny <= 0.56f;
        float diag = (nx - 0.68f) + (ny - 0.24f);
        bool inAcc = nx >= 0.58f && nx <= 0.80f && ny >= 0.18f && ny <= 0.32f && std::fabs(diag) < 0.06f;
        if (inL || inR || inB) { r = 0.98f; g = 0.99f; b = 1.00f; }
        else if (inAcc) { r = 0.220f; g = 0.741f; b = 0.973f; }
        a = 1.0f;
    };

    for (int py = 0; py < dim; ++py) {
        for (int px = 0; px < dim; ++px) {
            float ar = 0, ag = 0, ab = 0, aa = 0;
            for (int sy = 0; sy < 4; ++sy) {
                float ny = (py + (sy + 0.5f) * 0.25f) / fdim;
                for (int sx = 0; sx < 4; ++sx) {
                    float nx = (px + (sx + 0.5f) * 0.25f) / fdim;
                    float r, g, b, a;
                    sample(nx, ny, r, g, b, a);
                    ar += r * a; ag += g * a; ab += b * a; aa += a;
                }
            }
            constexpr float inv = 1.0f / 16.0f;
            uint8_t pb = static_cast<uint8_t>(std::clamp(ab * inv * 255.0f + 0.5f, 0.0f, 255.0f));
            uint8_t pg = static_cast<uint8_t>(std::clamp(ag * inv * 255.0f + 0.5f, 0.0f, 255.0f));
            uint8_t pr = static_cast<uint8_t>(std::clamp(ar * inv * 255.0f + 0.5f, 0.0f, 255.0f));
            uint8_t pa = static_cast<uint8_t>(std::clamp(aa * inv * 255.0f + 0.5f, 0.0f, 255.0f));
            size_t off = static_cast<size_t>((py * dim + px) * 4);
            bgra[off] = pb; bgra[off + 1] = pg; bgra[off + 2] = pr; bgra[off + 3] = pa;
            if (pa == 0) {
                andMask[static_cast<size_t>(py * maskStride + (px >> 3))] |= static_cast<uint8_t>(1u << (7 - (px & 7)));
            }
        }
    }

    BITMAPINFO bmi{};
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = dim;
    bmi.bmiHeader.biHeight = -dim;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    void* bits = nullptr;
    HBITMAP hColor = CreateDIBSection(nullptr, &bmi, DIB_RGB_COLORS, &bits, nullptr, 0);
    if (!hColor || !bits) {
        if (hColor) DeleteObject(hColor);
        return nullptr;
    }
    std::memcpy(bits, bgra.data(), bgra.size());
    HBITMAP hMask = CreateBitmap(dim, dim, 1, 1, andMask.data());
    ICONINFO ii{};
    ii.fIcon = TRUE;
    ii.hbmMask = hMask;
    ii.hbmColor = hColor;
    HICON hIcon = CreateIconIndirect(&ii);
    if (hMask) DeleteObject(hMask);
    DeleteObject(hColor);
    return hIcon;
}

// ============================================================================
// Wire Data Structures (mirror crates/halfcut-ipc/src/lib.rs & codec.rs)
// ============================================================================
struct ImeConfigData {
    bool live_conversion = true;
    bool auto_jpen = true;
    bool prediction_enabled = true;
    bool special_convert_enabled = true;
    bool incognito_mode = false;
    bool initial_ime_enabled = true;
    bool ctrl_double_tap_teach = true;
    uint8_t input_method = 0;       // 0=Romaji, 1=JisKana
    uint8_t keymap_preset = 0;      // 0=Halfcut, 1=MsIme, 2=Google, 3=Atok
    uint8_t punctuation_style = 0;  // 0=、。, 1=，．, 2=、．, 3=，。
    uint8_t space_width = 0;        // 0=Context, 1=Half, 2=Full
    bool show_annotations = true;
    uint8_t candidates_per_page = 9;
    std::vector<std::string> excluded_apps;
};

struct UserLexEntryData {
    std::string raw_key;
    std::string reading_hira;
    std::string surface;
    uint8_t pos = 0;
    std::string comment;
    uint32_t hits = 0;

    bool operator==(UserLexEntryData const& o) const {
        return raw_key == o.raw_key &&
               reading_hira == o.reading_hira &&
               surface == o.surface &&
               pos == o.pos &&
               comment == o.comment &&
               hits == o.hits;
    }
};

struct DaemonSnapshot {
    bool connected = false;
    bool config_supported = false;
    bool lexicon_supported = false;
    std::string active_endpoint;
    std::string version;
    std::string model_path;
    std::string preset;
    uint64_t step = 0;
    uint64_t state_bytes = 0;
    uint64_t committed_clauses = 0;
    uint64_t zbt_updates = 0;
    ImeConfigData config;
    uint8_t forced_mode = 0; // 0=Auto, 1=Hiragana, 2=Katakana, 3=HalfKatakana
    size_t lexicon_entries_count = 0;
    std::vector<UserLexEntryData> lexicon_entries;
};

std::string JoinExcludedApps(std::vector<std::string> const& apps) {
    std::string out;
    for (size_t i = 0; i < apps.size(); ++i) {
        if (i > 0) out += ", ";
        out += apps[i];
    }
    return out;
}

std::vector<std::string> ParseExcludedApps(std::wstring const& text) {
    std::vector<std::string> out;
    std::wstring cur;
    auto flush = [&]() {
        std::wstring trimmed = TrimWide(cur);
        cur.clear();
        if (!trimmed.empty()) {
            out.push_back(WideToUtf8(trimmed));
        }
    };
    for (wchar_t ch : text) {
        if (ch == L',' || ch == L';' || ch == L'\n' || ch == L'\r' || ch == L'\uFF0C' || ch == L'\u3001') {
            flush();
        } else {
            cur.push_back(ch);
        }
    }
    flush();
    return out;
}

// ============================================================================
// Binary HCIP Client (Per-User Named Pipe + TCP Fallback + Auth Handshake)
// ============================================================================
class HalfcutIpc {
public:
    static void PutBool(std::vector<uint8_t>& b, bool v) {
        b.push_back(static_cast<uint8_t>(v ? 1 : 0));
    }

    static void PutU8(std::vector<uint8_t>& b, uint8_t v) {
        b.push_back(v);
    }

    static void PutU32(std::vector<uint8_t>& b, uint32_t v) {
        uint8_t tmp[4];
        std::memcpy(tmp, &v, 4);
        b.insert(b.end(), tmp, tmp + 4);
    }

    static void PutStr(std::vector<uint8_t>& b, std::string const& s) {
        PutU32(b, static_cast<uint32_t>(s.size()));
        b.insert(b.end(), s.begin(), s.end());
    }

    static void PutStrVec(std::vector<uint8_t>& b, std::vector<std::string> const& items) {
        PutU32(b, static_cast<uint32_t>(items.size()));
        for (auto const& item : items) PutStr(b, item);
    }

    static void PutConfig(std::vector<uint8_t>& b, ImeConfigData const& cfg) {
        PutBool(b, cfg.live_conversion);
        PutBool(b, cfg.auto_jpen);
        PutBool(b, cfg.prediction_enabled);
        PutBool(b, cfg.special_convert_enabled);
        PutBool(b, cfg.incognito_mode);
        PutBool(b, cfg.initial_ime_enabled);
        PutBool(b, cfg.ctrl_double_tap_teach);
        PutU8(b, std::min<uint8_t>(cfg.input_method, 1));
        PutU8(b, std::min<uint8_t>(cfg.keymap_preset, 3));
        PutU8(b, std::min<uint8_t>(cfg.punctuation_style, 3));
        PutU8(b, std::min<uint8_t>(cfg.space_width, 2));
        PutBool(b, cfg.show_annotations);
        PutU8(b, std::clamp<uint8_t>(cfg.candidates_per_page, 5, 9));
        PutStrVec(b, cfg.excluded_apps);
    }

    struct Reader {
        std::vector<uint8_t> const& buf;
        size_t pos = 0;

        bool GetU8(uint8_t& out) {
            if (pos + 1 > buf.size()) return false;
            out = buf[pos++];
            return true;
        }
        bool GetBool(bool& out) {
            uint8_t v = 0;
            if (!GetU8(v) || v > 1) return false;
            out = (v != 0);
            return true;
        }
        bool GetU32(uint32_t& out) {
            if (pos + 4 > buf.size()) return false;
            std::memcpy(&out, buf.data() + pos, 4);
            pos += 4;
            return true;
        }
        bool GetU64(uint64_t& out) {
            if (pos + 8 > buf.size()) return false;
            std::memcpy(&out, buf.data() + pos, 8);
            pos += 8;
            return true;
        }
        bool GetStr(std::string& out) {
            uint32_t n = 0;
            if (!GetU32(n) || n > kMaxFrameLen || pos + n > buf.size()) return false;
            out.assign(reinterpret_cast<char const*>(buf.data() + pos), n);
            pos += n;
            return true;
        }
        bool GetStrVec(std::vector<std::string>& out) {
            uint32_t count = 0;
            if (!GetU32(count)) return false;
            size_t rem = buf.size() - pos;
            if (count > 65536u || count > rem / 4) return false;
            out.clear();
            out.reserve(count);
            for (uint32_t i = 0; i < count; ++i) {
                std::string s;
                if (!GetStr(s)) return false;
                out.push_back(std::move(s));
            }
            return true;
        }
        bool GetConfig(ImeConfigData& cfg) {
            if (!GetBool(cfg.live_conversion) ||
                !GetBool(cfg.auto_jpen) ||
                !GetBool(cfg.prediction_enabled) ||
                !GetBool(cfg.special_convert_enabled) ||
                !GetBool(cfg.incognito_mode) ||
                !GetBool(cfg.initial_ime_enabled) ||
                !GetBool(cfg.ctrl_double_tap_teach) ||
                !GetU8(cfg.input_method) || cfg.input_method > 1 ||
                !GetU8(cfg.keymap_preset) || cfg.keymap_preset > 3 ||
                !GetU8(cfg.punctuation_style) || cfg.punctuation_style > 3 ||
                !GetU8(cfg.space_width) || cfg.space_width > 2 ||
                !GetBool(cfg.show_annotations) ||
                !GetU8(cfg.candidates_per_page) ||
                !GetStrVec(cfg.excluded_apps)) {
                return false;
            }
            cfg.candidates_per_page = std::clamp<uint8_t>(cfg.candidates_per_page, 5, 9);
            return true;
        }
        bool GetUserLexEntry(UserLexEntryData& e) {
            if (!GetStr(e.raw_key) ||
                !GetStr(e.reading_hira) ||
                !GetStr(e.surface) ||
                !GetU8(e.pos) || e.pos > 16 ||
                !GetStr(e.comment) ||
                !GetU32(e.hits)) {
                return false;
            }
            return true;
        }
        bool GetUserLexVec(std::vector<UserLexEntryData>& out) {
            uint32_t count = 0;
            if (!GetU32(count)) return false;
            size_t rem = buf.size() - pos;
            if (count > 65536u || count > rem / 21) return false;
            out.clear();
            out.reserve(count);
            for (uint32_t i = 0; i < count; ++i) {
                UserLexEntryData e;
                if (!GetUserLexEntry(e)) return false;
                out.push_back(std::move(e));
            }
            return true;
        }
    };

    class Connection {
    public:
        Connection() = default;
        ~Connection() { Close(); }
        Connection(Connection const&) = delete;
        Connection& operator=(Connection const&) = delete;
        Connection(Connection&& o) noexcept
            : m_pipe(o.m_pipe), m_sock(o.m_sock), m_activeEndpoint(std::move(o.m_activeEndpoint)) {
            o.m_pipe = INVALID_HANDLE_VALUE;
            o.m_sock = INVALID_SOCKET;
        }
        Connection& operator=(Connection&& o) noexcept {
            if (this != &o) {
                Close();
                m_pipe = o.m_pipe;
                m_sock = o.m_sock;
                m_activeEndpoint = std::move(o.m_activeEndpoint);
                o.m_pipe = INVALID_HANDLE_VALUE;
                o.m_sock = INVALID_SOCKET;
            }
            return *this;
        }

        std::string const& ActiveEndpoint() const { return m_activeEndpoint; }

        void Close() {
            if (m_pipe != INVALID_HANDLE_VALUE) {
                CloseHandle(m_pipe);
                m_pipe = INVALID_HANDLE_VALUE;
            }
            if (m_sock != INVALID_SOCKET) {
                closesocket(m_sock);
                m_sock = INVALID_SOCKET;
            }
        }

        static std::optional<Connection> Open(EndpointTarget const& target, std::string* errOut = nullptr) {
            Connection conn;
            std::string firstErr;
            if (IsPipeEndpoint(target.endpoint)) {
                if (conn.ConnectPipe(NormalizePipeName(target.endpoint), 500, &firstErr)) {
                    conn.m_activeEndpoint = NormalizePipeName(target.endpoint);
                    if (!conn.AuthenticateIfNeeded(errOut)) return std::nullopt;
                    return conn;
                }
                if (target.allowTcpFallback) {
                    std::string tcpErr;
                    if (conn.ConnectTcp(kFallbackTcpEndpoint, 350, &tcpErr)) {
                        conn.m_activeEndpoint = kFallbackTcpEndpoint;
                        if (!conn.AuthenticateIfNeeded(errOut)) return std::nullopt;
                        return conn;
                    }
                    if (errOut) *errOut = firstErr.empty() ? tcpErr : firstErr;
                    return std::nullopt;
                }
                if (errOut) *errOut = firstErr;
                return std::nullopt;
            } else {
                if (conn.ConnectTcp(target.endpoint, 400, &firstErr)) {
                    conn.m_activeEndpoint = target.endpoint;
                    if (!conn.AuthenticateIfNeeded(errOut)) return std::nullopt;
                    return conn;
                }
                if (errOut) *errOut = firstErr;
                return std::nullopt;
            }
        }

        std::optional<std::vector<uint8_t>> Exchange(std::vector<uint8_t> const& reqPayload, std::string* errOut = nullptr) {
            if (reqPayload.size() > kMaxFrameLen) {
                if (errOut) *errOut = "IPC ペイロード上限を超過しました";
                return std::nullopt;
            }
            uint8_t header[8] = { 'H', 'C', 'I', 'P', 0, 0, 0, 0 };
            uint32_t len = static_cast<uint32_t>(reqPayload.size());
            std::memcpy(header + 4, &len, 4);

            if (!WriteAll(header, 8) || (!reqPayload.empty() && !WriteAll(reqPayload.data(), reqPayload.size()))) {
                if (errOut) *errOut = "IPC リクエスト送信に失敗しました";
                return std::nullopt;
            }

            uint8_t respHdr[8]{};
            if (!ReadAll(respHdr, 8) || std::memcmp(respHdr, "HCIP", 4) != 0) {
                if (errOut) *errOut = "IPC レスポンスヘッダが不正です";
                return std::nullopt;
            }
            uint32_t respLen = 0;
            std::memcpy(&respLen, respHdr + 4, 4);
            if (respLen > kMaxFrameLen) {
                if (errOut) *errOut = "IPC レスポンスサイズ上限を超過しました";
                return std::nullopt;
            }
            std::vector<uint8_t> resp(respLen);
            if (respLen > 0 && !ReadAll(resp.data(), respLen)) {
                if (errOut) *errOut = "IPC レスポンス受信が中断されました";
                return std::nullopt;
            }
            return resp;
        }

    private:
        HANDLE m_pipe = INVALID_HANDLE_VALUE;
        SOCKET m_sock = INVALID_SOCKET;
        std::string m_activeEndpoint;
        DWORD m_ioTimeoutMs = 4000;

        bool AuthenticateIfNeeded(std::string* errOut) {
            TokenLoadResult tok = LoadAuthToken();
            if (tok.status == TokenLoadStatus::NotFound) {
                return true;
            }
            if (tok.status == TokenLoadStatus::Error) {
                if (errOut) *errOut = tok.errorMsg;
                return false;
            }
            std::vector<uint8_t> req;
            req.reserve(1 + kAuthTokenLen);
            req.push_back(REQ_AUTHENTICATE);
            req.insert(req.end(), tok.token.begin(), tok.token.end());
            auto resp = Exchange(req, errOut);
            if (!resp || resp->empty()) {
                if (errOut && errOut->empty()) *errOut = "IPC 認証応答が空です";
                return false;
            }
            if ((*resp)[0] == RESP_ACK) return true;
            if ((*resp)[0] == RESP_ERROR) {
                Reader r{ *resp, 1 };
                std::string msg;
                if (r.GetStr(msg)) {
                    if (errOut) *errOut = "IPC 認証失敗: " + msg;
                } else {
                    if (errOut) *errOut = "IPC 認証に失敗しました";
                }
                return false;
            }
            if (errOut) *errOut = "IPC 認証の応答が不正です";
            return false;
        }

        bool ConnectPipe(std::string const& pipeName, DWORD timeoutMs, std::string* errOut) {
            std::wstring pipeW = Utf8ToWide(pipeName);
            auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeoutMs);

            for (;;) {
                HANDLE h = CreateFileW(
                    pipeW.c_str(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    nullptr,
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    nullptr);
                if (h != INVALID_HANDLE_VALUE) {
                    m_pipe = h;
                    return true;
                }
                DWORD err = GetLastError();
                if (err != ERROR_PIPE_BUSY) {
                    if (errOut) *errOut = "halfcutd Named Pipe に接続できません";
                    return false;
                }
                auto now = std::chrono::steady_clock::now();
                if (now >= deadline) {
                    if (errOut) *errOut = "halfcutd Named Pipe 接続がタイムアウトしました";
                    return false;
                }
                auto remMs = std::chrono::duration_cast<std::chrono::milliseconds>(deadline - now).count();
                DWORD waitMs = static_cast<DWORD>(std::clamp<long long>(remMs, 1, 500));
                if (!WaitNamedPipeW(pipeW.c_str(), waitMs)) {
                    DWORD werr = GetLastError();
                    if (werr == ERROR_SEM_TIMEOUT) {
                        if (errOut) *errOut = "halfcutd Named Pipe 接続がタイムアウトしました";
                        return false;
                    }
                    if (werr != ERROR_PIPE_BUSY) {
                        if (errOut) *errOut = "halfcutd Named Pipe の待機に失敗しました";
                        return false;
                    }
                }
            }
        }

        bool ConnectTcp(std::string const& endpoint, DWORD connectTimeoutMs, std::string* errOut) {
            std::string ep = endpoint;
            if (ep.rfind("tcp://", 0) == 0) ep.erase(0, 6);

            std::string host = "127.0.0.1";
            uint16_t port = 41919;
            auto colon = ep.rfind(':');
            if (colon != std::string::npos) {
                host = ep.substr(0, colon);
                int p = std::atoi(ep.substr(colon + 1).c_str());
                if (p > 0 && p <= 65535) port = static_cast<uint16_t>(p);
            }

            SOCKET sock = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
            if (sock == INVALID_SOCKET) {
                if (errOut) *errOut = "ソケット作成に失敗しました";
                return false;
            }

            u_long nonBlocking = 1;
            ioctlsocket(sock, FIONBIO, &nonBlocking);

            sockaddr_in addr{};
            addr.sin_family = AF_INET;
            addr.sin_port = htons(port);
            if (inet_pton(AF_INET, host.c_str(), &addr.sin_addr) != 1) {
                addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
            }

            int cr = connect(sock, reinterpret_cast<sockaddr*>(&addr), sizeof(addr));
            if (cr == SOCKET_ERROR) {
                int werr = WSAGetLastError();
                if (werr != WSAEWOULDBLOCK && werr != WSAEINPROGRESS) {
                    closesocket(sock);
                    if (errOut) *errOut = "halfcutd デーモンに接続できません";
                    return false;
                }
                fd_set wfds;
                FD_ZERO(&wfds);
                FD_SET(sock, &wfds);
                timeval tv{ 0, static_cast<long>(connectTimeoutMs) * 1000L };
                if (select(0, nullptr, &wfds, nullptr, &tv) <= 0) {
                    closesocket(sock);
                    if (errOut) *errOut = "halfcutd 接続がタイムアウトしました";
                    return false;
                }
                int soErr = 0;
                int soLen = sizeof(soErr);
                if (getsockopt(sock, SOL_SOCKET, SO_ERROR, reinterpret_cast<char*>(&soErr), &soLen) != 0 || soErr != 0) {
                    closesocket(sock);
                    if (errOut) *errOut = "halfcutd デーモンに接続できません";
                    return false;
                }
            }

            nonBlocking = 0;
            ioctlsocket(sock, FIONBIO, &nonBlocking);
            DWORD ioTimeoutMs = m_ioTimeoutMs;
            setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, reinterpret_cast<char const*>(&ioTimeoutMs), sizeof(ioTimeoutMs));
            setsockopt(sock, SOL_SOCKET, SO_SNDTIMEO, reinterpret_cast<char const*>(&ioTimeoutMs), sizeof(ioTimeoutMs));
            BOOL nodelay = TRUE;
            setsockopt(sock, IPPROTO_TCP, TCP_NODELAY, reinterpret_cast<char const*>(&nodelay), sizeof(nodelay));

            m_sock = sock;
            return true;
        }

        bool OverlappedIo(bool isRead, void* buf, DWORD len, DWORD& transferred) {
            transferred = 0;
            HANDLE hEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
            if (!hEvent) return false;
            OVERLAPPED ov{};
            ov.hEvent = hEvent;

            BOOL ok = isRead
                ? ReadFile(m_pipe, buf, len, &transferred, &ov)
                : WriteFile(m_pipe, buf, len, &transferred, &ov);

            if (ok) {
                BOOL res = GetOverlappedResult(m_pipe, &ov, &transferred, FALSE);
                CloseHandle(hEvent);
                return res != FALSE && transferred > 0;
            }
            DWORD err = GetLastError();
            if (err != ERROR_IO_PENDING) {
                CloseHandle(hEvent);
                return false;
            }
            DWORD waitRes = WaitForSingleObject(hEvent, m_ioTimeoutMs);
            if (waitRes == WAIT_OBJECT_0) {
                BOOL res = GetOverlappedResult(m_pipe, &ov, &transferred, FALSE);
                CloseHandle(hEvent);
                return res != FALSE && transferred > 0;
            }
            CancelIoEx(m_pipe, &ov);
            GetOverlappedResult(m_pipe, &ov, &transferred, TRUE);
            CloseHandle(hEvent);
            return false;
        }

        bool WriteAll(uint8_t const* ptr, size_t n) {
            size_t sent = 0;
            if (m_pipe != INVALID_HANDLE_VALUE) {
                while (sent < n) {
                    DWORD chunk = static_cast<DWORD>(std::min<size_t>(n - sent, 65536));
                    DWORD written = 0;
                    if (!OverlappedIo(false, const_cast<uint8_t*>(ptr + sent), chunk, written)) return false;
                    sent += written;
                }
                return true;
            }
            while (sent < n) {
                int r = send(m_sock, reinterpret_cast<char const*>(ptr + sent), static_cast<int>(n - sent), 0);
                if (r <= 0) return false;
                sent += static_cast<size_t>(r);
            }
            return true;
        }

        bool ReadAll(uint8_t* ptr, size_t n) {
            size_t got = 0;
            if (m_pipe != INVALID_HANDLE_VALUE) {
                while (got < n) {
                    DWORD chunk = static_cast<DWORD>(std::min<size_t>(n - got, 65536));
                    DWORD nread = 0;
                    if (!OverlappedIo(true, ptr + got, chunk, nread)) return false;
                    got += nread;
                }
                return true;
            }
            while (got < n) {
                int r = recv(m_sock, reinterpret_cast<char*>(ptr + got), static_cast<int>(n - got), 0);
                if (r <= 0) return false;
                got += static_cast<size_t>(r);
            }
            return true;
        }
    };

    static std::optional<std::vector<uint8_t>> Call(EndpointTarget const& target, std::vector<uint8_t> const& reqPayload, std::string* errOut = nullptr) {
        auto conn = Connection::Open(target, errOut);
        if (!conn) return std::nullopt;
        g_activeEndpoint = conn->ActiveEndpoint();
        return conn->Exchange(reqPayload, errOut);
    }

    static std::optional<std::string> ExtractErrorIfAny(std::vector<uint8_t> const& resp) {
        if (!resp.empty() && resp[0] == RESP_ERROR) {
            Reader r{ resp, 1 };
            std::string msg;
            if (r.GetStr(msg)) return msg;
            return std::string("デーモンエラーが発生しました");
        }
        return std::nullopt;
    }

    static DaemonSnapshot QuerySnapshot(EndpointTarget const& target) {
        DaemonSnapshot snap;
        snap.active_endpoint = target.endpoint;
        snap.lexicon_entries_count = CountUserLexiconEntries(ResolveUserDataDir() / L"user_lexicon.tsv");

        auto conn = Connection::Open(target, nullptr);
        if (!conn) {
            return snap;
        }
        snap.active_endpoint = conn->ActiveEndpoint();
        g_activeEndpoint = snap.active_endpoint;

        auto infoResp = conn->Exchange({ REQ_GET_DAEMON_INFO });
        if (!infoResp || infoResp->empty() || (*infoResp)[0] != RESP_DAEMON_INFO) {
            return snap;
        }
        Reader r{ *infoResp, 1 };
        if (!r.GetStr(snap.version) || !r.GetStr(snap.model_path) || !r.GetStr(snap.preset) ||
            !r.GetU64(snap.step) || !r.GetU64(snap.state_bytes) ||
            !r.GetU64(snap.committed_clauses) || !r.GetU64(snap.zbt_updates)) {
            return snap;
        }
        snap.connected = true;

        if (auto cfgResp = conn->Exchange({ REQ_GET_CONFIG }); cfgResp && !cfgResp->empty() && (*cfgResp)[0] == RESP_CONFIG) {
            Reader cr{ *cfgResp, 1 };
            if (cr.GetConfig(snap.config)) {
                snap.config_supported = true;
            }
        }
        if (!snap.config_supported) {
            if (auto modeResp = conn->Exchange({ REQ_GET_IME_MODE }); modeResp && modeResp->size() >= 3 && (*modeResp)[0] == RESP_IME_MODE) {
                snap.config.live_conversion = (*modeResp)[1] != 0;
                snap.config.auto_jpen = (*modeResp)[2] != 0;
            }
        }

        if (auto forcedResp = conn->Exchange({ REQ_GET_FORCED_INPUT_MODE }); forcedResp && forcedResp->size() >= 2 && (*forcedResp)[0] == RESP_FORCED_INPUT_MODE) {
            snap.forced_mode = std::min<uint8_t>((*forcedResp)[1], 3);
        }

        if (auto lexResp = conn->Exchange({ REQ_LIST_USER_LEXICON }); lexResp && !lexResp->empty() && (*lexResp)[0] == RESP_USER_LEXICON) {
            Reader lr{ *lexResp, 1 };
            if (lr.GetUserLexVec(snap.lexicon_entries)) {
                snap.lexicon_supported = true;
                snap.lexicon_entries_count = snap.lexicon_entries.size();
            }
        }
        return snap;
    }
};

LRESULT CALLBACK MinSizeWndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
    if (msg == WM_GETMINMAXINFO && lParam != 0) {
        UINT dpi = GetDpiForWindow(hwnd);
        if (dpi < 72) dpi = 96;
        auto scale = [dpi](int px) { return (px * static_cast<int>(dpi) + 48) / 96; };
        auto* mmi = reinterpret_cast<MINMAXINFO*>(lParam);
        mmi->ptMinTrackSize.x = scale(820);
        mmi->ptMinTrackSize.y = scale(560);
        return 0;
    }
    WNDPROC orig = g_origWinUiWndProc;
    if (msg == WM_NCDESTROY && orig) {
        SetWindowLongPtrW(hwnd, GWLP_WNDPROC, reinterpret_cast<LONG_PTR>(orig));
        g_origWinUiWndProc = nullptr;
    }
    return orig ? CallWindowProcW(orig, hwnd, msg, wParam, lParam) : DefWindowProcW(hwnd, msg, wParam, lParam);
}

std::wstring BuildMainWindowXaml() {
    HMODULE hMod = GetModuleHandleW(nullptr);
    HRSRC hRes = FindResourceW(hMod, MAKEINTRESOURCEW(101), RT_RCDATA);
    if (!hRes) return {};
    HGLOBAL hData = LoadResource(hMod, hRes);
    if (!hData) return {};
    DWORD sz = SizeofResource(hMod, hRes);
    char const* ptr = static_cast<char const*>(LockResource(hData));
    if (!ptr || sz == 0) return {};
    if (sz >= 3 &&
        static_cast<uint8_t>(ptr[0]) == 0xEF &&
        static_cast<uint8_t>(ptr[1]) == 0xBB &&
        static_cast<uint8_t>(ptr[2]) == 0xBF) {
        ptr += 3;
        sz -= 3;
    }
    return Utf8ToWide(std::string_view(ptr, sz));
}

// ============================================================================
// WinUI 3 Application Implementation
// ============================================================================
struct HalfcutSettingsApp : ApplicationT<HalfcutSettingsApp, IXamlMetadataProvider> {
    XamlTypeInfo::XamlControlsXamlMetaDataProvider m_provider;
    Window m_window{ nullptr };
    HWND m_hwnd{ nullptr };
    HWND m_activatorHwnd{ nullptr };
    HICON m_iconBig{ nullptr };
    HICON m_iconSmall{ nullptr };
    DispatcherQueue m_dispatcher{ nullptr };
    DispatcherQueueTimer m_pollTimer{ nullptr };
    bool m_suppressEvents{ false };
    bool m_configSupported{ false };
    ImeConfigData m_currentConfig;
    std::vector<UserLexEntryData> m_lexiconEntries;

    // Cached XAML control references
    FrameworkElement m_root{ nullptr };
    NavigationView m_navView{ nullptr };
    TextBlock m_pageTitle{ nullptr };
    TextBlock m_pageSubtitle{ nullptr };
    InfoBar m_infoBar{ nullptr };
    winrt::Microsoft::UI::Xaml::Shapes::Ellipse m_footerDot{ nullptr };
    TextBlock m_footerTitle{ nullptr };
    TextBlock m_footerMode{ nullptr };

    StackPanel m_pageInput{ nullptr };
    StackPanel m_pageLearning{ nullptr };
    StackPanel m_pageShortcuts{ nullptr };
    StackPanel m_pageSystem{ nullptr };

    // Page 1: Input & Conversion
    ToggleSwitch m_liveToggle{ nullptr };
    ToggleSwitch m_autoJpEnToggle{ nullptr };
    ToggleSwitch m_predictionToggle{ nullptr };
    ToggleSwitch m_specialConvertToggle{ nullptr };
    ToggleSwitch m_incognitoToggle{ nullptr };
    ComboBox m_initialImeCombo{ nullptr };
    ComboBox m_forcedModeCombo{ nullptr };
    ComboBox m_inputMethodCombo{ nullptr };
    ComboBox m_keymapPresetCombo{ nullptr };
    ToggleSwitch m_ctrlDoubleTapToggle{ nullptr };
    ComboBox m_punctuationCombo{ nullptr };
    ComboBox m_spaceWidthCombo{ nullptr };
    ToggleSwitch m_showAnnotationsToggle{ nullptr };
    ComboBox m_candidatesPerPageCombo{ nullptr };
    TextBox m_excludedAppsBox{ nullptr };
    Button m_saveExcludedAppsBtn{ nullptr };
    Button m_openRomajiTableBtn{ nullptr };
    Button m_resetSessionBtn{ nullptr };
    Button m_resetLearningBtn{ nullptr };

    // Page 2: Learning & User Lexicon
    TextBlock m_metricCommitted{ nullptr };
    TextBlock m_metricZbt{ nullptr };
    TextBlock m_metricLexicon{ nullptr };
    TextBox m_teachReadingBox{ nullptr };
    TextBox m_teachSurfaceBox{ nullptr };
    ComboBox m_teachPosCombo{ nullptr };
    TextBox m_teachCommentBox{ nullptr };
    Button m_teachAddBtn{ nullptr };
    Button m_refreshLexiconBtn{ nullptr };
    Button m_removeLexiconBtn{ nullptr };
    ListView m_lexiconListView{ nullptr };
    TextBlock m_lexiconEmptyText{ nullptr };
    Button m_importLexiconBtn{ nullptr };
    ComboBox m_exportFormatCombo{ nullptr };
    Button m_exportLexiconBtn{ nullptr };
    Button m_openFolderBtn{ nullptr };
    Button m_editLexiconBtn{ nullptr };
    Button m_reloadLexiconBtn{ nullptr };
    Button m_saveZbtBtn{ nullptr };

    // Page 4: Model & System
    TextBlock m_sysVersion{ nullptr };
    TextBlock m_sysPreset{ nullptr };
    TextBlock m_sysModelPath{ nullptr };
    TextBlock m_sysMemory{ nullptr };
    TextBlock m_sysEndpoint{ nullptr };
    TextBlock m_updateStatusText{ nullptr };
    Button m_checkUpdateBtn{ nullptr };
    Button m_applyUpdateBtn{ nullptr };
    Button m_reloadModelBtn{ nullptr };
    Button m_exitDaemonBtn{ nullptr };
    std::string m_currentVersion{ "0.1.20" };
    std::string m_pendingUpdateTag;

    IXamlType GetXamlType(Windows::UI::Xaml::Interop::TypeName const& type) {
        return m_provider.GetXamlType(type);
    }
    IXamlType GetXamlType(hstring const& fullName) {
        return m_provider.GetXamlType(fullName);
    }
    com_array<XmlnsDefinition> GetXmlnsDefinitions() {
        return m_provider.GetXmlnsDefinitions();
    }

    template <typename T>
    T Find(wchar_t const* name) {
        auto obj = m_root.FindName(name);
        if (!obj) {
            std::fprintf(stderr, "Missing XAML element: %ls\n", name);
            std::abort();
        }
        return obj.as<T>();
    }

    void ShowBanner(std::wstring const& message, bool isError) {
        m_infoBar.Title(isError ? L"エラー" : L"完了");
        m_infoBar.Message(message);
        m_infoBar.Severity(isError ? InfoBarSeverity::Error : InfoBarSeverity::Success);
        m_infoBar.IsOpen(true);
    }

    void SetConfigControlsEnabled(bool connected, bool configSupported) {
        m_liveToggle.IsEnabled(connected);
        m_autoJpEnToggle.IsEnabled(connected);
        m_forcedModeCombo.IsEnabled(connected);

        bool adv = connected && configSupported;
        m_predictionToggle.IsEnabled(adv);
        m_specialConvertToggle.IsEnabled(adv);
        m_incognitoToggle.IsEnabled(adv);
        m_initialImeCombo.IsEnabled(adv);
        m_inputMethodCombo.IsEnabled(adv);
        m_keymapPresetCombo.IsEnabled(adv);
        m_ctrlDoubleTapToggle.IsEnabled(adv);
        m_punctuationCombo.IsEnabled(adv);
        m_spaceWidthCombo.IsEnabled(adv);
        m_showAnnotationsToggle.IsEnabled(adv);
        m_candidatesPerPageCombo.IsEnabled(adv);
        m_excludedAppsBox.IsEnabled(adv);
        m_saveExcludedAppsBtn.IsEnabled(adv);
        m_resetLearningBtn.IsEnabled(connected);
        m_resetSessionBtn.IsEnabled(connected);
    }

    UIElement BuildLexiconRow(UserLexEntryData const& e) {
        Grid row;
        row.Padding(ThicknessHelper::FromLengths(4, 6, 4, 6));
        row.ColumnSpacing(8);
        row.HorizontalAlignment(HorizontalAlignment::Stretch);

        auto addCol = [&](double widthPx, bool star) {
            ColumnDefinition col;
            GridLength gl;
            gl.Value = widthPx;
            gl.GridUnitType = star ? GridUnitType::Star : GridUnitType::Pixel;
            col.Width(gl);
            row.ColumnDefinitions().Append(col);
        };
        addCol(150, false);
        addCol(160, false);
        addCol(125, false);
        addCol(1.0, true);
        addCol(52, false);

        std::wstring readingDisplay = Utf8ToWide(!e.reading_hira.empty() ? e.reading_hira : e.raw_key);
        if (!e.reading_hira.empty() && !e.raw_key.empty() && e.reading_hira != e.raw_key) {
            readingDisplay += L" (" + Utf8ToWide(e.raw_key) + L")";
        }

        auto makeCell = [&](std::wstring const& text, int colIdx, bool rightAlign, bool muted) {
            TextBlock tb;
            tb.Text(text);
            tb.FontSize(13);
            tb.TextTrimming(TextTrimming::CharacterEllipsis);
            tb.VerticalAlignment(VerticalAlignment::Center);
            if (rightAlign) tb.HorizontalAlignment(HorizontalAlignment::Right);
            if (muted) tb.Opacity(0.75);
            Grid::SetColumn(tb, colIdx);
            row.Children().Append(tb);
        };

        makeCell(readingDisplay, 0, false, false);
        makeCell(Utf8ToWide(e.surface), 1, false, false);
        makeCell(PosLabel(e.pos), 2, false, true);
        makeCell(Utf8ToWide(e.comment), 3, false, true);
        makeCell(std::to_wstring(e.hits), 4, true, true);
        return row;
    }

    void UpdateLexiconListView(std::vector<UserLexEntryData> const& entries) {
        if (entries == m_lexiconEntries &&
            m_lexiconListView.Items().Size() == static_cast<uint32_t>(entries.size())) {
            m_lexiconEmptyText.Visibility(entries.empty() ? Visibility::Visible : Visibility::Collapsed);
            return;
        }
        int32_t prevSel = m_lexiconListView.SelectedIndex();
        m_lexiconEntries = entries;
        auto items = m_lexiconListView.Items();
        items.Clear();
        for (auto const& e : m_lexiconEntries) {
            items.Append(BuildLexiconRow(e));
        }
        m_lexiconEmptyText.Visibility(m_lexiconEntries.empty() ? Visibility::Visible : Visibility::Collapsed);
        if (prevSel >= 0 && prevSel < static_cast<int32_t>(m_lexiconEntries.size())) {
            m_lexiconListView.SelectedIndex(prevSel);
        } else {
            m_lexiconListView.SelectedIndex(-1);
        }
        m_removeLexiconBtn.IsEnabled(m_lexiconListView.SelectedIndex() >= 0);
    }

    void ApplySnapshotToUi(DaemonSnapshot const& snap) {
        m_suppressEvents = true;
        std::string epDisplay = !snap.active_endpoint.empty() ? snap.active_endpoint : ResolveEndpointTarget().endpoint;
        m_sysEndpoint.Text(Utf8ToWide(epDisplay));
        m_metricLexicon.Text(std::to_wstring(snap.lexicon_entries_count) + L" 語");

        if (!snap.connected) {
            m_footerTitle.Text(L"デーモン未接続");
            m_footerMode.Text(L"halfcutd が停止しています");
            m_footerDot.Fill(SolidColorBrush(Microsoft::UI::ColorHelper::FromArgb(255, 241, 112, 122)));
            m_configSupported = false;
            SetConfigControlsEnabled(false, false);
            m_suppressEvents = false;
            return;
        }

        m_footerDot.Fill(SolidColorBrush(Microsoft::UI::ColorHelper::FromArgb(255, 108, 203, 95)));
        m_configSupported = snap.config_supported;
        m_currentConfig = snap.config;
        SetConfigControlsEnabled(true, snap.config_supported);

        m_footerTitle.Text(snap.config.incognito_mode ? L"シークレット稼働中" : L"エンジン稼働中");
        std::wstring modeLabel;
        switch (snap.forced_mode) {
            case 1: modeLabel = L"既定: ひらがな固定"; break;
            case 2: modeLabel = L"既定: カタカナ固定"; break;
            case 3: modeLabel = L"既定: 半角ｶﾀｶﾅ固定"; break;
            default:
                if (snap.config.live_conversion && snap.config.auto_jpen) modeLabel = L"ライブ漢字 · 自動日英";
                else if (snap.config.live_conversion) modeLabel = L"ライブ漢字変換";
                else if (snap.config.auto_jpen) modeLabel = L"手動変換 · 自動日英";
                else modeLabel = L"手動変換モード";
                break;
        }
        m_footerMode.Text(modeLabel);

        m_liveToggle.IsOn(snap.config.live_conversion);
        m_autoJpEnToggle.IsOn(snap.config.auto_jpen);
        m_predictionToggle.IsOn(snap.config.prediction_enabled);
        m_specialConvertToggle.IsOn(snap.config.special_convert_enabled);
        m_incognitoToggle.IsOn(snap.config.incognito_mode);
        m_ctrlDoubleTapToggle.IsOn(snap.config.ctrl_double_tap_teach);
        m_showAnnotationsToggle.IsOn(snap.config.show_annotations);

        if (!m_initialImeCombo.IsDropDownOpen()) {
            m_initialImeCombo.SelectedIndex(snap.config.initial_ime_enabled ? 1 : 0);
        }
        if (!m_forcedModeCombo.IsDropDownOpen()) {
            m_forcedModeCombo.SelectedIndex(static_cast<int32_t>(snap.forced_mode));
        }
        if (!m_inputMethodCombo.IsDropDownOpen()) {
            m_inputMethodCombo.SelectedIndex(static_cast<int32_t>(std::min<uint8_t>(snap.config.input_method, 1)));
        }
        if (!m_keymapPresetCombo.IsDropDownOpen()) {
            m_keymapPresetCombo.SelectedIndex(static_cast<int32_t>(std::min<uint8_t>(snap.config.keymap_preset, 3)));
        }
        if (!m_punctuationCombo.IsDropDownOpen()) {
            m_punctuationCombo.SelectedIndex(static_cast<int32_t>(std::min<uint8_t>(snap.config.punctuation_style, 3)));
        }
        if (!m_spaceWidthCombo.IsDropDownOpen()) {
            m_spaceWidthCombo.SelectedIndex(static_cast<int32_t>(std::min<uint8_t>(snap.config.space_width, 2)));
        }
        if (!m_candidatesPerPageCombo.IsDropDownOpen()) {
            int32_t cidx = static_cast<int32_t>(std::clamp<uint8_t>(snap.config.candidates_per_page, 5, 9)) - 5;
            m_candidatesPerPageCombo.SelectedIndex(cidx);
        }
        if (m_excludedAppsBox.FocusState() == FocusState::Unfocused) {
            std::wstring joined = Utf8ToWide(JoinExcludedApps(snap.config.excluded_apps));
            if (std::wstring(m_excludedAppsBox.Text().c_str()) != joined) {
                m_excludedAppsBox.Text(joined);
            }
        }

        m_metricCommitted.Text(std::to_wstring(snap.committed_clauses));
        m_metricZbt.Text(std::to_wstring(snap.zbt_updates));

        if (snap.lexicon_supported) {
            UpdateLexiconListView(snap.lexicon_entries);
        }

        if (!snap.version.empty()) {
            m_currentVersion = snap.version;
        }
        m_sysVersion.Text(L"v" + Utf8ToWide(snap.version));
        m_sysPreset.Text(Utf8ToWide(snap.preset) + L" (step " + std::to_wstring(snap.step) + L")");
        m_sysModelPath.Text(Utf8ToWide(snap.model_path));

        wchar_t memBuf[96]{};
        double mib = static_cast<double>(snap.state_bytes) / (1024.0 * 1024.0);
        std::swprintf(memBuf, std::size(memBuf), L"%.2f MiB (O(1) 定数状態)", mib);
        m_sysMemory.Text(memBuf);

        m_suppressEvents = false;
    }

    void RefreshAsync() {
        auto disp = m_dispatcher;
        EndpointTarget target = ResolveEndpointTarget();
        std::thread([this, disp, target]() {
            auto snap = HalfcutIpc::QuerySnapshot(target);
            disp.TryEnqueue([this, snap]() {
                if (m_root) ApplySnapshotToUi(snap);
            });
        }).detach();
    }

    ImeConfigData GatherConfigFromUi() {
        ImeConfigData cfg = m_currentConfig;
        cfg.live_conversion = m_liveToggle.IsOn();
        cfg.auto_jpen = m_autoJpEnToggle.IsOn();
        cfg.prediction_enabled = m_predictionToggle.IsOn();
        cfg.special_convert_enabled = m_specialConvertToggle.IsOn();
        cfg.incognito_mode = m_incognitoToggle.IsOn();
        cfg.ctrl_double_tap_teach = m_ctrlDoubleTapToggle.IsOn();
        cfg.show_annotations = m_showAnnotationsToggle.IsOn();

        int32_t initIdx = m_initialImeCombo.SelectedIndex();
        if (initIdx >= 0) cfg.initial_ime_enabled = (initIdx == 1);

        int32_t imIdx = m_inputMethodCombo.SelectedIndex();
        if (imIdx >= 0 && imIdx <= 1) cfg.input_method = static_cast<uint8_t>(imIdx);

        int32_t kmIdx = m_keymapPresetCombo.SelectedIndex();
        if (kmIdx >= 0 && kmIdx <= 3) cfg.keymap_preset = static_cast<uint8_t>(kmIdx);

        int32_t puncIdx = m_punctuationCombo.SelectedIndex();
        if (puncIdx >= 0 && puncIdx <= 3) cfg.punctuation_style = static_cast<uint8_t>(puncIdx);

        int32_t spIdx = m_spaceWidthCombo.SelectedIndex();
        if (spIdx >= 0 && spIdx <= 2) cfg.space_width = static_cast<uint8_t>(spIdx);

        int32_t cppIdx = m_candidatesPerPageCombo.SelectedIndex();
        if (cppIdx >= 0 && cppIdx <= 4) cfg.candidates_per_page = static_cast<uint8_t>(cppIdx + 5);

        cfg.excluded_apps = ParseExcludedApps(m_excludedAppsBox.Text().c_str());
        return cfg;
    }

    void PushConfig(bool showSavedBanner = false) {
        if (m_suppressEvents) return;
        ImeConfigData cfg = GatherConfigFromUi();
        m_currentConfig = cfg;
        bool configSupported = m_configSupported;
        auto disp = m_dispatcher;
        EndpointTarget target = ResolveEndpointTarget();

        std::thread([this, disp, target, cfg, configSupported, showSavedBanner]() {
            std::string err;
            std::optional<std::vector<uint8_t>> resp;
            if (configSupported) {
                std::vector<uint8_t> req = { REQ_SET_CONFIG };
                HalfcutIpc::PutConfig(req, cfg);
                resp = HalfcutIpc::Call(target, req, &err);
            } else {
                std::vector<uint8_t> req = {
                    REQ_SET_IME_MODE,
                    static_cast<uint8_t>(cfg.live_conversion ? 1 : 0),
                    static_cast<uint8_t>(cfg.auto_jpen ? 1 : 0)
                };
                resp = HalfcutIpc::Call(target, req, &err);
            }
            auto snap = HalfcutIpc::QuerySnapshot(target);
            disp.TryEnqueue([this, resp, err, snap, showSavedBanner]() {
                ApplySnapshotToUi(snap);
                if (!resp) {
                    ShowBanner(Utf8ToWide(err), true);
                } else if (auto dErr = HalfcutIpc::ExtractErrorIfAny(*resp)) {
                    ShowBanner(Utf8ToWide(*dErr), true);
                } else if (showSavedBanner) {
                    ShowBanner(L"設定を保存し、halfcutd へ即時反映しました。", false);
                }
            });
        }).detach();
    }

    void PushForcedMode() {
        if (m_suppressEvents) return;
        int32_t idx = m_forcedModeCombo.SelectedIndex();
        if (idx < 0 || idx > 3) return;
        uint8_t mode = static_cast<uint8_t>(idx);
        auto disp = m_dispatcher;
        EndpointTarget target = ResolveEndpointTarget();
        std::thread([this, disp, target, mode]() {
            std::vector<uint8_t> req = { REQ_SET_FORCED_INPUT_MODE, mode };
            std::string err;
            auto resp = HalfcutIpc::Call(target, req, &err);
            auto snap = HalfcutIpc::QuerySnapshot(target);
            disp.TryEnqueue([this, resp, err, snap]() {
                ApplySnapshotToUi(snap);
                if (!resp) ShowBanner(Utf8ToWide(err), true);
            });
        }).detach();
    }

    void SwitchPage(std::wstring const& tag) {
        m_pageInput.Visibility(tag == L"input" ? Visibility::Visible : Visibility::Collapsed);
        m_pageLearning.Visibility(tag == L"learning" ? Visibility::Visible : Visibility::Collapsed);
        m_pageShortcuts.Visibility(tag == L"shortcuts" ? Visibility::Visible : Visibility::Collapsed);
        m_pageSystem.Visibility(tag == L"system" ? Visibility::Visible : Visibility::Collapsed);

        if (tag == L"input") {
            m_pageTitle.Text(L"入力と変換");
            m_pageSubtitle.Text(L"リアルタイム漢字変換、予測変換、入力方式、キーバインド、除外アプリを設定します");
        } else if (tag == L"learning") {
            m_pageTitle.Text(L"学習とユーザー辞書");
            m_pageSubtitle.Text(L"Galois-03a の個人適応学習（ZBT）とユーザー辞書（登録・削除・インポート・エクスポート）を管理します");
        } else if (tag == L"shortcuts") {
            m_pageTitle.Text(L"キーボードショートカット");
            m_pageSubtitle.Text(L"モード切替・文節移動/伸縮・候補ページ送り・確定取消・文字種変換の操作一覧です");
        } else if (tag == L"system") {
            m_pageTitle.Text(L"モデルとシステム");
            m_pageSubtitle.Text(L"推論モデル・辞書の稼働ステータス確認、ホットリロード、常駐の終了を行います");
        }
    }

    void ClearXamlReferences() {
        if (m_pollTimer) {
            m_pollTimer.Stop();
            m_pollTimer = nullptr;
        }
        m_liveToggle = nullptr;
        m_autoJpEnToggle = nullptr;
        m_predictionToggle = nullptr;
        m_specialConvertToggle = nullptr;
        m_incognitoToggle = nullptr;
        m_initialImeCombo = nullptr;
        m_forcedModeCombo = nullptr;
        m_inputMethodCombo = nullptr;
        m_keymapPresetCombo = nullptr;
        m_ctrlDoubleTapToggle = nullptr;
        m_punctuationCombo = nullptr;
        m_spaceWidthCombo = nullptr;
        m_showAnnotationsToggle = nullptr;
        m_candidatesPerPageCombo = nullptr;
        m_excludedAppsBox = nullptr;
        m_saveExcludedAppsBtn = nullptr;
        m_openRomajiTableBtn = nullptr;
        m_resetSessionBtn = nullptr;
        m_resetLearningBtn = nullptr;
        m_metricCommitted = nullptr;
        m_metricZbt = nullptr;
        m_metricLexicon = nullptr;
        m_teachReadingBox = nullptr;
        m_teachSurfaceBox = nullptr;
        m_teachPosCombo = nullptr;
        m_teachCommentBox = nullptr;
        m_teachAddBtn = nullptr;
        m_refreshLexiconBtn = nullptr;
        m_removeLexiconBtn = nullptr;
        m_lexiconListView = nullptr;
        m_lexiconEmptyText = nullptr;
        m_importLexiconBtn = nullptr;
        m_exportFormatCombo = nullptr;
        m_exportLexiconBtn = nullptr;
        m_openFolderBtn = nullptr;
        m_editLexiconBtn = nullptr;
        m_reloadLexiconBtn = nullptr;
        m_saveZbtBtn = nullptr;
        m_sysVersion = nullptr;
        m_sysPreset = nullptr;
        m_sysModelPath = nullptr;
        m_sysMemory = nullptr;
        m_sysEndpoint = nullptr;
        m_updateStatusText = nullptr;
        m_checkUpdateBtn = nullptr;
        m_applyUpdateBtn = nullptr;
        m_reloadModelBtn = nullptr;
        m_exitDaemonBtn = nullptr;
        m_pageInput = nullptr;
        m_pageLearning = nullptr;
        m_pageShortcuts = nullptr;
        m_pageSystem = nullptr;
        m_navView = nullptr;
        m_pageTitle = nullptr;
        m_pageSubtitle = nullptr;
        m_infoBar = nullptr;
        m_footerDot = nullptr;
        m_footerTitle = nullptr;
        m_footerMode = nullptr;
        m_root = nullptr;
        m_window = nullptr;
        m_dispatcher = nullptr;
    }

    void SetupWindowPlacementAndChrome() {
        auto native = m_window.as<::IWindowNative>();
        if (native) {
            native->get_WindowHandle(&m_hwnd);
        }
        if (!m_hwnd) return;

        m_iconBig = CreateHalfcutIcon(48);
        m_iconSmall = CreateHalfcutIcon(24);
        if (m_iconSmall) SendMessageW(m_hwnd, WM_SETICON, ICON_SMALL, reinterpret_cast<LPARAM>(m_iconSmall));
        if (m_iconBig) SendMessageW(m_hwnd, WM_SETICON, ICON_BIG, reinterpret_cast<LPARAM>(m_iconBig));

        g_origWinUiWndProc = reinterpret_cast<WNDPROC>(
            SetWindowLongPtrW(m_hwnd, GWLP_WNDPROC, reinterpret_cast<LONG_PTR>(&MinSizeWndProc)));

        POINT pt{};
        GetCursorPos(&pt);
        HMONITOR hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        MONITORINFO mi{};
        mi.cbSize = sizeof(mi);
        RECT work{ 0, 0, 1920, 1080 };
        if (hmon && GetMonitorInfoW(hmon, &mi)) {
            work = mi.rcWork;
        } else {
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &work, 0);
        }

        UINT dpi = GetDpiForWindow(m_hwnd);
        if (dpi < 72) dpi = 96;
        auto scale = [dpi](int px) { return (px * static_cast<int>(dpi) + 48) / 96; };

        int w = std::min<int>(scale(1000), std::max<int>(640, work.right - work.left - scale(32)));
        int h = std::min<int>(scale(740), std::max<int>(500, work.bottom - work.top - scale(32)));
        int x = work.left + ((work.right - work.left) - w) / 2;
        int y = work.top + ((work.bottom - work.top) - h) / 2;

        auto winId = Microsoft::UI::GetWindowIdFromWindow(m_hwnd);
        if (auto appWin = AppWindow::GetFromWindowId(winId)) {
            appWin.MoveAndResize({ x, y, w, h });
        }
    }

    static LRESULT CALLBACK ActivatorWndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
        if (msg == WM_WINUI_ACTIVATE) {
            auto* self = reinterpret_cast<HalfcutSettingsApp*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
            if (self && self->m_dispatcher) {
                self->m_dispatcher.TryEnqueue([self]() {
                    if (self->m_hwnd) {
                        if (IsIconic(self->m_hwnd)) {
                            ShowWindow(self->m_hwnd, SW_RESTORE);
                        } else {
                            ShowWindow(self->m_hwnd, SW_SHOW);
                        }
                        BringWindowToTop(self->m_hwnd);
                        SetForegroundWindow(self->m_hwnd);
                    }
                    if (self->m_window) self->m_window.Activate();
                    self->RefreshAsync();
                });
            }
            return 0;
        }
        return DefWindowProcW(hwnd, msg, wParam, lParam);
    }

    void CreateActivatorWindow() {
        WNDCLASSEXW wc{};
        wc.cbSize = sizeof(wc);
        wc.lpfnWndProc = &ActivatorWndProc;
        wc.hInstance = GetModuleHandleW(nullptr);
        wc.lpszClassName = kActivatorClass;
        RegisterClassExW(&wc);

        m_activatorHwnd = CreateWindowExW(
            0, kActivatorClass, L"", 0, 0, 0, 0, 0,
            HWND_MESSAGE, nullptr, wc.hInstance, nullptr);
        if (m_activatorHwnd) {
            SetWindowLongPtrW(m_activatorHwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(this));
            ChangeWindowMessageFilterEx(m_activatorHwnd, WM_WINUI_ACTIVATE, MSGFLT_ALLOW, nullptr);
        }
    }

    void WireEvents() {
        m_navView.SelectionChanged([this](NavigationView const&, NavigationViewSelectionChangedEventArgs const& args) {
            if (auto item = args.SelectedItem().try_as<NavigationViewItem>()) {
                if (auto tagObj = item.Tag()) {
                    SwitchPage(unbox_value_or<hstring>(tagObj, L"input").c_str());
                }
            }
        });

        auto pushCfgHandler = [this](IInspectable const&, RoutedEventArgs const&) { PushConfig(false); };
        auto pushCfgSelHandler = [this](IInspectable const&, SelectionChangedEventArgs const&) { PushConfig(false); };

        m_liveToggle.Toggled(pushCfgHandler);
        m_autoJpEnToggle.Toggled(pushCfgHandler);
        m_predictionToggle.Toggled(pushCfgHandler);
        m_specialConvertToggle.Toggled(pushCfgHandler);
        m_incognitoToggle.Toggled(pushCfgHandler);
        m_ctrlDoubleTapToggle.Toggled(pushCfgHandler);
        m_showAnnotationsToggle.Toggled(pushCfgHandler);

        m_initialImeCombo.SelectionChanged(pushCfgSelHandler);
        m_inputMethodCombo.SelectionChanged(pushCfgSelHandler);
        m_keymapPresetCombo.SelectionChanged(pushCfgSelHandler);
        m_punctuationCombo.SelectionChanged(pushCfgSelHandler);
        m_spaceWidthCombo.SelectionChanged(pushCfgSelHandler);
        m_candidatesPerPageCombo.SelectionChanged(pushCfgSelHandler);

        m_forcedModeCombo.SelectionChanged([this](IInspectable const&, SelectionChangedEventArgs const&) { PushForcedMode(); });

        m_saveExcludedAppsBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            PushConfig(true);
        });
        m_excludedAppsBox.KeyDown([this](IInspectable const&, KeyRoutedEventArgs const& args) {
            if (args.Key() == Windows::System::VirtualKey::Enter) {
                args.Handled(true);
                PushConfig(true);
            }
        });

        m_openRomajiTableBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            fs::path tsv = ResolveUserDataDir() / L"romaji_table.tsv";
            EnsureRomajiTableExists(tsv);
            std::wstring tsvW = tsv.wstring();
            std::thread([tsvW]() {
                HINSTANCE h = ShellExecuteW(nullptr, L"open", L"notepad.exe", (L"\"" + tsvW + L"\"").c_str(), nullptr, SW_SHOWNORMAL);
                if (reinterpret_cast<INT_PTR>(h) <= 32) {
                    ShellExecuteW(nullptr, L"open", tsvW.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
                }
            }).detach();
            ShowBanner(L"メモ帳でカスタムローマ字テーブルを開きました。保存後に「モデルとシステム → 再読み込み」で反映されます。", false);
        });

        m_resetSessionBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            auto disp = m_dispatcher;
            EndpointTarget target = ResolveEndpointTarget();
            std::thread([this, disp, target]() {
                std::string err;
                auto resp = HalfcutIpc::Call(target, { REQ_RESET_SESSION }, &err);
                auto snap = HalfcutIpc::QuerySnapshot(target);
                disp.TryEnqueue([this, resp, err, snap]() {
                    ApplySnapshotToUi(snap);
                    if (!resp) ShowBanner(Utf8ToWide(err), true);
                    else ShowBanner(L"変換セッションの入力文脈キャッシュをリセットしました。", false);
                });
            }).detach();
        });

        m_resetLearningBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            ContentDialog dlg;
            dlg.XamlRoot(m_root.XamlRoot());
            dlg.Title(box_value(L"学習データを完全にリセットしますか？"));
            dlg.Content(box_value(L"ZBT 個人適応差分と変換履歴がすべて消去されます。ユーザー辞書に登録した単語は保持されます。この操作は取り消せません。"));
            dlg.PrimaryButtonText(L"完全にリセット");
            dlg.CloseButtonText(L"キャンセル");
            dlg.DefaultButton(ContentDialogButton::Close);

            auto op = dlg.ShowAsync();
            auto disp = m_dispatcher;
            op.Completed([this, disp](Windows::Foundation::IAsyncOperation<ContentDialogResult> const& asyncOp, Windows::Foundation::AsyncStatus status) {
                if (status != Windows::Foundation::AsyncStatus::Completed || asyncOp.GetResults() != ContentDialogResult::Primary) {
                    return;
                }
                disp.TryEnqueue([this]() {
                    m_resetLearningBtn.IsEnabled(false);
                });
                EndpointTarget target = ResolveEndpointTarget();
                std::thread([this, disp, target]() {
                    std::string err;
                    auto resp = HalfcutIpc::Call(target, { REQ_RESET_LEARNING }, &err);
                    auto snap = HalfcutIpc::QuerySnapshot(target);
                    disp.TryEnqueue([this, resp, err, snap]() {
                        m_resetLearningBtn.IsEnabled(snap.connected);
                        ApplySnapshotToUi(snap);
                        if (!resp) ShowBanner(Utf8ToWide(err), true);
                        else if (auto dErr = HalfcutIpc::ExtractErrorIfAny(*resp)) ShowBanner(Utf8ToWide(*dErr), true);
                        else ShowBanner(L"学習データ（ZBT 差分および変換履歴）を完全リセットしました。", false);
                    });
                }).detach();
            });
        });

        m_lexiconListView.SelectionChanged([this](IInspectable const&, SelectionChangedEventArgs const&) {
            m_removeLexiconBtn.IsEnabled(m_lexiconListView.SelectedIndex() >= 0);
        });

        m_refreshLexiconBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            RefreshAsync();
        });

        m_teachAddBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            std::wstring rawW = TrimWide(m_teachReadingBox.Text().c_str());
            std::wstring surfW = TrimWide(m_teachSurfaceBox.Text().c_str());
            std::wstring commentW = TrimWide(m_teachCommentBox.Text().c_str());
            int32_t posIdx = m_teachPosCombo.SelectedIndex();
            uint8_t pos = (posIdx >= 0 && posIdx <= 16) ? static_cast<uint8_t>(posIdx) : 0;

            if (rawW.empty() || surfW.empty()) {
                ShowBanner(L"「よみ / ローマ字」と「変換後の表記」の両方を入力してください。", true);
                return;
            }
            std::string inputKeyUtf8 = WideToUtf8(rawW);
            std::string rawKeyUtf8 = IsAsciiOnly(inputKeyUtf8) ? inputKeyUtf8 : std::string{};
            std::string hiraUtf8 = IsAsciiOnly(inputKeyUtf8) ? std::string{} : inputKeyUtf8;
            std::string surfUtf8 = WideToUtf8(surfW);
            std::string commentUtf8 = WideToUtf8(commentW);

            m_teachAddBtn.IsEnabled(false);
            auto disp = m_dispatcher;
            EndpointTarget target = ResolveEndpointTarget();
            std::thread([this, disp, target, rawKeyUtf8, hiraUtf8, surfUtf8, pos, commentUtf8, surfW]() {
                std::vector<uint8_t> req = { REQ_ADD_USER_LEXICON_ENTRY };
                HalfcutIpc::PutStr(req, rawKeyUtf8);
                HalfcutIpc::PutStr(req, hiraUtf8);
                HalfcutIpc::PutStr(req, surfUtf8);
                HalfcutIpc::PutU8(req, pos);
                HalfcutIpc::PutStr(req, commentUtf8);

                std::string err;
                auto resp = HalfcutIpc::Call(target, req, &err);
                auto snap = HalfcutIpc::QuerySnapshot(target);
                disp.TryEnqueue([this, resp, err, snap, surfW]() {
                    m_teachAddBtn.IsEnabled(true);
                    ApplySnapshotToUi(snap);
                    if (!resp) {
                        ShowBanner(Utf8ToWide(err), true);
                    } else if (auto dErr = HalfcutIpc::ExtractErrorIfAny(*resp)) {
                        ShowBanner(Utf8ToWide(*dErr), true);
                    } else {
                        m_teachReadingBox.Text(L"");
                        m_teachSurfaceBox.Text(L"");
                        m_teachCommentBox.Text(L"");
                        ShowBanner(L"「" + surfW + L"」をユーザー辞書へ登録しました。", false);
                    }
                });
            }).detach();
        });

        m_removeLexiconBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            int32_t sel = m_lexiconListView.SelectedIndex();
            if (sel < 0 || sel >= static_cast<int32_t>(m_lexiconEntries.size())) return;
            UserLexEntryData entry = m_lexiconEntries[static_cast<size_t>(sel)];
            std::string key = !entry.reading_hira.empty() ? entry.reading_hira : entry.raw_key;
            std::wstring surfW = Utf8ToWide(entry.surface);

            m_removeLexiconBtn.IsEnabled(false);
            auto disp = m_dispatcher;
            EndpointTarget target = ResolveEndpointTarget();
            std::thread([this, disp, target, key, entry, surfW]() {
                std::vector<uint8_t> req = { REQ_REMOVE_USER_LEXICON_ENTRY };
                HalfcutIpc::PutStr(req, key);
                HalfcutIpc::PutStr(req, entry.surface);
                std::string err;
                auto resp = HalfcutIpc::Call(target, req, &err);
                auto snap = HalfcutIpc::QuerySnapshot(target);
                disp.TryEnqueue([this, resp, err, snap, surfW]() {
                    ApplySnapshotToUi(snap);
                    if (!resp) ShowBanner(Utf8ToWide(err), true);
                    else if (auto dErr = HalfcutIpc::ExtractErrorIfAny(*resp)) ShowBanner(Utf8ToWide(*dErr), true);
                    else ShowBanner(L"「" + surfW + L"」をユーザー辞書から削除しました。", false);
                });
            }).detach();
        });

        m_importLexiconBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            wchar_t fileBuf[MAX_PATH * 4]{};
            OPENFILENAMEW ofn{};
            ofn.lStructSize = sizeof(ofn);
            ofn.hwndOwner = m_hwnd;
            ofn.lpstrFilter = L"辞書ファイル (*.txt;*.tsv)\0*.txt;*.tsv\0すべてのファイル (*.*)\0*.*\0";
            ofn.lpstrFile = fileBuf;
            ofn.nMaxFile = static_cast<DWORD>(std::size(fileBuf));
            ofn.lpstrTitle = L"インポートする辞書ファイルを選択 (MS-IME / Mozc / Halfcut)";
            ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
            if (!GetOpenFileNameW(&ofn)) return;

            fs::path path(fileBuf);
            m_importLexiconBtn.IsEnabled(false);
            auto disp = m_dispatcher;
            EndpointTarget target = ResolveEndpointTarget();
            std::thread([this, disp, target, path]() {
                std::string readErr;
                auto utf8Opt = ReadTextFileAsUtf8(path, readErr);
                if (!utf8Opt) {
                    disp.TryEnqueue([this, readErr]() {
                        m_importLexiconBtn.IsEnabled(true);
                        ShowBanner(Utf8ToWide(readErr), true);
                    });
                    return;
                }
                if (utf8Opt->size() > kMaxFrameLen - 64) {
                    disp.TryEnqueue([this]() {
                        m_importLexiconBtn.IsEnabled(true);
                        ShowBanner(L"変換後のテキストサイズが IPC 上限（約 1 MiB）を超えています。", true);
                    });
                    return;
                }
                std::vector<uint8_t> req = { REQ_IMPORT_USER_LEXICON };
                HalfcutIpc::PutStr(req, *utf8Opt);
                std::string err;
                auto resp = HalfcutIpc::Call(target, req, &err);
                auto snap = HalfcutIpc::QuerySnapshot(target);
                disp.TryEnqueue([this, resp, err, snap]() {
                    m_importLexiconBtn.IsEnabled(true);
                    ApplySnapshotToUi(snap);
                    if (!resp) {
                        ShowBanner(Utf8ToWide(err), true);
                    } else if (auto dErr = HalfcutIpc::ExtractErrorIfAny(*resp)) {
                        ShowBanner(Utf8ToWide(*dErr), true);
                    } else if (resp->size() >= 5 && (*resp)[0] == RESP_IMPORTED_COUNT) {
                        uint32_t count = 0;
                        std::memcpy(&count, resp->data() + 1, 4);
                        ShowBanner(L"辞書ファイルをインポートしました（" + std::to_wstring(count) + L" 語を追加・更新）。", false);
                    } else {
                        ShowBanner(L"辞書ファイルをインポートしました。", false);
                    }
                });
            }).detach();
        });

        m_exportLexiconBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            int32_t fmtIdx = m_exportFormatCombo.SelectedIndex();
            std::string format = "mozc";
            std::wstring defaultName = L"halfcut_user_lexicon_mozc.txt";
            bool asUtf16Le = false;
            if (fmtIdx == 1) {
                format = "msime";
                defaultName = L"halfcut_user_lexicon_msime.txt";
                asUtf16Le = true;
            } else if (fmtIdx == 2) {
                format = "halfcut";
                defaultName = L"halfcut_user_lexicon.tsv";
            }

            wchar_t fileBuf[MAX_PATH * 4]{};
            wcsncpy_s(fileBuf, std::size(fileBuf), defaultName.c_str(), _TRUNCATE);
            OPENFILENAMEW ofn{};
            ofn.lStructSize = sizeof(ofn);
            ofn.hwndOwner = m_hwnd;
            ofn.lpstrFilter = (fmtIdx == 2)
                ? L"TSV ファイル (*.tsv)\0*.tsv\0すべてのファイル (*.*)\0*.*\0"
                : L"テキストファイル (*.txt)\0*.txt\0TSV ファイル (*.tsv)\0*.tsv\0すべてのファイル (*.*)\0*.*\0";
            ofn.lpstrDefExt = (fmtIdx == 2) ? L"tsv" : L"txt";
            ofn.lpstrFile = fileBuf;
            ofn.nMaxFile = static_cast<DWORD>(std::size(fileBuf));
            ofn.lpstrTitle = L"ユーザー辞書のエクスポート先を選択";
            ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
            if (!GetSaveFileNameW(&ofn)) return;

            fs::path outPath(fileBuf);
            m_exportLexiconBtn.IsEnabled(false);
            auto disp = m_dispatcher;
            EndpointTarget target = ResolveEndpointTarget();
            std::thread([this, disp, target, format, outPath, asUtf16Le]() {
                std::vector<uint8_t> req = { REQ_EXPORT_USER_LEXICON };
                HalfcutIpc::PutStr(req, format);
                std::string err;
                auto resp = HalfcutIpc::Call(target, req, &err);
                if (!resp) {
                    disp.TryEnqueue([this, err]() {
                        m_exportLexiconBtn.IsEnabled(true);
                        ShowBanner(Utf8ToWide(err), true);
                    });
                    return;
                }
                if (auto dErr = HalfcutIpc::ExtractErrorIfAny(*resp)) {
                    disp.TryEnqueue([this, dErr]() {
                        m_exportLexiconBtn.IsEnabled(true);
                        ShowBanner(Utf8ToWide(*dErr), true);
                    });
                    return;
                }
                if (resp->empty() || (*resp)[0] != RESP_EXPORTED_TEXT) {
                    disp.TryEnqueue([this]() {
                        m_exportLexiconBtn.IsEnabled(true);
                        ShowBanner(L"エクスポート応答の形式が不正です。", true);
                    });
                    return;
                }
                HalfcutIpc::Reader r{ *resp, 1 };
                std::string exportedText;
                if (!r.GetStr(exportedText)) {
                    disp.TryEnqueue([this]() {
                        m_exportLexiconBtn.IsEnabled(true);
                        ShowBanner(L"エクスポートデータの解析に失敗しました。", true);
                    });
                    return;
                }
                std::string writeErr;
                bool ok = WriteExportedFile(outPath, exportedText, asUtf16Le, writeErr);
                disp.TryEnqueue([this, ok, writeErr, outPath]() {
                    m_exportLexiconBtn.IsEnabled(true);
                    if (!ok) ShowBanner(Utf8ToWide(writeErr), true);
                    else ShowBanner(L"ユーザー辞書をエクスポートしました (" + outPath.wstring() + L")。", false);
                });
            }).detach();
        });

        m_openFolderBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            fs::path dir = ResolveUserDataDir();
            std::error_code ec;
            fs::create_directories(dir, ec);
            std::wstring dirW = dir.wstring();
            std::thread([dirW]() {
                ShellExecuteW(nullptr, L"open", L"explorer.exe", (L"\"" + dirW + L"\"").c_str(), nullptr, SW_SHOWNORMAL);
            }).detach();
        });

        m_editLexiconBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            fs::path tsv = ResolveUserDataDir() / L"user_lexicon.tsv";
            EnsureUserLexiconExists(tsv);
            std::wstring tsvW = tsv.wstring();
            std::thread([tsvW]() {
                HINSTANCE h = ShellExecuteW(nullptr, L"open", L"notepad.exe", (L"\"" + tsvW + L"\"").c_str(), nullptr, SW_SHOWNORMAL);
                if (reinterpret_cast<INT_PTR>(h) <= 32) {
                    ShellExecuteW(nullptr, L"open", tsvW.c_str(), nullptr, nullptr, SW_SHOWNORMAL);
                }
            }).detach();
            ShowBanner(L"メモ帳で辞書を開きました。保存後に「再読込」を押すと即時反映されます。", false);
        });

        auto reloadHandler = [this](IInspectable const&, RoutedEventArgs const&) {
            m_reloadModelBtn.IsEnabled(false);
            m_reloadLexiconBtn.IsEnabled(false);
            auto disp = m_dispatcher;
            EndpointTarget target = ResolveEndpointTarget();
            std::thread([this, disp, target]() {
                std::vector<uint8_t> req = { REQ_RELOAD_MODEL, 0x00 }; // ReloadModel(None)
                std::string err;
                auto resp = HalfcutIpc::Call(target, req, &err);
                auto snap = HalfcutIpc::QuerySnapshot(target);
                disp.TryEnqueue([this, resp, err, snap]() {
                    m_reloadModelBtn.IsEnabled(true);
                    m_reloadLexiconBtn.IsEnabled(true);
                    ApplySnapshotToUi(snap);
                    if (!resp) {
                        ShowBanner(Utf8ToWide(err), true);
                    } else if (auto dErr = HalfcutIpc::ExtractErrorIfAny(*resp)) {
                        ShowBanner(Utf8ToWide(*dErr), true);
                    } else {
                        ShowBanner(
                            L"モデルとユーザー学習辞書を再読み込みしました（登録 " +
                            std::to_wstring(snap.lexicon_entries_count) + L" 語）。",
                            false);
                    }
                });
            }).detach();
        };
        m_reloadLexiconBtn.Click(reloadHandler);
        m_reloadModelBtn.Click(reloadHandler);

        m_saveZbtBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            m_saveZbtBtn.IsEnabled(false);
            fs::path deltaPath = ResolveUserDataDir() / L"user_zbt.hczbt";
            std::string pathUtf8 = WideToUtf8(deltaPath.wstring());
            auto disp = m_dispatcher;
            EndpointTarget target = ResolveEndpointTarget();
            std::thread([this, disp, target, pathUtf8, deltaPath]() {
                std::vector<uint8_t> req = { REQ_SAVE_DELTA };
                HalfcutIpc::PutStr(req, pathUtf8);
                std::string err;
                auto resp = HalfcutIpc::Call(target, req, &err);
                auto snap = HalfcutIpc::QuerySnapshot(target);
                disp.TryEnqueue([this, resp, err, snap, deltaPath]() {
                    m_saveZbtBtn.IsEnabled(true);
                    ApplySnapshotToUi(snap);
                    if (!resp) {
                        ShowBanner(Utf8ToWide(err), true);
                    } else if (auto dErr = HalfcutIpc::ExtractErrorIfAny(*resp)) {
                        ShowBanner(Utf8ToWide(*dErr), true);
                    } else {
                        ShowBanner(L"ZBT 学習データを保存しました (" + deltaPath.wstring() + L")。", false);
                    }
                });
            }).detach();
        });

        m_checkUpdateBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            m_checkUpdateBtn.IsEnabled(false);
            m_updateStatusText.Text(L"GitHub Releases に問い合わせています...");
            std::string curVer = m_currentVersion;
            auto disp = m_dispatcher;
            std::thread([this, disp, curVer]() {
                auto res = QueryGitHubLatestReleaseTag();
                disp.TryEnqueue([this, res, curVer]() {
                    m_checkUpdateBtn.IsEnabled(true);
                    if (!res.ok) {
                        m_updateStatusText.Text(Utf8ToWide(res.errorMsg));
                        ShowBanner(Utf8ToWide(res.errorMsg), true);
                        return;
                    }
                    if (res.noReleasesYet) {
                        m_applyUpdateBtn.Visibility(Visibility::Collapsed);
                        std::wstring msg = L"公開リリースはまだありません（現在のバージョン: v" + Utf8ToWide(curVer) + L"）。";
                        m_updateStatusText.Text(msg);
                        ShowBanner(msg, false);
                        return;
                    }
                    SemVer cur = ParseSemVer(curVer);
                    SemVer rem = ParseSemVer(res.latestTag);
                    if (cur < rem) {
                        m_pendingUpdateTag = res.latestTag;
                        std::wstring tagW = Utf8ToWide(res.latestTag);
                        m_applyUpdateBtn.Content(box_value(tagW + L" に更新"));
                        m_applyUpdateBtn.Visibility(Visibility::Visible);
                        std::wstring msg = L"新しいバージョン " + tagW + L" が利用可能です（現在 v" + Utf8ToWide(curVer) + L"）。";
                        m_updateStatusText.Text(msg);
                        ShowBanner(msg + L"「" + tagW + L" に更新」を押すと無再起動で適用されます。", false);
                    } else {
                        m_applyUpdateBtn.Visibility(Visibility::Collapsed);
                        std::wstring msg = L"お使いの Halfcut (v" + Utf8ToWide(curVer) + L") は最新バージョンです。";
                        m_updateStatusText.Text(msg);
                        ShowBanner(msg, false);
                    }
                });
            }).detach();
        });

        m_applyUpdateBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            fs::path script = ResolveHalfcutUpdateScriptPath();
            std::error_code ec;
            if (!fs::exists(script, ec)) {
                ShowBanner(L"update.ps1 が見つかりません (" + script.wstring() + L")。", true);
                return;
            }
            m_applyUpdateBtn.IsEnabled(false);
            m_checkUpdateBtn.IsEnabled(false);
            std::wstring tagW = m_pendingUpdateTag.empty() ? L"latest" : Utf8ToWide(m_pendingUpdateTag);
            std::wstring cmdLine =
                L"powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File \"" +
                script.wstring() + L"\" -FromGitHub -Tag \"" + tagW + L"\" -SelfElevate -ReopenSettings";

            STARTUPINFOW si{};
            si.cb = sizeof(si);
            PROCESS_INFORMATION pi{};
            std::vector<wchar_t> mutableCmd(cmdLine.begin(), cmdLine.end());
            mutableCmd.push_back(L'\0');
            if (CreateProcessW(nullptr, mutableCmd.data(), nullptr, nullptr, FALSE,
                               CREATE_NO_WINDOW, nullptr, nullptr, &si, &pi)) {
                if (pi.hThread) CloseHandle(pi.hThread);
                if (pi.hProcess) CloseHandle(pi.hProcess);
                if (m_window) m_window.Close();
            } else {
                m_applyUpdateBtn.IsEnabled(true);
                m_checkUpdateBtn.IsEnabled(true);
                ShowBanner(L"アップデーターの起動に失敗しました。", true);
            }
        });

        m_exitDaemonBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            m_exitDaemonBtn.IsEnabled(false);
            auto disp = m_dispatcher;
            EndpointTarget target = ResolveEndpointTarget();
            std::thread([this, disp, target]() {
                std::string err;
                HalfcutIpc::Call(target, { REQ_SHUTDOWN }, &err);
                disp.TryEnqueue([this]() {
                    if (m_window) m_window.Close();
                });
            }).detach();
        });

        m_window.Closed([this](IInspectable const&, WindowEventArgs const&) {
            if (m_activatorHwnd) {
                DestroyWindow(m_activatorHwnd);
                m_activatorHwnd = nullptr;
            }
            if (m_iconBig) { DestroyIcon(m_iconBig); m_iconBig = nullptr; }
            if (m_iconSmall) { DestroyIcon(m_iconSmall); m_iconSmall = nullptr; }
            ClearXamlReferences();
        });
    }

    void OnLaunched(LaunchActivatedEventArgs const&) {
        Resources().MergedDictionaries().Append(XamlControlsResources());
        m_dispatcher = DispatcherQueue::GetForCurrentThread();

        m_window = Window();
        m_window.Title(L"Halfcut の設定");
        m_window.SystemBackdrop(MicaBackdrop());
        m_window.ExtendsContentIntoTitleBar(true);

        m_root = XamlReader::Load(BuildMainWindowXaml()).as<FrameworkElement>();
        m_window.Content(m_root);
        m_window.SetTitleBar(Find<UIElement>(L"AppTitleBar"));

        m_navView = Find<NavigationView>(L"NavView");
        m_pageTitle = Find<TextBlock>(L"PageTitleText");
        m_pageSubtitle = Find<TextBlock>(L"PageSubtitleText");
        m_infoBar = Find<InfoBar>(L"StatusInfoBar");
        m_footerDot = Find<winrt::Microsoft::UI::Xaml::Shapes::Ellipse>(L"FooterStatusDot");
        m_footerTitle = Find<TextBlock>(L"FooterStatusTitle");
        m_footerMode = Find<TextBlock>(L"FooterModeText");

        m_pageInput = Find<StackPanel>(L"PageInput");
        m_pageLearning = Find<StackPanel>(L"PageLearning");
        m_pageShortcuts = Find<StackPanel>(L"PageShortcuts");
        m_pageSystem = Find<StackPanel>(L"PageSystem");

        m_liveToggle = Find<ToggleSwitch>(L"LiveConvToggle");
        m_autoJpEnToggle = Find<ToggleSwitch>(L"AutoJpEnToggle");
        m_predictionToggle = Find<ToggleSwitch>(L"PredictionToggle");
        m_specialConvertToggle = Find<ToggleSwitch>(L"SpecialConvertToggle");
        m_incognitoToggle = Find<ToggleSwitch>(L"IncognitoToggle");
        m_initialImeCombo = Find<ComboBox>(L"InitialImeCombo");
        m_forcedModeCombo = Find<ComboBox>(L"ForcedModeCombo");
        m_inputMethodCombo = Find<ComboBox>(L"InputMethodCombo");
        m_keymapPresetCombo = Find<ComboBox>(L"KeymapPresetCombo");
        m_ctrlDoubleTapToggle = Find<ToggleSwitch>(L"CtrlDoubleTapToggle");
        m_punctuationCombo = Find<ComboBox>(L"PunctuationCombo");
        m_spaceWidthCombo = Find<ComboBox>(L"SpaceWidthCombo");
        m_showAnnotationsToggle = Find<ToggleSwitch>(L"ShowAnnotationsToggle");
        m_candidatesPerPageCombo = Find<ComboBox>(L"CandidatesPerPageCombo");
        m_excludedAppsBox = Find<TextBox>(L"ExcludedAppsBox");
        m_saveExcludedAppsBtn = Find<Button>(L"SaveExcludedAppsBtn");
        m_openRomajiTableBtn = Find<Button>(L"OpenRomajiTableBtn");
        m_resetSessionBtn = Find<Button>(L"ResetSessionBtn");
        m_resetLearningBtn = Find<Button>(L"ResetLearningBtn");

        m_metricCommitted = Find<TextBlock>(L"MetricCommittedText");
        m_metricZbt = Find<TextBlock>(L"MetricZbtText");
        m_metricLexicon = Find<TextBlock>(L"MetricLexiconText");
        m_teachReadingBox = Find<TextBox>(L"TeachReadingBox");
        m_teachSurfaceBox = Find<TextBox>(L"TeachSurfaceBox");
        m_teachPosCombo = Find<ComboBox>(L"TeachPosCombo");
        m_teachCommentBox = Find<TextBox>(L"TeachCommentBox");
        m_teachAddBtn = Find<Button>(L"TeachAddBtn");
        m_refreshLexiconBtn = Find<Button>(L"RefreshLexiconBtn");
        m_removeLexiconBtn = Find<Button>(L"RemoveLexiconBtn");
        m_lexiconListView = Find<ListView>(L"LexiconListView");
        m_lexiconEmptyText = Find<TextBlock>(L"LexiconEmptyText");
        m_importLexiconBtn = Find<Button>(L"ImportLexiconBtn");
        m_exportFormatCombo = Find<ComboBox>(L"ExportFormatCombo");
        m_exportLexiconBtn = Find<Button>(L"ExportLexiconBtn");
        m_openFolderBtn = Find<Button>(L"OpenFolderBtn");
        m_editLexiconBtn = Find<Button>(L"EditLexiconBtn");
        m_reloadLexiconBtn = Find<Button>(L"ReloadLexiconBtn");
        m_saveZbtBtn = Find<Button>(L"SaveZbtBtn");

        m_sysVersion = Find<TextBlock>(L"SysVersionText");
        m_sysPreset = Find<TextBlock>(L"SysPresetText");
        m_sysModelPath = Find<TextBlock>(L"SysModelPathText");
        m_sysMemory = Find<TextBlock>(L"SysMemoryText");
        m_sysEndpoint = Find<TextBlock>(L"SysEndpointText");
        m_updateStatusText = Find<TextBlock>(L"UpdateStatusText");
        m_checkUpdateBtn = Find<Button>(L"CheckUpdateBtn");
        m_applyUpdateBtn = Find<Button>(L"ApplyUpdateBtn");
        m_reloadModelBtn = Find<Button>(L"ReloadModelBtn");
        m_exitDaemonBtn = Find<Button>(L"ExitDaemonBtn");

        SetupWindowPlacementAndChrome();

        if (g_smokeTest) {
            // Activate briefly offscreen/hidden so WinUI 3 MicaBackdrop & TitleBar initialize
            // their compositor state completely before Close(), matching normal app lifecycle.
            if (m_hwnd) {
                SetWindowPos(m_hwnd, nullptr, -32000, -32000, 0, 0,
                             SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
            m_window.Closed([this](IInspectable const&, WindowEventArgs const&) {
                if (m_iconBig) { DestroyIcon(m_iconBig); m_iconBig = nullptr; }
                if (m_iconSmall) { DestroyIcon(m_iconSmall); m_iconSmall = nullptr; }
                ClearXamlReferences();
            });
            m_window.Activate();
            if (m_hwnd) {
                ShowWindow(m_hwnd, SW_HIDE);
            }
            m_root.Measure(Windows::Foundation::Size{ 1000.0f, 740.0f });
            constexpr char kOkMsg[] = "HALFCUT_WINUI3_XAML_VERIFIED\n";
            HANDLE hOut = GetStdHandle(STD_OUTPUT_HANDLE);
            if (hOut && hOut != INVALID_HANDLE_VALUE) {
                DWORD written = 0;
                WriteFile(hOut, kOkMsg, static_cast<DWORD>(sizeof(kOkMsg) - 1), &written, nullptr);
                FlushFileBuffers(hOut);
            }
            auto closeTimer = m_dispatcher.CreateTimer();
            closeTimer.Interval(std::chrono::milliseconds(80));
            closeTimer.IsRepeating(false);
            closeTimer.Tick([this, closeTimer](DispatcherQueueTimer const&, IInspectable const&) {
                if (m_window) {
                    m_window.Close();
                }
            });
            closeTimer.Start();
            return;
        }

        CreateActivatorWindow();
        WireEvents();
        m_window.Activate();
        if (m_hwnd) {
            SetForegroundWindow(m_hwnd);
        }

        RefreshAsync();

        m_pollTimer = m_dispatcher.CreateTimer();
        m_pollTimer.Interval(std::chrono::milliseconds(1500));
        m_pollTimer.Tick([this](DispatcherQueueTimer const&, IInspectable const&) {
            RefreshAsync();
        });
        m_pollTimer.Start();
    }
};

HRESULT BootstrapWindowsAppRuntime() {
    PACKAGE_VERSION minVer{};
    for (UINT32 ver : { 0x00010008u, 0x00010007u, 0x00010006u }) {
        HRESULT hr = MddBootstrapInitialize2(ver, L"", minVer, MddBootstrapInitializeOptions_None);
        if (SUCCEEDED(hr)) return hr;
    }
    return MddBootstrapInitialize2(
        0x00010008u, L"", minVer, MddBootstrapInitializeOptions_OnNoMatch_ShowUI);
}

} // namespace

int WINAPI wWinMain(HINSTANCE, HINSTANCE, PWSTR, int) {
    int argc = 0;
    if (LPWSTR* argv = CommandLineToArgvW(GetCommandLineW(), &argc)) {
        for (int i = 1; i < argc; ++i) {
            std::wstring arg = argv[i];
            if (arg == L"--smoke-test") {
                g_smokeTest = true;
            } else if (arg == L"--endpoint" && i + 1 < argc) {
                g_cliEndpoint = WideToUtf8(argv[++i]);
            }
        }
        LocalFree(argv);
    }

    auto writeSmokeErr = [](std::string const& s) {
        HANDLE hErr = GetStdHandle(STD_ERROR_HANDLE);
        if (!hErr || hErr == INVALID_HANDLE_VALUE) hErr = GetStdHandle(STD_OUTPUT_HANDLE);
        if (hErr && hErr != INVALID_HANDLE_VALUE) {
            DWORD written = 0;
            WriteFile(hErr, s.data(), static_cast<DWORD>(s.size()), &written, nullptr);
        }
    };

    HANDLE hMutex = nullptr;
    if (!g_smokeTest) {
        hMutex = CreateMutexW(nullptr, TRUE, kSingleInstanceMutex);
        if (hMutex && GetLastError() == ERROR_ALREADY_EXISTS) {
            if (HWND existing = FindWindowW(kActivatorClass, nullptr)) {
                PostMessageW(existing, WM_WINUI_ACTIVATE, 0, 0);
            }
            CloseHandle(hMutex);
            return 0;
        }
    }

    SetCurrentProcessExplicitAppUserModelID(L"Halfcut.JapaneseIME.Settings");

    WSADATA wsa{};
    WSAStartup(MAKEWORD(2, 2), &wsa);
    init_apartment(apartment_type::single_threaded);

    HRESULT hr = BootstrapWindowsAppRuntime();
    if (FAILED(hr)) {
        if (g_smokeTest) {
            char buf[96]{};
            std::snprintf(buf, sizeof(buf), "MddBootstrapInitialize2 failed: 0x%08X\n", static_cast<unsigned>(hr));
            writeSmokeErr(buf);
        }
        WSACleanup();
        if (hMutex) CloseHandle(hMutex);
        return 1;
    }

    int exitCode = 0;
    try {
        Application::Start([](auto&&) { make<HalfcutSettingsApp>(); });
    } catch (hresult_error const& ex) {
        if (g_smokeTest) {
            writeSmokeErr("WinUI3 hresult_error: " + WideToUtf8(ex.message().c_str()) + "\n");
        }
        exitCode = 2;
    } catch (std::exception const& ex) {
        if (g_smokeTest) {
            writeSmokeErr(std::string("std::exception: ") + ex.what() + "\n");
        }
        exitCode = 3;
    }

    winrt::clear_factory_cache();
    winrt::uninit_apartment();
    WSACleanup();
    if (hMutex) {
        ReleaseMutex(hMutex);
        CloseHandle(hMutex);
    }
    return exitCode;
}
