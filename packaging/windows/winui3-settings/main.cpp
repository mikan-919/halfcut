// Genuine Microsoft WinUI 3 / Windows App SDK 1.8 Settings Application for Halfcut IME.
// Communicates with halfcutd over the HCIP local TCP protocol (127.0.0.1:41919).

#define UNICODE
#define _UNICODE
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <winhttp.h>
#include <shellapi.h>
#include <shobjidl.h>
#include <MddBootstrap.h>
#include <microsoft.ui.xaml.window.h>
#undef GetCurrentTime

#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Graphics.h>
#include <winrt/Windows.UI.Xaml.Interop.h>
#include <winrt/Microsoft.UI.h>
#include <winrt/Microsoft.UI.Interop.h>
#include <winrt/Microsoft.UI.Dispatching.h>
#include <winrt/Microsoft.UI.Windowing.h>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>
#include <winrt/Microsoft.UI.Xaml.Markup.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>
#include <winrt/Microsoft.UI.Xaml.Shapes.h>
#include <winrt/Microsoft.UI.Xaml.XamlTypeInfo.h>

#include <algorithm>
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
#include <thread>
#include <vector>

using namespace winrt;
using namespace Microsoft::UI::Dispatching;
using namespace Microsoft::UI::Windowing;
using namespace Microsoft::UI::Xaml;
using namespace Microsoft::UI::Xaml::Controls;
using namespace Microsoft::UI::Xaml::Markup;
using namespace Microsoft::UI::Xaml::Media;
using namespace Microsoft::UI::Xaml::Shapes;

namespace fs = std::filesystem;

namespace {

constexpr UINT WM_WINUI_ACTIVATE = WM_APP + 1;
constexpr wchar_t kActivatorClass[] = L"HalfcutWinUI3SettingsActivator";
constexpr wchar_t kSingleInstanceMutex[] = L"Local\\HalfcutWinUI3SettingsMutex";

std::string g_endpoint = "127.0.0.1:41919";
bool g_smokeTest = false;
WNDPROC g_origWinUiWndProc = nullptr;

std::wstring Utf8ToWide(std::string const& s) {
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
        L"Halfcut-WinUI3-Settings/0.1.19",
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
    wchar_t buf[MAX_PATH * 2]{};
    DWORD n = GetEnvironmentVariableW(L"LOCALAPPDATA", buf, static_cast<DWORD>(std::size(buf)));
    if (n > 0 && n < std::size(buf)) {
        return fs::path(buf) / L"halfcut";
    }
    return fs::temp_directory_path() / L"halfcut";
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
        if (line.empty() || line[0] == '#') continue;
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
            ofs << "# halfcut-user-lexicon v1\n"
                   "# 書式: <ローマ字><TAB><よみ(ひらがな)><TAB><変換後表記><TAB><学習回数>\n"
                   "# 手動追記は 2列 (<よみ または ローマ字><TAB><変換後表記>) でも認識されます。\n";
        }
    }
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
// Binary HCIP (`halfcut-ipc`) TCP Client
// ============================================================================
struct DaemonSnapshot {
    bool connected = false;
    std::string version;
    std::string model_path;
    std::string preset;
    uint64_t step = 0;
    uint64_t state_bytes = 0;
    uint64_t committed_clauses = 0;
    uint64_t zbt_updates = 0;
    bool live_conversion = true;
    bool auto_jpen = true;
    uint8_t forced_mode = 0; // 0=Auto, 1=Hiragana, 2=Katakana, 3=HalfKatakana
    size_t lexicon_entries = 0;
};

class HalfcutIpc {
public:
    static std::optional<std::vector<uint8_t>> Call(std::string const& endpoint, std::vector<uint8_t> const& reqPayload, std::string* errOut = nullptr) {
        std::string host = "127.0.0.1";
        uint16_t port = 41919;
        auto colon = endpoint.rfind(':');
        if (colon != std::string::npos) {
            host = endpoint.substr(0, colon);
            int p = std::atoi(endpoint.substr(colon + 1).c_str());
            if (p > 0 && p <= 65535) port = static_cast<uint16_t>(p);
        }

        SOCKET sock = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
        if (sock == INVALID_SOCKET) {
            if (errOut) *errOut = "ソケット作成に失敗しました";
            return std::nullopt;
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
                return std::nullopt;
            }
            fd_set wfds;
            FD_ZERO(&wfds);
            FD_SET(sock, &wfds);
            timeval tv{ 0, 350000 }; // 350 ms connect timeout
            if (select(0, nullptr, &wfds, nullptr, &tv) <= 0) {
                closesocket(sock);
                if (errOut) *errOut = "halfcutd 接続がタイムアウトしました";
                return std::nullopt;
            }
        }

        nonBlocking = 0;
        ioctlsocket(sock, FIONBIO, &nonBlocking);
        DWORD ioTimeoutMs = 4000;
        setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, reinterpret_cast<char const*>(&ioTimeoutMs), sizeof(ioTimeoutMs));
        setsockopt(sock, SOL_SOCKET, SO_SNDTIMEO, reinterpret_cast<char const*>(&ioTimeoutMs), sizeof(ioTimeoutMs));

        uint8_t header[8] = { 'H', 'C', 'I', 'P', 0, 0, 0, 0 };
        uint32_t len = static_cast<uint32_t>(reqPayload.size());
        std::memcpy(header + 4, &len, 4);

        auto sendAll = [&](uint8_t const* ptr, size_t n) -> bool {
            size_t sent = 0;
            while (sent < n) {
                int r = send(sock, reinterpret_cast<char const*>(ptr + sent), static_cast<int>(n - sent), 0);
                if (r <= 0) return false;
                sent += static_cast<size_t>(r);
            }
            return true;
        };
        auto recvAll = [&](uint8_t* ptr, size_t n) -> bool {
            size_t got = 0;
            while (got < n) {
                int r = recv(sock, reinterpret_cast<char*>(ptr + got), static_cast<int>(n - got), 0);
                if (r <= 0) return false;
                got += static_cast<size_t>(r);
            }
            return true;
        };

        if (!sendAll(header, 8) || (!reqPayload.empty() && !sendAll(reqPayload.data(), reqPayload.size()))) {
            closesocket(sock);
            if (errOut) *errOut = "IPC リクエスト送信に失敗しました";
            return std::nullopt;
        }

        uint8_t respHdr[8]{};
        if (!recvAll(respHdr, 8) || std::memcmp(respHdr, "HCIP", 4) != 0) {
            closesocket(sock);
            if (errOut) *errOut = "IPC レスポンスヘッダが不正です";
            return std::nullopt;
        }
        uint32_t respLen = 0;
        std::memcpy(&respLen, respHdr + 4, 4);
        if (respLen > 1024 * 1024) {
            closesocket(sock);
            if (errOut) *errOut = "IPC ペイロード上限を超過しました";
            return std::nullopt;
        }
        std::vector<uint8_t> resp(respLen);
        if (respLen > 0 && !recvAll(resp.data(), respLen)) {
            closesocket(sock);
            if (errOut) *errOut = "IPC レスポンス受信が中断されました";
            return std::nullopt;
        }
        closesocket(sock);
        return resp;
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

    struct Reader {
        std::vector<uint8_t> const& buf;
        size_t pos = 0;

        bool GetU8(uint8_t& out) {
            if (pos + 1 > buf.size()) return false;
            out = buf[pos++];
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
            if (!GetU32(n) || pos + n > buf.size()) return false;
            out.assign(reinterpret_cast<char const*>(buf.data() + pos), n);
            pos += n;
            return true;
        }
    };

    static DaemonSnapshot QuerySnapshot(std::string const& endpoint) {
        DaemonSnapshot snap;
        snap.lexicon_entries = CountUserLexiconEntries(ResolveUserDataDir() / L"user_lexicon.tsv");

        auto infoResp = Call(endpoint, { 0x0A }); // REQ_GET_DAEMON_INFO
        if (!infoResp || infoResp->empty() || (*infoResp)[0] != 0x87) {
            return snap;
        }
        Reader r{ *infoResp, 1 };
        if (!r.GetStr(snap.version) || !r.GetStr(snap.model_path) || !r.GetStr(snap.preset) ||
            !r.GetU64(snap.step) || !r.GetU64(snap.state_bytes) ||
            !r.GetU64(snap.committed_clauses) || !r.GetU64(snap.zbt_updates)) {
            return snap;
        }
        snap.connected = true;

        if (auto modeResp = Call(endpoint, { 0x0C }); modeResp && modeResp->size() >= 3 && (*modeResp)[0] == 0x88) {
            snap.live_conversion = (*modeResp)[1] != 0;
            snap.auto_jpen = (*modeResp)[2] != 0;
        }
        if (auto forcedResp = Call(endpoint, { 0x10 }); forcedResp && forcedResp->size() >= 2 && (*forcedResp)[0] == 0x89) {
            snap.forced_mode = std::min<uint8_t>((*forcedResp)[1], 3);
        }
        return snap;
    }

    static std::optional<std::string> ExtractErrorIfAny(std::vector<uint8_t> const& resp) {
        if (!resp.empty() && resp[0] == 0x86) {
            Reader r{ resp, 1 };
            std::string msg;
            if (r.GetStr(msg)) return msg;
            return std::string("デーモンエラーが発生しました");
        }
        return std::nullopt;
    }
};

LRESULT CALLBACK MinSizeWndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
    if (msg == WM_GETMINMAXINFO && lParam != 0) {
        UINT dpi = GetDpiForWindow(hwnd);
        if (dpi < 72) dpi = 96;
        auto scale = [dpi](int px) { return (px * static_cast<int>(dpi) + 48) / 96; };
        auto* mmi = reinterpret_cast<MINMAXINFO*>(lParam);
        mmi->ptMinTrackSize.x = scale(780);
        mmi->ptMinTrackSize.y = scale(540);
        return 0;
    }
    return CallWindowProcW(g_origWinUiWndProc, hwnd, msg, wParam, lParam);
}

// ============================================================================
// Genuine WinUI 3 XAML Layout (Windows 11 Settings & PowerToys Design)
// ============================================================================
// Loads embedded UTF-8 MainWindow.xaml (resource ID 101, RT_RCDATA) compiled via rc.exe.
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
    return Utf8ToWide(std::string(ptr, sz));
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

    ToggleSwitch m_liveToggle{ nullptr };
    ToggleSwitch m_autoJpEnToggle{ nullptr };
    ComboBox m_forcedModeCombo{ nullptr };
    Button m_resetSessionBtn{ nullptr };

    TextBlock m_metricCommitted{ nullptr };
    TextBlock m_metricZbt{ nullptr };
    TextBlock m_metricLexicon{ nullptr };
    TextBox m_teachReadingBox{ nullptr };
    TextBox m_teachSurfaceBox{ nullptr };
    Button m_teachAddBtn{ nullptr };
    Button m_openFolderBtn{ nullptr };
    Button m_editLexiconBtn{ nullptr };
    Button m_reloadLexiconBtn{ nullptr };
    Button m_saveZbtBtn{ nullptr };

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
    std::string m_currentVersion{ "0.1.19" };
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

    void ApplySnapshotToUi(DaemonSnapshot const& snap) {
        m_suppressEvents = true;
        m_sysEndpoint.Text(Utf8ToWide(g_endpoint));
        m_metricLexicon.Text(std::to_wstring(snap.lexicon_entries) + L" 語");

        if (!snap.connected) {
            m_footerTitle.Text(L"デーモン未接続");
            m_footerMode.Text(L"halfcutd が停止しています");
            m_liveToggle.IsEnabled(false);
            m_autoJpEnToggle.IsEnabled(false);
            m_forcedModeCombo.IsEnabled(false);
            m_suppressEvents = false;
            return;
        }

        m_liveToggle.IsEnabled(true);
        m_autoJpEnToggle.IsEnabled(true);
        m_forcedModeCombo.IsEnabled(true);

        m_footerTitle.Text(L"エンジン稼働中");
        std::wstring modeLabel;
        switch (snap.forced_mode) {
            case 1: modeLabel = L"既定: ひらがな固定"; break;
            case 2: modeLabel = L"既定: カタカナ固定"; break;
            case 3: modeLabel = L"既定: 半角ｶﾀｶﾅ固定"; break;
            default:
                if (snap.live_conversion && snap.auto_jpen) modeLabel = L"ライブ漢字 · 自動日英";
                else if (snap.live_conversion) modeLabel = L"ライブ漢字変換";
                else if (snap.auto_jpen) modeLabel = L"手動変換 · 自動日英";
                else modeLabel = L"手動変換モード";
                break;
        }
        m_footerMode.Text(modeLabel);

        m_liveToggle.IsOn(snap.live_conversion);
        m_autoJpEnToggle.IsOn(snap.auto_jpen);
        if (!m_forcedModeCombo.IsDropDownOpen()) {
            m_forcedModeCombo.SelectedIndex(static_cast<int32_t>(snap.forced_mode));
        }

        m_metricCommitted.Text(std::to_wstring(snap.committed_clauses));
        m_metricZbt.Text(std::to_wstring(snap.zbt_updates));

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
        std::string ep = g_endpoint;
        std::thread([this, disp, ep]() {
            auto snap = HalfcutIpc::QuerySnapshot(ep);
            disp.TryEnqueue([this, snap]() {
                if (m_root) ApplySnapshotToUi(snap);
            });
        }).detach();
    }

    void PushImeMode() {
        if (m_suppressEvents) return;
        bool live = m_liveToggle.IsOn();
        bool jpen = m_autoJpEnToggle.IsOn();
        auto disp = m_dispatcher;
        std::string ep = g_endpoint;
        std::thread([this, disp, ep, live, jpen]() {
            std::vector<uint8_t> req = { 0x0D, static_cast<uint8_t>(live ? 1 : 0), static_cast<uint8_t>(jpen ? 1 : 0) };
            std::string err;
            auto resp = HalfcutIpc::Call(ep, req, &err);
            auto snap = HalfcutIpc::QuerySnapshot(ep);
            disp.TryEnqueue([this, resp, err, snap]() {
                ApplySnapshotToUi(snap);
                if (!resp) ShowBanner(Utf8ToWide(err), true);
            });
        }).detach();
    }

    void PushForcedMode() {
        if (m_suppressEvents) return;
        int32_t idx = m_forcedModeCombo.SelectedIndex();
        if (idx < 0 || idx > 3) return;
        uint8_t mode = static_cast<uint8_t>(idx);
        auto disp = m_dispatcher;
        std::string ep = g_endpoint;
        std::thread([this, disp, ep, mode]() {
            std::vector<uint8_t> req = { 0x11, mode };
            std::string err;
            auto resp = HalfcutIpc::Call(ep, req, &err);
            auto snap = HalfcutIpc::QuerySnapshot(ep);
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
            m_pageSubtitle.Text(L"リアルタイム漢字変換、モードレス日英認識、既定の入力文字種を設定します");
        } else if (tag == L"learning") {
            m_pageTitle.Text(L"学習とユーザー辞書");
            m_pageSubtitle.Text(L"Galois-03a の個人適応学習（ZBT）とユーザー学習辞書を管理します");
        } else if (tag == L"shortcuts") {
            m_pageTitle.Text(L"キーボードショートカット");
            m_pageSubtitle.Text(L"変換中に使用できる文字種変換・1ストローク確定・インライン訂正操作の一覧です");
        } else if (tag == L"system") {
            m_pageTitle.Text(L"モデルとシステム");
            m_pageSubtitle.Text(L"推論モデル・辞書の稼働ステータス確認、ホットリロード、常駐の終了を行います");
        }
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

        int w = std::min<int>(scale(960), std::max<int>(640, work.right - work.left - scale(32)));
        int h = std::min<int>(scale(680), std::max<int>(480, work.bottom - work.top - scale(32)));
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

        m_liveToggle.Toggled([this](IInspectable const&, RoutedEventArgs const&) { PushImeMode(); });
        m_autoJpEnToggle.Toggled([this](IInspectable const&, RoutedEventArgs const&) { PushImeMode(); });
        m_forcedModeCombo.SelectionChanged([this](IInspectable const&, SelectionChangedEventArgs const&) { PushForcedMode(); });

        m_resetSessionBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            auto disp = m_dispatcher;
            std::string ep = g_endpoint;
            std::thread([this, disp, ep]() {
                std::string err;
                auto resp = HalfcutIpc::Call(ep, { 0x06 }, &err); // REQ_RESET_SESSION
                auto snap = HalfcutIpc::QuerySnapshot(ep);
                disp.TryEnqueue([this, resp, err, snap]() {
                    ApplySnapshotToUi(snap);
                    if (!resp) ShowBanner(Utf8ToWide(err), true);
                    else ShowBanner(L"変換セッションの入力文脈キャッシュをリセットしました。", false);
                });
            }).detach();
        });

        m_teachAddBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            std::wstring rawW = m_teachReadingBox.Text().c_str();
            std::wstring surfW = m_teachSurfaceBox.Text().c_str();
            // Trim whitespace
            auto trim = [](std::wstring& s) {
                while (!s.empty() && std::iswspace(s.front())) s.erase(s.begin());
                while (!s.empty() && std::iswspace(s.back())) s.pop_back();
            };
            trim(rawW);
            trim(surfW);
            if (rawW.empty() || surfW.empty()) {
                ShowBanner(L"「よみ / ローマ字」と「変換後の表記」の両方を入力してください。", true);
                return;
            }
            std::string rawUtf8 = WideToUtf8(rawW);
            std::string surfUtf8 = WideToUtf8(surfW);
            m_teachAddBtn.IsEnabled(false);
            auto disp = m_dispatcher;
            std::string ep = g_endpoint;
            std::thread([this, disp, ep, rawUtf8, surfUtf8, surfW]() {
                std::vector<uint8_t> req = { 0x0E }; // REQ_TEACH_COMMIT
                HalfcutIpc::PutStr(req, rawUtf8);
                HalfcutIpc::PutStr(req, surfUtf8);
                std::string err;
                auto resp = HalfcutIpc::Call(ep, req, &err);
                auto snap = HalfcutIpc::QuerySnapshot(ep);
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
                        ShowBanner(L"「" + surfW + L"」をユーザー辞書と ZBT へ登録しました。", false);
                    }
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
            std::string ep = g_endpoint;
            std::thread([this, disp, ep]() {
                std::vector<uint8_t> req = { 0x0B, 0x00 }; // REQ_RELOAD_MODEL(None) -> reloads user_lexicon.tsv + .hcpt
                std::string err;
                auto resp = HalfcutIpc::Call(ep, req, &err);
                auto snap = HalfcutIpc::QuerySnapshot(ep);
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
                            std::to_wstring(snap.lexicon_entries) + L" 語）。",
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
            std::string ep = g_endpoint;
            std::thread([this, disp, ep, pathUtf8, deltaPath]() {
                std::vector<uint8_t> req = { 0x08 }; // REQ_SAVE_DELTA
                HalfcutIpc::PutStr(req, pathUtf8);
                std::string err;
                auto resp = HalfcutIpc::Call(ep, req, &err);
                auto snap = HalfcutIpc::QuerySnapshot(ep);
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
            std::string ep = g_endpoint;
            std::thread([this, disp, ep]() {
                std::string err;
                HalfcutIpc::Call(ep, { 0x09 }, &err); // REQ_SHUTDOWN
                disp.TryEnqueue([this]() {
                    if (m_window) m_window.Close();
                });
            }).detach();
        });

        m_window.Closed([this](IInspectable const&, WindowEventArgs const&) {
            if (m_pollTimer) m_pollTimer.Stop();
            if (m_activatorHwnd) {
                DestroyWindow(m_activatorHwnd);
                m_activatorHwnd = nullptr;
            }
            if (m_iconBig) { DestroyIcon(m_iconBig); m_iconBig = nullptr; }
            if (m_iconSmall) { DestroyIcon(m_iconSmall); m_iconSmall = nullptr; }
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
        m_forcedModeCombo = Find<ComboBox>(L"ForcedModeCombo");
        m_resetSessionBtn = Find<Button>(L"ResetSessionBtn");

        m_metricCommitted = Find<TextBlock>(L"MetricCommittedText");
        m_metricZbt = Find<TextBlock>(L"MetricZbtText");
        m_metricLexicon = Find<TextBlock>(L"MetricLexiconText");
        m_teachReadingBox = Find<TextBox>(L"TeachReadingBox");
        m_teachSurfaceBox = Find<TextBox>(L"TeachSurfaceBox");
        m_teachAddBtn = Find<Button>(L"TeachAddBtn");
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
            constexpr char kOkMsg[] = "HALFCUT_WINUI3_XAML_VERIFIED\n";
            HANDLE hOut = GetStdHandle(STD_OUTPUT_HANDLE);
            if (hOut && hOut != INVALID_HANDLE_VALUE) {
                DWORD written = 0;
                WriteFile(hOut, kOkMsg, static_cast<DWORD>(sizeof(kOkMsg) - 1), &written, nullptr);
            }
            m_dispatcher.TryEnqueue([w = m_window]() { w.Close(); });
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
                g_endpoint = WideToUtf8(argv[++i]);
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

    MddBootstrapShutdown();
    WSACleanup();
    if (hMutex) {
        ReleaseMutex(hMutex);
        CloseHandle(hMutex);
    }
    return exitCode;
}
