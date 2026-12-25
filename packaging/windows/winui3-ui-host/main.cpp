// Genuine Microsoft WinUI 3 / Windows App SDK 1.8 Resident In-Typing UI Overlay Host for Halfcut IME.
// Pre-warmed out-of-process overlay (TextInputHost model) rendering:
//   1. Candidate Selection Card & Floating 6-Pill Forced-Mode HUD (non-activating DesktopAcrylicBackdrop)
//   2. Ctrl x 2 Inline Correction & Immediate Learning Card (genuine WinUI 3 TextBox + DesktopAcrylicBackdrop)
// Communicates with halfcut_win_tsf.dll over a per-user Windows Named Pipe with AppContainer ACL
// (\\.\pipe\halfcut-ui-<fnv1a64_hex>, "HCU1") and optional 32-byte token auth (CMD_AUTH).
// TCP fallback is permitted only when HALFCUT_UI_ENDPOINT is explicitly set (requires CMD_AUTH).

#define UNICODE
#define _UNICODE
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <sddl.h>
#include <dwmapi.h>
#include <shellapi.h>
#include <shellscalingapi.h>
#include <shobjidl.h>
#include <MddBootstrap.h>
#include <microsoft.ui.xaml.window.h>
#undef GetCurrentTime

#pragma comment(lib, "advapi32.lib")

#include <winrt/Windows.Foundation.h>
#include <winrt/Windows.Foundation.Collections.h>
#include <winrt/Windows.Graphics.h>
#include <winrt/Windows.System.h>
#include <winrt/Windows.UI.Text.h>
#include <winrt/Windows.UI.Xaml.Interop.h>
#include <winrt/Microsoft.UI.h>
#include <winrt/Microsoft.UI.Input.h>
#include <winrt/Microsoft.UI.Interop.h>
#include <winrt/Microsoft.UI.Dispatching.h>
#include <winrt/Microsoft.UI.Windowing.h>
#include <winrt/Microsoft.UI.Xaml.h>
#include <winrt/Microsoft.UI.Xaml.Controls.h>
#include <winrt/Microsoft.UI.Xaml.Controls.Primitives.h>
#include <winrt/Microsoft.UI.Xaml.Input.h>
#include <winrt/Microsoft.UI.Xaml.Markup.h>
#include <winrt/Microsoft.UI.Xaml.Media.h>
#include <winrt/Microsoft.UI.Xaml.XamlTypeInfo.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cwctype>
#include <limits>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>
#include <thread>
#include <unordered_map>
#include <vector>

using namespace winrt;
using namespace Microsoft::UI::Dispatching;
using namespace Microsoft::UI::Windowing;
using namespace Microsoft::UI::Xaml;
using namespace Microsoft::UI::Xaml::Controls;
using namespace Microsoft::UI::Xaml::Controls::Primitives;
using namespace Microsoft::UI::Xaml::Input;
using namespace Microsoft::UI::Xaml::Markup;
using namespace Microsoft::UI::Xaml::Media;

namespace {

constexpr wchar_t kSingleInstanceMutex[] = L"Local\\HalfcutWinUI3UiHostMutex";
constexpr wchar_t kPipeSddl[] = L"D:(A;;GA;;;OW)(A;;GRGW;;;AC)(A;;GRGW;;;S-1-15-2-2)S:(ML;;NW;;;LW)";
constexpr DWORD kPipeBufferSize = 65536;
constexpr size_t kAuthTokenLen = 32;
constexpr uint32_t kMaxFrameLen = 65536;

// HCU1 Frame Opcodes (Client -> UI Host)
constexpr uint8_t CMD_SHOW_CANDIDATES = 0x01;
constexpr uint8_t CMD_HIDE_CANDIDATES = 0x02;
constexpr uint8_t CMD_SHOW_TEACH      = 0x03;
constexpr uint8_t CMD_HIDE_TEACH      = 0x04;
constexpr uint8_t CMD_SHUTDOWN_HOST   = 0x05;
constexpr uint8_t CMD_PING            = 0x06;
constexpr uint8_t CMD_AUTH            = 0x07;

// HCU1 Frame Opcodes (UI Host -> Client)
constexpr uint8_t EVT_PONG            = 0x80;
constexpr uint8_t EVT_CANDIDATE_KEY   = 0x81;
constexpr uint8_t EVT_TEACH_SUBMIT    = 0x82;
constexpr uint8_t EVT_TEACH_CANCEL    = 0x83;
constexpr uint8_t EVT_TEACH_DISMISS   = 0x84;
constexpr uint8_t EVT_AUTH_OK         = 0x85;
constexpr uint8_t EVT_AUTH_FAIL       = 0x86;

// EVT_CANDIDATE_KEY paging action codes
constexpr uint8_t kActionPageUp       = 0x20;
constexpr uint8_t kActionPageDown     = 0x21;

// HCU1 v2 CMD_SHOW_CANDIDATES extension flags
constexpr uint8_t kCandFlagPrediction      = 0x01;
constexpr uint8_t kCandFlagVerticalWriting = 0x02;

struct HalfcutUiHostApp;

bool g_smokeTest = false;
HalfcutUiHostApp* g_app = nullptr;
WNDPROC g_origCandWndProc = nullptr;
WNDPROC g_origTeachWndProc = nullptr;
std::wstring g_explicitEndpointEnv;
bool g_hasExplicitEndpoint = false;

enum class TransportKind {
    NamedPipe,
    Tcp,
};

struct EndpointSpec {
    TransportKind kind = TransportKind::NamedPipe;
    std::wstring pipeName; // \\.\pipe\...
    std::string tcpAddr;   // host:port (when kind == Tcp)
};

EndpointSpec g_endpoint;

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

std::wstring LoadEmbeddedXamlResource(int resourceId) {
    HMODULE hMod = GetModuleHandleW(nullptr);
    HRSRC hRes = FindResourceW(hMod, MAKEINTRESOURCEW(resourceId), RT_RCDATA);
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
// Deterministic 0ms Romaji / Kana / Katakana / Alphanumeric Transliteration
// (Exact parity with crates/halfcut-win-tsf/src/translit.rs for TeachWindow)
// ============================================================================
enum class TeachQuickMode : int {
    Hiragana     = 0,
    Katakana     = 1,
    HalfKatakana = 2,
    FullAscii    = 3,
    HalfAscii    = 4,
};

bool IsAsciiVowel(char c) {
    return c == 'a' || c == 'i' || c == 'u' || c == 'e' || c == 'o';
}

bool IsAsciiVowelOrY(char c) {
    return IsAsciiVowel(c) || c == 'y';
}

std::wstring_view MatchRomaji1(char c) {
    switch (c) {
        case 'a': return L"あ";
        case 'i': return L"い";
        case 'u': return L"う";
        case 'e': return L"え";
        case 'o': return L"お";
        default:  return {};
    }
}

std::wstring_view MatchRomaji3(char a, char b, char c) {
    char key[4] = { a, b, c, '\0' };
    std::string_view s(key, 3);
    if (s == "sha" || s == "sya") return L"しゃ";
    if (s == "shi") return L"し";
    if (s == "shu" || s == "syu") return L"しゅ";
    if (s == "she" || s == "sye") return L"しぇ";
    if (s == "sho" || s == "syo") return L"しょ";
    if (s == "cha" || s == "tya" || s == "cya") return L"ちゃ";
    if (s == "chi") return L"ち";
    if (s == "chu" || s == "tyu" || s == "cyu") return L"ちゅ";
    if (s == "che" || s == "tye" || s == "cye") return L"ちぇ";
    if (s == "cho" || s == "tyo" || s == "cyo") return L"ちょ";
    if (s == "tsu") return L"つ";
    if (s == "tsa") return L"つぁ";
    if (s == "tsi") return L"つぃ";
    if (s == "tse") return L"つぇ";
    if (s == "tso") return L"つぉ";
    if (s == "tha") return L"てゃ";
    if (s == "thi") return L"てぃ";
    if (s == "thu") return L"てゅ";
    if (s == "the") return L"てぇ";
    if (s == "tho") return L"てょ";
    if (s == "twu") return L"とぅ";
    if (s == "dwu") return L"どぅ";
    if (s == "kwa") return L"くぁ";
    if (s == "gwa") return L"ぐぁ";
    if (s == "kya") return L"きゃ";
    if (s == "kyi") return L"きぃ";
    if (s == "kyu") return L"きゅ";
    if (s == "kye") return L"きぇ";
    if (s == "kyo") return L"きょ";
    if (s == "gya") return L"ぎゃ";
    if (s == "gyi") return L"ぎぃ";
    if (s == "gyu") return L"ぎゅ";
    if (s == "gye") return L"ぎぇ";
    if (s == "gyo") return L"ぎょ";
    if (s == "zya" || s == "jya") return L"じゃ";
    if (s == "zyi" || s == "jyi") return L"じぃ";
    if (s == "zyu" || s == "jyu") return L"じゅ";
    if (s == "zye" || s == "jye") return L"じぇ";
    if (s == "zyo" || s == "jyo") return L"じょ";
    if (s == "dya") return L"ぢゃ";
    if (s == "dyi") return L"ぢぃ";
    if (s == "dyu") return L"ぢゅ";
    if (s == "dye") return L"ぢぇ";
    if (s == "dyo") return L"ぢょ";
    if (s == "dha") return L"でゃ";
    if (s == "dhi") return L"でぃ";
    if (s == "dhu") return L"でゅ";
    if (s == "dhe") return L"でぇ";
    if (s == "dho") return L"でょ";
    if (s == "nya") return L"にゃ";
    if (s == "nyi") return L"にぃ";
    if (s == "nyu") return L"にゅ";
    if (s == "nye") return L"にぇ";
    if (s == "nyo") return L"にょ";
    if (s == "hya") return L"ひゃ";
    if (s == "hyi") return L"ひぃ";
    if (s == "hyu") return L"ひゅ";
    if (s == "hye") return L"ひぇ";
    if (s == "hyo") return L"ひょ";
    if (s == "bya") return L"びゃ";
    if (s == "byi") return L"びぃ";
    if (s == "byu") return L"びゅ";
    if (s == "bye") return L"びぇ";
    if (s == "byo") return L"びょ";
    if (s == "pya") return L"ぴゃ";
    if (s == "pyi") return L"ぴぃ";
    if (s == "pyu") return L"ぴゅ";
    if (s == "pye") return L"ぴぇ";
    if (s == "pyo") return L"ぴょ";
    if (s == "mya") return L"みゃ";
    if (s == "myi") return L"みぃ";
    if (s == "myu") return L"みゅ";
    if (s == "mye") return L"みぇ";
    if (s == "myo") return L"みょ";
    if (s == "rya") return L"りゃ";
    if (s == "ryi") return L"りぃ";
    if (s == "ryu") return L"りゅ";
    if (s == "rye") return L"りぇ";
    if (s == "ryo") return L"りょ";
    if (s == "fya") return L"ふゃ";
    if (s == "fyu") return L"ふゅ";
    if (s == "fyo") return L"ふょ";
    if (s == "vya") return L"ゔゃ";
    if (s == "vyu") return L"ゔゅ";
    if (s == "vyo") return L"ゔょ";
    if (s == "wha") return L"うぁ";
    if (s == "whi") return L"うぃ";
    if (s == "whe") return L"うぇ";
    if (s == "who") return L"うぉ";
    if (s == "xtu" || s == "ltu") return L"っ";
    if (s == "xya" || s == "lya") return L"ゃ";
    if (s == "xyu" || s == "lyu") return L"ゅ";
    if (s == "xyo" || s == "lyo") return L"ょ";
    if (s == "xwa" || s == "lwa") return L"ゎ";
    return {};
}

std::wstring_view MatchRomaji2(char a, char b) {
    if (a == 'z') {
        switch (b) {
            case 'h': return L"←";
            case 'j': return L"↓";
            case 'k': return L"↑";
            case 'l': return L"→";
            case '[': return L"『";
            case ']': return L"』";
            case ',': return L"‥";
            case '.': return L"…";
            case '/': return L"・";
            case '-': return L"〜";
            default: break;
        }
    }
    char key[3] = { a, b, '\0' };
    std::string_view s(key, 2);
    if (s == "ka" || s == "ca") return L"か";
    if (s == "ki") return L"き";
    if (s == "ku" || s == "cu" || s == "qu") return L"く";
    if (s == "ke") return L"け";
    if (s == "ko" || s == "co") return L"こ";
    if (s == "qa") return L"くぁ";
    if (s == "qi") return L"くぃ";
    if (s == "qe") return L"くぇ";
    if (s == "qo") return L"くぉ";
    if (s == "ga") return L"が";
    if (s == "gi") return L"ぎ";
    if (s == "gu") return L"ぐ";
    if (s == "ge") return L"げ";
    if (s == "go") return L"ご";
    if (s == "sa") return L"さ";
    if (s == "si" || s == "ci") return L"し";
    if (s == "su") return L"す";
    if (s == "se" || s == "ce") return L"せ";
    if (s == "so") return L"そ";
    if (s == "za") return L"ざ";
    if (s == "zi" || s == "ji") return L"じ";
    if (s == "zu") return L"ず";
    if (s == "ze") return L"ぜ";
    if (s == "zo") return L"ぞ";
    if (s == "ja") return L"じゃ";
    if (s == "ju") return L"じゅ";
    if (s == "je") return L"じぇ";
    if (s == "jo") return L"じょ";
    if (s == "ta") return L"た";
    if (s == "ti") return L"ち";
    if (s == "tu") return L"つ";
    if (s == "te") return L"て";
    if (s == "to") return L"と";
    if (s == "da") return L"だ";
    if (s == "di") return L"ぢ";
    if (s == "du") return L"づ";
    if (s == "de") return L"で";
    if (s == "do") return L"ど";
    if (s == "na") return L"な";
    if (s == "ni") return L"に";
    if (s == "nu") return L"ぬ";
    if (s == "ne") return L"ね";
    if (s == "no") return L"の";
    if (s == "ha") return L"は";
    if (s == "hi") return L"ひ";
    if (s == "hu" || s == "fu") return L"ふ";
    if (s == "he") return L"へ";
    if (s == "ho") return L"ほ";
    if (s == "fa") return L"ふぁ";
    if (s == "fi") return L"ふぃ";
    if (s == "fe") return L"ふぇ";
    if (s == "fo") return L"ふぉ";
    if (s == "ba") return L"ば";
    if (s == "bi") return L"び";
    if (s == "bu") return L"ぶ";
    if (s == "be") return L"べ";
    if (s == "bo") return L"ぼ";
    if (s == "pa") return L"ぱ";
    if (s == "pi") return L"ぴ";
    if (s == "pu") return L"ぷ";
    if (s == "pe") return L"ぺ";
    if (s == "po") return L"ぽ";
    if (s == "ma") return L"ま";
    if (s == "mi") return L"み";
    if (s == "mu") return L"む";
    if (s == "me") return L"め";
    if (s == "mo") return L"も";
    if (s == "ya") return L"や";
    if (s == "yu") return L"ゆ";
    if (s == "yo") return L"よ";
    if (s == "ra") return L"ら";
    if (s == "ri") return L"り";
    if (s == "ru") return L"る";
    if (s == "re") return L"れ";
    if (s == "ro") return L"ろ";
    if (s == "wa") return L"わ";
    if (s == "wi") return L"うぃ";
    if (s == "we") return L"うぇ";
    if (s == "wo") return L"を";
    if (s == "va") return L"ゔぁ";
    if (s == "vi") return L"ゔぃ";
    if (s == "vu") return L"ゔ";
    if (s == "ve") return L"ゔぇ";
    if (s == "vo") return L"ゔぉ";
    if (s == "xa" || s == "la") return L"ぁ";
    if (s == "xi" || s == "li") return L"ぃ";
    if (s == "xu" || s == "lu") return L"ぅ";
    if (s == "xe" || s == "le") return L"ぇ";
    if (s == "xo" || s == "lo") return L"ぉ";
    if (s == "xn") return L"ん";
    return {};
}

std::wstring TranslitHiragana(std::string const& raw) {
    std::string lower = raw;
    for (char& ch : lower) {
        if (ch >= 'A' && ch <= 'Z') ch = static_cast<char>(ch - 'A' + 'a');
    }
    std::wstring wchars = Utf8ToWide(lower);
    std::wstring out;
    out.reserve(wchars.size() * 2);

    size_t i = 0;
    while (i < wchars.size()) {
        wchar_t wc0 = wchars[i];
        if (wc0 > 0x7F) {
            out.push_back(wc0);
            ++i;
            continue;
        }
        char c0 = static_cast<char>(wc0);
        switch (c0) {
            case '-': out.push_back(L'ー'); ++i; continue;
            case '.': out.push_back(L'。'); ++i; continue;
            case ',': out.push_back(L'、'); ++i; continue;
            case '[': out.push_back(L'「'); ++i; continue;
            case ']': out.push_back(L'」'); ++i; continue;
            case '?': out.push_back(L'？'); ++i; continue;
            case '!': out.push_back(L'！'); ++i; continue;
            case '/': out.push_back(L'・'); ++i; continue;
            case '~': out.push_back(L'〜'); ++i; continue;
            default: break;
        }

        auto atAscii = [&](size_t off) -> char {
            if (i + off >= wchars.size() || wchars[i + off] > 0x7F) return '\0';
            return static_cast<char>(wchars[i + off]);
        };

        if (c0 == 'n') {
            char c1 = atAscii(1);
            if (c1 == '\0' && i + 1 >= wchars.size()) {
                out.push_back(L'ん');
                ++i;
                continue;
            }
            if (c1 == '\'' || c1 == 'n') {
                out.push_back(L'ん');
                i += 2;
                continue;
            }
            if (c1 >= 'a' && c1 <= 'z' && !IsAsciiVowelOrY(c1)) {
                out.push_back(L'ん');
                ++i;
                continue;
            }
        }

        char c1 = atAscii(1);
        char c2 = atAscii(2);
        char c3 = atAscii(3);

        if (c0 == 't' && c1 == 'c' && c2 == 'h') {
            out.push_back(L'っ');
            ++i;
            continue;
        }
        if (c0 >= 'a' && c0 <= 'z' && !IsAsciiVowel(c0) && c0 != 'n' && c1 == c0) {
            out.push_back(L'っ');
            ++i;
            continue;
        }
        if ((c0 == 'x' || c0 == 'l') && c1 == 't' && c2 == 's' && c3 == 'u') {
            out.push_back(L'っ');
            i += 4;
            continue;
        }
        if (c1 != '\0' && c2 != '\0') {
            if (auto m3 = MatchRomaji3(c0, c1, c2); !m3.empty()) {
                out.append(m3);
                i += 3;
                continue;
            }
        }
        if (c1 != '\0') {
            if (auto m2 = MatchRomaji2(c0, c1); !m2.empty()) {
                out.append(m2);
                i += 2;
                continue;
            }
        }
        if (auto m1 = MatchRomaji1(c0); !m1.empty()) {
            out.append(m1);
            ++i;
            continue;
        }
        out.push_back(wc0);
        ++i;
    }
    return out;
}

std::wstring TranslitKatakana(std::string const& raw) {
    std::wstring hira = TranslitHiragana(raw);
    for (wchar_t& wc : hira) {
        if (wc >= 0x3041 && wc <= 0x3096) {
            wc = static_cast<wchar_t>(wc + 0x60);
        }
    }
    return hira;
}

std::wstring TranslitHalfKatakana(std::string const& raw) {
    std::wstring kata = TranslitKatakana(raw);
    std::wstring out;
    out.reserve(kata.size() * 2);
    for (wchar_t ch : kata) {
        std::wstring_view m;
        switch (ch) {
            case L'ア': m = L"ｱ"; break; case L'イ': m = L"ｲ"; break; case L'ウ': m = L"ｳ"; break;
            case L'エ': m = L"ｴ"; break; case L'オ': m = L"ｵ"; break; case L'カ': m = L"ｶ"; break;
            case L'キ': m = L"ｷ"; break; case L'ク': m = L"ｸ"; break; case L'ケ': m = L"ｹ"; break;
            case L'コ': m = L"ｺ"; break; case L'サ': m = L"ｻ"; break; case L'シ': m = L"ｼ"; break;
            case L'ス': m = L"ｽ"; break; case L'セ': m = L"ｾ"; break; case L'ソ': m = L"ｿ"; break;
            case L'タ': m = L"ﾀ"; break; case L'チ': m = L"ﾁ"; break; case L'ツ': m = L"ﾂ"; break;
            case L'テ': m = L"ﾃ"; break; case L'ト': m = L"ﾄ"; break; case L'ナ': m = L"ﾅ"; break;
            case L'ニ': m = L"ﾆ"; break; case L'ヌ': m = L"ﾇ"; break; case L'ネ': m = L"ﾈ"; break;
            case L'ノ': m = L"ﾉ"; break; case L'ハ': m = L"ﾊ"; break; case L'ヒ': m = L"ﾋ"; break;
            case L'フ': m = L"ﾌ"; break; case L'ヘ': m = L"ﾍ"; break; case L'ホ': m = L"ﾎ"; break;
            case L'マ': m = L"ﾏ"; break; case L'ミ': m = L"ﾐ"; break; case L'ム': m = L"ﾑ"; break;
            case L'メ': m = L"ﾒ"; break; case L'モ': m = L"ﾓ"; break; case L'ヤ': m = L"ﾔ"; break;
            case L'ユ': m = L"ﾕ"; break; case L'ヨ': m = L"ﾖ"; break; case L'ラ': m = L"ﾗ"; break;
            case L'リ': m = L"ﾘ"; break; case L'ル': m = L"ﾙ"; break; case L'レ': m = L"ﾚ"; break;
            case L'ロ': m = L"ﾛ"; break; case L'ワ': m = L"ﾜ"; break; case L'ヲ': m = L"ｦ"; break;
            case L'ン': m = L"ﾝ"; break; case L'ァ': m = L"ｧ"; break; case L'ィ': m = L"ｨ"; break;
            case L'ゥ': m = L"ｩ"; break; case L'ェ': m = L"ｪ"; break; case L'ォ': m = L"ｫ"; break;
            case L'ャ': m = L"ｬ"; break; case L'ュ': m = L"ｭ"; break; case L'ョ': m = L"ｮ"; break;
            case L'ッ': m = L"ｯ"; break; case L'ガ': m = L"ｶﾞ"; break; case L'ギ': m = L"ｷﾞ"; break;
            case L'グ': m = L"ｸﾞ"; break; case L'ゲ': m = L"ｹﾞ"; break; case L'ゴ': m = L"ｺﾞ"; break;
            case L'ザ': m = L"ｻﾞ"; break; case L'ジ': m = L"ｼﾞ"; break; case L'ズ': m = L"ｽﾞ"; break;
            case L'ゼ': m = L"ｾﾞ"; break; case L'ゾ': m = L"ｿﾞ"; break; case L'ダ': m = L"ﾀﾞ"; break;
            case L'ヂ': m = L"ﾁﾞ"; break; case L'ヅ': m = L"ﾂﾞ"; break; case L'デ': m = L"ﾃﾞ"; break;
            case L'ド': m = L"ﾄﾞ"; break; case L'バ': m = L"ﾊﾞ"; break; case L'ビ': m = L"ﾋﾞ"; break;
            case L'ブ': m = L"ﾌﾞ"; break; case L'ベ': m = L"ﾍﾞ"; break; case L'ボ': m = L"ﾎﾞ"; break;
            case L'パ': m = L"ﾊﾟ"; break; case L'ピ': m = L"ﾋﾟ"; break; case L'プ': m = L"ﾌﾟ"; break;
            case L'ペ': m = L"ﾍﾟ"; break; case L'ポ': m = L"ﾎﾟ"; break; case L'ヴ': m = L"ｳﾞ"; break;
            case L'ー': m = L"ｰ"; break; case L'。': m = L"｡"; break; case L'、': m = L"､"; break;
            case L'「': m = L"｢"; break; case L'」': m = L"｣"; break; case L'・': m = L"･"; break;
            default: break;
        }
        if (!m.empty()) out.append(m);
        else out.push_back(ch);
    }
    return out;
}

std::string ToAsciiTitleCase(std::string const& raw) {
    std::string out;
    out.reserve(raw.size());
    bool head = true;
    for (char ch : raw) {
        if ((ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z')) {
            if (head) {
                out.push_back((ch >= 'a' && ch <= 'z') ? static_cast<char>(ch - 'a' + 'A') : ch);
                head = false;
            } else {
                out.push_back((ch >= 'A' && ch <= 'Z') ? static_cast<char>(ch - 'A' + 'a') : ch);
            }
        } else {
            out.push_back(ch);
            head = (ch == ' ' || ch == '_' || ch == '-' || ch == '/' || ch == '.');
        }
    }
    return out;
}

std::string TranslitHalfAsciiUtf8(std::string const& raw, uint8_t step) {
    bool allLower = true;
    for (char ch : raw) {
        if (ch >= 'A' && ch <= 'Z') { allLower = false; break; }
    }
    auto toUpper = [](std::string s) {
        for (char& c : s) if (c >= 'a' && c <= 'z') c = static_cast<char>(c - 'a' + 'A');
        return s;
    };
    auto toLower = [](std::string s) {
        for (char& c : s) if (c >= 'A' && c <= 'Z') c = static_cast<char>(c - 'A' + 'a');
        return s;
    };
    if (allLower) {
        switch (step % 3) {
            case 0: return raw;
            case 1: return toUpper(raw);
            default: return ToAsciiTitleCase(raw);
        }
    } else {
        switch (step % 4) {
            case 0: return raw;
            case 1: return toLower(raw);
            case 2: return toUpper(raw);
            default: return ToAsciiTitleCase(raw);
        }
    }
}

std::wstring TranslitHalfAscii(std::string const& raw, uint8_t step) {
    return Utf8ToWide(TranslitHalfAsciiUtf8(raw, step));
}

std::wstring TranslitFullAscii(std::string const& raw, uint8_t step) {
    std::wstring half = TranslitHalfAscii(raw, step);
    for (wchar_t& wc : half) {
        if (wc == L' ') wc = 0x3000;
        else if (wc >= 0x21 && wc <= 0x7E) wc = static_cast<wchar_t>(wc - 0x21 + 0xFF01);
    }
    return half;
}

std::optional<TeachQuickMode> DetectMatchingQuickMode(std::string const& raw, std::wstring const& cur) {
    if (raw.empty() || cur.empty()) return std::nullopt;
    if (cur == TranslitHiragana(raw)) return TeachQuickMode::Hiragana;
    if (cur == TranslitKatakana(raw)) return TeachQuickMode::Katakana;
    if (cur == TranslitHalfKatakana(raw)) return TeachQuickMode::HalfKatakana;
    for (uint8_t s = 0; s < 4; ++s) {
        if (cur == TranslitFullAscii(raw, s)) return TeachQuickMode::FullAscii;
    }
    std::wstring rawW = Utf8ToWide(raw);
    if (cur.size() == rawW.size()) {
        bool ciEq = true;
        for (size_t i = 0; i < cur.size(); ++i) {
            wchar_t a = cur[i], b = rawW[i];
            if (a >= L'A' && a <= L'Z') a = static_cast<wchar_t>(a - L'A' + L'a');
            if (b >= L'A' && b <= L'Z') b = static_cast<wchar_t>(b - L'A' + L'a');
            if (a != b) { ciEq = false; break; }
        }
        if (ciEq) return TeachQuickMode::HalfAscii;
    }
    return std::nullopt;
}

// ============================================================================
// Binary HCU1 Reader / Writer & Request Payloads
// ============================================================================
struct BinReader {
    std::vector<uint8_t> const& buf;
    size_t pos = 0;

    bool GetU8(uint8_t& v) {
        if (pos + 1 > buf.size()) return false;
        v = buf[pos++];
        return true;
    }
    bool GetI32(int32_t& v) {
        if (pos + 4 > buf.size()) return false;
        std::memcpy(&v, buf.data() + pos, 4);
        pos += 4;
        return true;
    }
    bool GetU32(uint32_t& v) {
        if (pos + 4 > buf.size()) return false;
        std::memcpy(&v, buf.data() + pos, 4);
        pos += 4;
        return true;
    }
    bool GetU64(uint64_t& v) {
        if (pos + 8 > buf.size()) return false;
        std::memcpy(&v, buf.data() + pos, 8);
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

void PutU32(std::vector<uint8_t>& b, uint32_t v) {
    uint8_t tmp[4];
    std::memcpy(tmp, &v, 4);
    b.insert(b.end(), tmp, tmp + 4);
}

void PutStr(std::vector<uint8_t>& b, std::string const& s) {
    PutU32(b, static_cast<uint32_t>(s.size()));
    b.insert(b.end(), s.begin(), s.end());
}

struct CandShowReq {
    RECT caret{ 100, 100, 102, 124 };
    uint8_t activeMode = 0;
    bool compactModeOnly = false;
    uint32_t selectedIdx = 0; // global 0-based index
    uint32_t totalItems = 0;
    std::vector<std::string> items;
    // HCU1 v2 optional extension
    bool isPrediction = false;
    bool verticalWriting = false;
    uint32_t pageStart = 0;
    uint8_t pageSize = 9;
    std::vector<std::string> annotations;
};

struct TeachShowReq {
    uint64_t targetFgHwnd = 0;
    uint64_t targetFocusHwnd = 0;
    RECT caret{ 100, 100, 102, 124 };
    bool hasCandAnchor = false;
    RECT candRect{};
    std::string rawKeys;
    std::string initialSurface;
    std::string contextText;
};

// ============================================================================
// Per-User Named Pipe Endpoint, Constant-Time Token Auth, and Win32 Helpers
// ============================================================================
struct LocalFreeDeleter {
    void operator()(void* p) const noexcept {
        if (p) LocalFree(p);
    }
};

struct HandleCloser {
    void operator()(HANDLE h) const noexcept {
        if (h && h != INVALID_HANDLE_VALUE) CloseHandle(h);
    }
};

using UniqueHandle = std::unique_ptr<void, HandleCloser>;

std::wstring TrimWide(std::wstring_view s) {
    size_t start = 0;
    while (start < s.size() && std::iswspace(s[start])) ++start;
    size_t end = s.size();
    while (end > start && std::iswspace(s[end - 1])) --end;
    return std::wstring(s.substr(start, end - start));
}

std::wstring GetEnvVarWide(wchar_t const* name) {
    DWORD needed = GetEnvironmentVariableW(name, nullptr, 0);
    if (needed == 0) return {};
    std::wstring buf(static_cast<size_t>(needed), L'\0');
    DWORD got = GetEnvironmentVariableW(name, buf.data(), needed);
    if (got == 0 || got >= needed) return {};
    buf.resize(got);
    return buf;
}

// Exact match with crates/halfcut-ipc/src/transport.rs `fnv1a64`.
uint64_t Fnv1a64(std::string_view bytes) {
    uint64_t hash = 0xcbf29ce484222325ULL;
    for (unsigned char b : bytes) {
        hash ^= static_cast<uint64_t>(b);
        hash *= 0x00000100000001b3ULL;
    }
    return hash;
}

std::wstring ComputeUserHashHex() {
    std::wstring user = TrimWide(GetEnvVarWide(L"USERNAME"));
    if (user.empty()) {
        wchar_t buf[256]{};
        DWORD sz = static_cast<DWORD>(std::size(buf));
        if (GetUserNameW(buf, &sz) && sz > 0) {
            user = TrimWide(buf);
        }
    }
    std::string utf8 = WideToUtf8(user);
    for (char& ch : utf8) {
        if (ch >= 'A' && ch <= 'Z') {
            ch = static_cast<char>(ch - 'A' + 'a');
        }
    }
    if (utf8.empty()) {
        utf8 = "default";
    }
    wchar_t hex[17]{};
    std::swprintf(hex, std::size(hex), L"%016llx", static_cast<unsigned long long>(Fnv1a64(utf8)));
    return std::wstring(hex);
}

std::wstring DefaultUiHostPipeName() {
    return L"\\\\.\\pipe\\halfcut-ui-" + ComputeUserHashHex();
}

std::wstring NormalizePipeName(std::wstring_view endpoint) {
    constexpr std::wstring_view kPipeScheme = L"pipe://";
    constexpr std::wstring_view kPipePrefix = L"\\\\.\\pipe\\";
    if (endpoint.size() >= kPipeScheme.size() && endpoint.substr(0, kPipeScheme.size()) == kPipeScheme) {
        std::wstring_view rest = endpoint.substr(kPipeScheme.size());
        if (rest.size() >= kPipePrefix.size() && rest.substr(0, kPipePrefix.size()) == kPipePrefix) {
            return std::wstring(rest);
        }
        while (!rest.empty() && rest.front() == L'\\') rest.remove_prefix(1);
        return std::wstring(kPipePrefix) + std::wstring(rest);
    }
    if (endpoint.size() >= kPipePrefix.size() && endpoint.substr(0, kPipePrefix.size()) == kPipePrefix) {
        return std::wstring(endpoint);
    }
    return {};
}

EndpointSpec ResolveEndpointSpec(std::wstring_view explicitEndpoint) {
    EndpointSpec spec;
    std::wstring trimmed = TrimWide(explicitEndpoint);
    if (trimmed.empty()) {
        spec.kind = TransportKind::NamedPipe;
        spec.pipeName = DefaultUiHostPipeName();
        return spec;
    }

    std::wstring pipe = NormalizePipeName(trimmed);
    if (!pipe.empty()) {
        spec.kind = TransportKind::NamedPipe;
        spec.pipeName = std::move(pipe);
        return spec;
    }

    // Explicit HALFCUT_UI_ENDPOINT TCP fallback only.
    constexpr std::wstring_view kTcpScheme = L"tcp://";
    if (trimmed.size() >= kTcpScheme.size() && trimmed.substr(0, kTcpScheme.size()) == kTcpScheme) {
        trimmed.erase(0, kTcpScheme.size());
    }
    spec.kind = TransportKind::Tcp;
    spec.tcpAddr = WideToUtf8(trimmed);
    return spec;
}

// Exact match with crates/halfcut-ipc/src/auth.rs `token_path`.
std::wstring ResolveAuthTokenPath() {
    std::wstring overridePath = TrimWide(GetEnvVarWide(L"HALFCUT_TOKEN_PATH"));
    if (!overridePath.empty()) return overridePath;

    std::wstring localAppData = TrimWide(GetEnvVarWide(L"LOCALAPPDATA"));
    if (localAppData.empty()) return {};
    if (localAppData.back() != L'\\' && localAppData.back() != L'/') {
        localAppData.push_back(L'\\');
    }
    return localAppData + L"halfcut\\ipc.token";
}

enum class TokenLoadStatus {
    Loaded,
    NotFound,
    InvalidOrError,
};

TokenLoadStatus LoadAuthToken(std::array<uint8_t, kAuthTokenLen>& outToken) {
    std::wstring path = ResolveAuthTokenPath();
    if (path.empty()) return TokenLoadStatus::NotFound;

    HANDLE hFile = CreateFileW(
        path.c_str(),
        GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        nullptr,
        OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL,
        nullptr);
    if (hFile == INVALID_HANDLE_VALUE) {
        DWORD err = GetLastError();
        if (err == ERROR_FILE_NOT_FOUND || err == ERROR_PATH_NOT_FOUND) {
            return TokenLoadStatus::NotFound;
        }
        return TokenLoadStatus::InvalidOrError;
    }
    UniqueHandle guard(hFile);

    std::array<uint8_t, kAuthTokenLen + 1> buf{};
    size_t total = 0;
    while (total < buf.size()) {
        DWORD got = 0;
        if (!ReadFile(hFile, buf.data() + total, static_cast<DWORD>(buf.size() - total), &got, nullptr)) {
            return TokenLoadStatus::InvalidOrError;
        }
        if (got == 0) break;
        total += got;
    }
    if (total != kAuthTokenLen) {
        return TokenLoadStatus::InvalidOrError;
    }
    std::memcpy(outToken.data(), buf.data(), kAuthTokenLen);
    return TokenLoadStatus::Loaded;
}

bool ConstantTimeEqual32(uint8_t const a[kAuthTokenLen], uint8_t const b[kAuthTokenLen]) {
    uint8_t diff = 0;
    for (size_t i = 0; i < kAuthTokenLen; ++i) {
        diff |= static_cast<uint8_t>(a[i] ^ b[i]);
    }
    return diff == 0;
}

bool TokenHandleIsAppContainer(HANDLE hToken) {
    DWORD isAppContainer = 0;
    DWORD retLen = 0;
    if (!GetTokenInformation(hToken, TokenIsAppContainer, &isAppContainer, sizeof(isAppContainer), &retLen)) {
        return false;
    }
    return isAppContainer != 0;
}

bool QueryNamedPipeClientIsAppContainer(HANDLE pipe) {
    ULONG clientPid = 0;
    if (GetNamedPipeClientProcessId(pipe, &clientPid) && clientPid != 0) {
        HANDLE hProc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, clientPid);
        if (hProc) {
            UniqueHandle procGuard(hProc);
            HANDLE hToken = nullptr;
            if (OpenProcessToken(hProc, TOKEN_QUERY, &hToken) && hToken) {
                UniqueHandle tokGuard(hToken);
                return TokenHandleIsAppContainer(hToken);
            }
        }
    }

    // Fallback: impersonate the pipe client briefly (safe after at least one read) to inspect TokenIsAppContainer.
    if (ImpersonateNamedPipeClient(pipe)) {
        bool isAc = false;
        HANDLE hToken = nullptr;
        if (OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, TRUE, &hToken) && hToken) {
            UniqueHandle tokGuard(hToken);
            isAc = TokenHandleIsAppContainer(hToken);
        }
        RevertToSelf();
        return isAc;
    }
    return false;
}

// Decodes CMD_SHOW_CANDIDATES payload (after opcode byte has already been consumed).
// Supports both HCU1 v1 and HCU1 v2 backward-compatible extension fields.
bool DecodeShowCandidatesPayload(BinReader& r, CandShowReq& req) {
    int32_t cl = 0, ct = 0, cr = 0, cb = 0;
    uint8_t compact = 0;
    uint32_t count = 0;
    if (!r.GetI32(cl) || !r.GetI32(ct) || !r.GetI32(cr) || !r.GetI32(cb) ||
        !r.GetU8(req.activeMode) || !r.GetU8(compact) ||
        !r.GetU32(req.selectedIdx) || !r.GetU32(req.totalItems) || !r.GetU32(count)) {
        return false;
    }
    if (count > 16) return false;
    req.caret = RECT{ cl, ct, cr, cb };
    req.compactModeOnly = (compact != 0);
    req.items.clear();
    req.items.reserve(count);
    for (uint32_t i = 0; i < count; ++i) {
        std::string s;
        if (!r.GetStr(s)) return false;
        req.items.push_back(std::move(s));
    }

    // Defaults for v1 frames
    req.isPrediction = false;
    req.verticalWriting = false;
    req.pageStart = 0;
    req.pageSize = 9;
    req.annotations.clear();

    // Optional HCU1 v2 extension
    if (r.pos < r.buf.size()) {
        uint8_t extVersion = 0;
        if (!r.GetU8(extVersion)) return false;
        if (extVersion == 2) {
            uint8_t flags = 0;
            uint32_t pageStart = 0;
            uint8_t pageSize = 0;
            uint32_t annCount = 0;
            if (!r.GetU8(flags) || !r.GetU32(pageStart) || !r.GetU8(pageSize) || !r.GetU32(annCount)) {
                return false;
            }
            if (annCount > 16) return false;
            req.isPrediction = (flags & kCandFlagPrediction) != 0;
            req.verticalWriting = (flags & kCandFlagVerticalWriting) != 0;
            req.pageStart = pageStart;
            req.pageSize = pageSize > 0 ? pageSize : 9;
            req.annotations.reserve(annCount);
            for (uint32_t i = 0; i < annCount; ++i) {
                std::string ann;
                if (!r.GetStr(ann)) return false;
                req.annotations.push_back(std::move(ann));
            }
        }
        // Ignore unknown future extension versions safely for forward compatibility.
    }
    return true;
}

void AllowUiMessagesForUipi(HWND hwnd) {
    if (!hwnd) return;
    static constexpr UINT kAllowedMessages[] = {
        WM_COPYDATA,
        WM_MOUSEWHEEL,
        WM_APP + 1,
        WM_APP + 2,
    };
    for (UINT msg : kAllowedMessages) {
        ChangeWindowMessageFilterEx(hwnd, msg, MSGFLT_ALLOW, nullptr);
    }
}

void NotifyCandidateWheelDelta(short delta);

// Non-activating WndProc for CandidateWindow so mouse clicks never steal focus from target apps,
// and compact 1-row Pill HUD heights (< 82px) are never inflated by Win32 SM_CYMINTRACK.
LRESULT CALLBACK NonActivatingCandWndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
    if (msg == WM_MOUSEACTIVATE) {
        return MA_NOACTIVATE;
    }
    if (msg == WM_MOUSEWHEEL) {
        short delta = GET_WHEEL_DELTA_WPARAM(wParam);
        if (delta != 0) {
            NotifyCandidateWheelDelta(delta);
            return 0;
        }
    }
    if (msg == WM_GETMINMAXINFO && lParam != 0) {
        LRESULT r = CallWindowProcW(g_origCandWndProc, hwnd, msg, wParam, lParam);
        auto* mmi = reinterpret_cast<MINMAXINFO*>(lParam);
        mmi->ptMinTrackSize.x = 16;
        mmi->ptMinTrackSize.y = 16;
        return r;
    }
    return CallWindowProcW(g_origCandWndProc, hwnd, msg, wParam, lParam);
}

LRESULT CALLBACK TeachPopupWndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam) {
    if (msg == WM_GETMINMAXINFO && lParam != 0) {
        LRESULT r = CallWindowProcW(g_origTeachWndProc, hwnd, msg, wParam, lParam);
        auto* mmi = reinterpret_cast<MINMAXINFO*>(lParam);
        mmi->ptMinTrackSize.x = 16;
        mmi->ptMinTrackSize.y = 16;
        return r;
    }
    return CallWindowProcW(g_origTeachWndProc, hwnd, msg, wParam, lParam);
}

struct MonitorMetrics {
    RECT workArea{ 0, 0, 1920, 1080 };
    UINT dpi = 96;
};

MonitorMetrics QueryMonitorMetricsForRect(RECT const& anchor) {
    MonitorMetrics out;
    POINT pt{
        anchor.left + std::max<LONG>(0, (anchor.right - anchor.left) / 2),
        anchor.top + std::max<LONG>(0, (anchor.bottom - anchor.top) / 2)
    };
    HMONITOR hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    if (hmon) {
        MONITORINFO mi{};
        mi.cbSize = sizeof(mi);
        if (GetMonitorInfoW(hmon, &mi) && mi.rcWork.right > mi.rcWork.left) {
            out.workArea = mi.rcWork;
        } else {
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &out.workArea, 0);
        }
        UINT dx = 96, dy = 96;
        if (SUCCEEDED(GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &dx, &dy)) && dx >= 72) {
            out.dpi = std::clamp<UINT>(dx, 72, 480);
            return out;
        }
    } else {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &out.workArea, 0);
    }
    HDC hdc = GetDC(nullptr);
    if (hdc) {
        int d = GetDeviceCaps(hdc, LOGPIXELSX);
        ReleaseDC(nullptr, hdc);
        if (d >= 72) out.dpi = std::clamp<UINT>(static_cast<UINT>(d), 72, 480);
    }
    return out;
}

int ScaleDip(int dip, UINT dpi) {
    return (dip * static_cast<int>(dpi) + 48) / 96;
}

void ConfigureBorderlessPopupChrome(HWND hwnd, AppWindow const& appWin, bool nonActivating) {
    if (!hwnd || !appWin) return;
    appWin.IsShownInSwitchers(false);
    if (auto presenter = appWin.Presenter().try_as<OverlappedPresenter>()) {
        presenter.IsResizable(false);
        presenter.IsMaximizable(false);
        presenter.IsMinimizable(false);
        presenter.IsAlwaysOnTop(true);
        presenter.SetBorderAndTitleBar(true, false);
    }

    LONG_PTR ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    ex = (ex | WS_EX_TOOLWINDOW | WS_EX_TOPMOST) & ~static_cast<LONG_PTR>(WS_EX_APPWINDOW);
    if (nonActivating) {
        ex |= WS_EX_NOACTIVATE;
    }
    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);

    DWORD corner = DWMWCP_ROUND;
    DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner, sizeof(corner));
}

// Resizes the exact XAML client area (settling Per-Monitor V2 DPI cleanly if crossing monitors)
// and aligns the visible 1px DWM rounded card edge to `(visX, visY)` in one flicker-free pass.
// When `verticalWriting` is true, anchors to the LEFT of the caret (falling back to RIGHT if near
// the left screen edge) so vertical text columns are not covered.
RECT ResizeAndMoveVisibleCard(
    HWND hwnd,
    AppWindow const& appWin,
    int visX,
    int visY,
    float dipW,
    float dipH,
    UINT targetMonDpi,
    RECT const& workArea,
    RECT const& caret,
    bool flipFromCaret,
    bool verticalWriting,
    int gapPx,
    bool showNoActivate) {
    UINT winDpi = GetDpiForWindow(hwnd);
    if (winDpi < 72) winDpi = targetMonDpi;
    if (winDpi != targetMonDpi) {
        // Crossed onto a monitor with a different DPI: move onto target monitor first so WM_DPICHANGED settles.
        appWin.Move({ std::clamp<int>(visX, workArea.left, std::max<int>(workArea.left, workArea.right - 64)),
                      std::clamp<int>(visY, workArea.top,  std::max<int>(workArea.top,  workArea.bottom - 64)) });
        winDpi = GetDpiForWindow(hwnd);
        if (winDpi < 72) winDpi = targetMonDpi;
    }

    int clientW = static_cast<int>(std::ceil(dipW * static_cast<float>(winDpi) / 96.0f));
    int clientH = static_cast<int>(std::ceil(dipH * static_cast<float>(winDpi) / 96.0f));

    int cardW = clientW + 2;
    int cardH = clientH + 2;
    if (flipFromCaret) {
        if (verticalWriting) {
            int leftX = caret.left - cardW - gapPx;
            if (leftX >= workArea.left) {
                visX = leftX;
            } else {
                visX = caret.right + gapPx;
            }
            visY = caret.top;
        } else {
            visX = caret.left;
            visY = caret.bottom + gapPx;
            if (visY + cardH > workArea.bottom) {
                int aboveY = caret.top - cardH - gapPx;
                if (aboveY >= workArea.top) {
                    visY = aboveY;
                } else {
                    visY = std::max<int>(workArea.top, workArea.bottom - cardH);
                }
            }
        }
        if (visY + cardH > workArea.bottom) {
            visY = std::max<int>(workArea.top, workArea.bottom - cardH);
        }
        if (visY < workArea.top) visY = workArea.top;
        if (visX + cardW > workArea.right) {
            visX = std::max<int>(workArea.left, workArea.right - cardW);
        }
        if (visX < workArea.left) visX = workArea.left;
    }

    // Query current non-client frame margins (`wr` vs `cr`) so we can Move + Resize atomically.
    RECT wr0{}, cr0{};
    GetWindowRect(hwnd, &wr0);
    GetClientRect(hwnd, &cr0);
    POINT clientOrigin0{ 0, 0 };
    ClientToScreen(hwnd, &clientOrigin0);

    int frameExtraW = std::max<int>(0, (wr0.right - wr0.left) - cr0.right);
    int frameExtraH = std::max<int>(0, (wr0.bottom - wr0.top) - cr0.bottom);
    int insetLeft = std::max<int>(0, clientOrigin0.x - wr0.left - 1);
    int insetTop  = std::max<int>(0, clientOrigin0.y - wr0.top - 1);
    int winX = visX - insetLeft;
    int winY = visY - insetTop;
    int winW = clientW + frameExtraW;
    int winH = clientH + frameExtraH;

    if (showNoActivate) {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            winX,
            winY,
            winW,
            winH,
            SWP_NOACTIVATE);
        if (!appWin.IsVisible()) {
            appWin.Show(false);
        }
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    } else {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            winX,
            winY,
            winW,
            winH,
            SWP_NOACTIVATE);
    }
    return RECT{ visX, visY, visX + cardW, visY + cardH };
}

// ============================================================================
// IPC Client Connection & Overlapped Named Pipe / TCP Helpers
// ============================================================================
struct ClientConn {
    TransportKind kind = TransportKind::NamedPipe;
    HANDLE pipe = INVALID_HANDLE_VALUE;
    SOCKET sock = INVALID_SOCKET;
    std::atomic<bool> authenticated{ false };
    std::atomic<bool> authFailed{ false };
    std::atomic<bool> closed{ false };
    bool isAppContainer = false;
    bool appContainerChecked = false;
    std::mutex writeMutex;
};

bool PipeReadAll(HANDLE pipe, uint8_t* dst, size_t n, HANDLE stopEvent) {
    size_t got = 0;
    while (got < n) {
        HANDLE ev = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        if (!ev) return false;
        UniqueHandle evGuard(ev);

        OVERLAPPED ov{};
        ov.hEvent = ev;
        DWORD chunk = static_cast<DWORD>(std::min<size_t>(n - got, 0x10000000));
        DWORD readBytes = 0;
        BOOL ok = ReadFile(pipe, dst + got, chunk, &readBytes, &ov);
        if (!ok) {
            DWORD err = GetLastError();
            if (err != ERROR_IO_PENDING) {
                return false;
            }
            HANDLE waitHandles[2] = { ev, stopEvent };
            DWORD count = stopEvent ? 2 : 1;
            DWORD w = WaitForMultipleObjects(count, waitHandles, FALSE, INFINITE);
            if (w != WAIT_OBJECT_0) {
                CancelIoEx(pipe, &ov);
                DWORD dummy = 0;
                GetOverlappedResult(pipe, &ov, &dummy, TRUE);
                return false;
            }
            if (!GetOverlappedResult(pipe, &ov, &readBytes, FALSE)) {
                return false;
            }
        }
        if (readBytes == 0) return false;
        got += readBytes;
    }
    return true;
}

bool PipeWriteAll(HANDLE pipe, uint8_t const* src, size_t n, HANDLE stopEvent) {
    size_t sent = 0;
    while (sent < n) {
        HANDLE ev = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        if (!ev) return false;
        UniqueHandle evGuard(ev);

        OVERLAPPED ov{};
        ov.hEvent = ev;
        DWORD chunk = static_cast<DWORD>(std::min<size_t>(n - sent, 0x10000000));
        DWORD written = 0;
        BOOL ok = WriteFile(pipe, src + sent, chunk, &written, &ov);
        if (!ok) {
            DWORD err = GetLastError();
            if (err != ERROR_IO_PENDING) {
                return false;
            }
            HANDLE waitHandles[2] = { ev, stopEvent };
            DWORD count = stopEvent ? 2 : 1;
            DWORD w = WaitForMultipleObjects(count, waitHandles, FALSE, INFINITE);
            if (w != WAIT_OBJECT_0) {
                CancelIoEx(pipe, &ov);
                DWORD dummy = 0;
                GetOverlappedResult(pipe, &ov, &dummy, TRUE);
                return false;
            }
            if (!GetOverlappedResult(pipe, &ov, &written, FALSE)) {
                return false;
            }
        }
        if (written == 0) return false;
        sent += written;
    }
    return true;
}

bool TcpRecvAll(SOCKET sock, uint8_t* dst, size_t n) {
    size_t got = 0;
    while (got < n) {
        int r = recv(sock, reinterpret_cast<char*>(dst + got), static_cast<int>(n - got), 0);
        if (r <= 0) return false;
        got += static_cast<size_t>(r);
    }
    return true;
}

bool TcpSendAll(SOCKET sock, uint8_t const* src, size_t n) {
    size_t sent = 0;
    while (sent < n) {
        int r = send(sock, reinterpret_cast<char const*>(src + sent), static_cast<int>(n - sent), 0);
        if (r <= 0) return false;
        sent += static_cast<size_t>(r);
    }
    return true;
}

HANDLE CreatePipeInstanceWithSd(std::wstring const& pipeName, PSECURITY_DESCRIPTOR sd, bool firstInstance) {
    DWORD openMode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if (firstInstance) {
        openMode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    DWORD pipeMode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
    SECURITY_ATTRIBUTES sa{};
    SECURITY_ATTRIBUTES* saPtr = nullptr;
    if (sd) {
        sa.nLength = sizeof(sa);
        sa.lpSecurityDescriptor = sd;
        sa.bInheritHandle = FALSE;
        saPtr = &sa;
    }
    return CreateNamedPipeW(
        pipeName.c_str(),
        openMode,
        pipeMode,
        PIPE_UNLIMITED_INSTANCES,
        kPipeBufferSize,
        kPipeBufferSize,
        0,
        saPtr);
}

// ============================================================================
// Resident WinUI 3 Overlay Host Application
// ============================================================================
struct HalfcutUiHostApp : ApplicationT<HalfcutUiHostApp, IXamlMetadataProvider> {
    XamlTypeInfo::XamlControlsXamlMetaDataProvider m_provider;
    DispatcherQueue m_dispatcher{ nullptr };
    std::atomic<bool> m_shuttingDown{ false };

    // IPC Server (Per-User Named Pipe default, explicit TCP fallback) & Connected TSF Clients
    HANDLE m_shutdownEvent{ nullptr };
    SOCKET m_listenSock{ INVALID_SOCKET };
    std::mutex m_clientsMutex;
    std::unordered_map<uint64_t, std::shared_ptr<ClientConn>> m_clients;
    std::atomic<uint64_t> m_nextClientId{ 1 };

    // Cached 32-byte auth token (reloaded on CMD_AUTH if not yet loaded)
    std::mutex m_tokenMutex;
    bool m_hasToken{ false };
    std::array<uint8_t, kAuthTokenLen> m_authToken{};

    // 1. Candidate & 6-Pill Forced-Mode Overlay Window
    Window m_candWin{ nullptr };
    HWND m_candHwnd{ nullptr };
    AppWindow m_candAppWin{ nullptr };
    FrameworkElement m_candRoot{ nullptr };
    Border m_candPredBadge{ nullptr };
    StackPanel m_candBodyPanel{ nullptr };
    std::array<ToggleButton, 6> m_modePills{ nullptr, nullptr, nullptr, nullptr, nullptr, nullptr };
    std::array<Grid, 9> m_candRowWraps{ nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr };
    std::array<Border, 9> m_candSelBgs{ nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr };
    std::array<Border, 9> m_candAccents{ nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr };
    std::array<Button, 9> m_candRows{ nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr };
    std::array<TextBlock, 9> m_candDigits{ nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr };
    std::array<TextBlock, 9> m_candTexts{ nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr };
    std::array<TextBlock, 9> m_candAnns{ nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr };
    TextBlock m_candCounter{ nullptr };
    StackPanel m_candPageNavPanel{ nullptr };
    Button m_candPrevPageBtn{ nullptr };
    Button m_candNextPageBtn{ nullptr };
    uint64_t m_candOwnerClientId{ 0 };
    uint8_t m_candActiveMode{ 0 };
    RECT m_lastCandVisibleRect{};
    bool m_candVisible{ false };
    std::atomic<uint64_t> m_candSeq{ 0 };
    std::atomic<ULONGLONG> m_lastWheelTick{ 0 };
    std::atomic<int> m_lastWheelDir{ 0 };

    // 2. Ctrl x 2 Inline Correction & Immediate Learning Overlay Window
    Window m_teachWin{ nullptr };
    HWND m_teachHwnd{ nullptr };
    AppWindow m_teachAppWin{ nullptr };
    FrameworkElement m_teachRoot{ nullptr };
    TextBlock m_teachContextText{ nullptr };
    TextBox m_teachInputBox{ nullptr };
    std::array<ToggleButton, 5> m_quickPills{ nullptr, nullptr, nullptr, nullptr, nullptr };
    Button m_teachCancelBtn{ nullptr };
    Button m_teachSubmitBtn{ nullptr };
    uint64_t m_teachOwnerClientId{ 0 };
    HWND m_teachTargetFgHwnd{ nullptr };
    HWND m_teachTargetFocusHwnd{ nullptr };
    std::string m_teachRawKeys;
    std::optional<TeachQuickMode> m_activeQuickMode;
    uint8_t m_fullAsciiCycle{ 0 };
    uint8_t m_halfAsciiCycle{ 0 };
    bool m_teachVisible{ false };
    bool m_teachHasActivated{ false };
    bool m_teachClosing{ false };
    bool m_suppressUiEvents{ false };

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
    static T FindIn(FrameworkElement const& root, wchar_t const* name) {
        auto obj = root.FindName(name);
        if (!obj) {
            std::fprintf(stderr, "Missing XAML element: %ls\n", name);
            std::abort();
        }
        return obj.as<T>();
    }

    TokenLoadStatus RefreshAuthTokenIfNeeded(std::array<uint8_t, kAuthTokenLen>& outToken, bool forceReload) {
        std::lock_guard<std::mutex> lock(m_tokenMutex);
        if (m_hasToken && !forceReload) {
            outToken = m_authToken;
            return TokenLoadStatus::Loaded;
        }
        std::array<uint8_t, kAuthTokenLen> loaded{};
        TokenLoadStatus status = LoadAuthToken(loaded);
        if (status == TokenLoadStatus::Loaded) {
            m_authToken = loaded;
            m_hasToken = true;
            outToken = loaded;
        } else if (status == TokenLoadStatus::NotFound) {
            m_hasToken = false;
            m_authToken.fill(0);
        }
        return status;
    }

    void SendEventToClient(uint64_t clientId, std::vector<uint8_t> const& payload) {
        if (clientId == 0 || payload.empty()) return;
        std::shared_ptr<ClientConn> conn;
        {
            std::lock_guard<std::mutex> lock(m_clientsMutex);
            auto it = m_clients.find(clientId);
            if (it == m_clients.end()) return;
            conn = it->second;
        }
        if (!conn || conn->closed.load()) return;

        uint8_t hdr[8] = { 'H', 'C', 'U', '1', 0, 0, 0, 0 };
        uint32_t len = static_cast<uint32_t>(payload.size());
        std::memcpy(hdr + 4, &len, 4);

        std::lock_guard<std::mutex> wlock(conn->writeMutex);
        if (conn->closed.load()) return;

        if (conn->kind == TransportKind::NamedPipe) {
            if (conn->pipe == INVALID_HANDLE_VALUE) return;
            if (PipeWriteAll(conn->pipe, hdr, 8, m_shutdownEvent)) {
                PipeWriteAll(conn->pipe, payload.data(), payload.size(), m_shutdownEvent);
            }
        } else {
            if (conn->sock == INVALID_SOCKET) return;
            if (TcpSendAll(conn->sock, hdr, 8)) {
                TcpSendAll(conn->sock, payload.data(), payload.size());
            }
        }
    }

    void HandleWheelDelta(short delta) {
        if (!m_candVisible || m_suppressUiEvents || delta == 0) return;
        int dir = delta > 0 ? 1 : -1;
        ULONGLONG now = GetTickCount64();
        ULONGLONG prevTick = m_lastWheelTick.load();
        int prevDir = m_lastWheelDir.load();
        // Suppress duplicate delivery if both XAML PointerWheelChanged and WM_MOUSEWHEEL fire for the same notch.
        if (prevDir == dir && (now - prevTick) < 12) {
            return;
        }
        m_lastWheelTick.store(now);
        m_lastWheelDir.store(dir);
        uint8_t code = (dir > 0) ? kActionPageUp : kActionPageDown;
        SendEventToClient(m_candOwnerClientId, { EVT_CANDIDATE_KEY, code });
    }

    // ------------------------------------------------------------------------
    // Candidate & 6-Pill Forced-Mode Overlay Logic
    // ------------------------------------------------------------------------
    void SyncModePillsChecked(uint8_t activeMode) {
        m_suppressUiEvents = true;
        for (size_t i = 0; i < m_modePills.size(); ++i) {
            m_modePills[i].IsChecked(i == static_cast<size_t>(activeMode));
        }
        m_suppressUiEvents = false;
    }

    bool ApplyCandidateReqToUi(CandShowReq const& req) {
        m_candActiveMode = std::min<uint8_t>(req.activeMode, 5);
        SyncModePillsChecked(m_candActiveMode);

        bool compact = req.compactModeOnly || req.items.empty();
        if (compact) {
            m_candPredBadge.Visibility(Visibility::Collapsed);
            m_candBodyPanel.Visibility(Visibility::Collapsed);
            m_candPageNavPanel.Visibility(Visibility::Collapsed);
            m_candRoot.Width(316.0);
        } else {
            m_candRoot.Width(std::numeric_limits<double>::quiet_NaN());
            m_candPredBadge.Visibility(req.isPrediction ? Visibility::Visible : Visibility::Collapsed);
            m_candBodyPanel.Visibility(Visibility::Visible);

            size_t visCount = std::min<size_t>(req.items.size(), 9);
            uint32_t pageSize = req.pageSize > 0 ? static_cast<uint32_t>(req.pageSize) : 9u;
            uint32_t total = std::max<uint32_t>({
                req.totalItems,
                req.pageStart + static_cast<uint32_t>(visCount),
                1u
            });
            // Preserve global 0-based selected index (no 1..9 clamp!).
            uint32_t globalSel = std::min<uint32_t>(req.selectedIdx, total - 1);
            bool hasLocalSel = (globalSel >= req.pageStart) &&
                               ((globalSel - req.pageStart) < static_cast<uint32_t>(visCount));
            size_t localSel = hasLocalSel ? static_cast<size_t>(globalSel - req.pageStart) : 0;

            for (size_t i = 0; i < 9; ++i) {
                if (i < visCount) {
                    m_candRowWraps[i].Visibility(Visibility::Visible);
                    m_candDigits[i].Text(std::to_wstring(i + 1));
                    m_candTexts[i].Text(Utf8ToWide(req.items[i]));

                    bool hasAnn = (i < req.annotations.size()) && !req.annotations[i].empty();
                    if (hasAnn) {
                        m_candAnns[i].Text(Utf8ToWide(req.annotations[i]));
                        m_candAnns[i].Visibility(Visibility::Visible);
                    } else {
                        m_candAnns[i].Text(L"");
                        m_candAnns[i].Visibility(Visibility::Collapsed);
                    }

                    bool isSel = hasLocalSel && (i == localSel);
                    m_candSelBgs[i].Opacity(isSel ? 1.0 : 0.0);
                    m_candAccents[i].Opacity(isSel ? 1.0 : 0.0);
                    m_candTexts[i].FontWeight(Windows::UI::Text::FontWeight{ static_cast<uint16_t>(isSel ? 600 : 400) });
                } else {
                    m_candRowWraps[i].Visibility(Visibility::Collapsed);
                    m_candAnns[i].Text(L"");
                    m_candAnns[i].Visibility(Visibility::Collapsed);
                }
            }

            uint32_t curDisplay = globalSel + 1;
            uint32_t totalPages = (total + pageSize - 1) / pageSize;
            uint32_t curPage = std::clamp<uint32_t>((req.pageStart / pageSize) + 1, 1u, std::max<uint32_t>(totalPages, 1u));

            if (totalPages > 1) {
                m_candCounter.Text(
                    std::to_wstring(curDisplay) + L" / " + std::to_wstring(total) +
                    L"  (" + std::to_wstring(curPage) + L"/" + std::to_wstring(totalPages) + L"頁)");
                m_candPageNavPanel.Visibility(Visibility::Visible);
                m_candPrevPageBtn.IsEnabled(curPage > 1);
                m_candNextPageBtn.IsEnabled(curPage < totalPages);
            } else {
                m_candCounter.Text(std::to_wstring(curDisplay) + L" / " + std::to_wstring(total));
                m_candPageNavPanel.Visibility(Visibility::Collapsed);
            }
        }
        return compact;
    }

    void ShowCandidateOverlay(uint64_t clientId, CandShowReq const& req) {
        if (!m_candAppWin || !m_candHwnd || m_shuttingDown.load()) return;
        m_candOwnerClientId = clientId;
        bool compact = ApplyCandidateReqToUi(req);

        auto mon = QueryMonitorMetricsForRect(req.caret);
        m_candRoot.Measure(Windows::Foundation::Size{ compact ? 316.0f : 560.0f, 1200.0f });
        auto desired = m_candRoot.DesiredSize();
        float dipW = compact ? 316.0f : std::clamp<float>(desired.Width, 316.0f, 560.0f);
        float dipH = std::max<float>(desired.Height, compact ? 36.0f : 96.0f);
        int gap = ScaleDip(4, mon.dpi);

        m_lastCandVisibleRect = ResizeAndMoveVisibleCard(
            m_candHwnd, m_candAppWin, req.caret.left, req.caret.bottom + gap,
            dipW, dipH, mon.dpi, mon.workArea, req.caret, true,
            !compact && req.verticalWriting, gap, true);
        m_candVisible = true;
    }

    void HideCandidateOverlay(uint64_t clientId) {
        if (!m_candAppWin || !m_candVisible) return;
        if (clientId != 0 && m_candOwnerClientId != 0 && m_candOwnerClientId != clientId) return;
        m_candVisible = false;
        m_candAppWin.Hide();
    }

    // ------------------------------------------------------------------------
    // Ctrl x 2 Inline Correction & Immediate Learning Overlay Logic
    // ------------------------------------------------------------------------
    void SyncQuickPillsChecked() {
        m_suppressUiEvents = true;
        for (size_t i = 0; i < m_quickPills.size(); ++i) {
            bool active = m_activeQuickMode.has_value() &&
                          static_cast<size_t>(*m_activeQuickMode) == i;
            m_quickPills[i].IsChecked(active);
        }
        m_suppressUiEvents = false;
    }

    void ApplyTeachQuickMode(TeachQuickMode mode) {
        if (m_teachRawKeys.empty() || !m_teachInputBox) return;
        std::wstring converted;
        switch (mode) {
            case TeachQuickMode::Hiragana:
                converted = TranslitHiragana(m_teachRawKeys);
                break;
            case TeachQuickMode::Katakana:
                converted = TranslitKatakana(m_teachRawKeys);
                break;
            case TeachQuickMode::HalfKatakana:
                converted = TranslitHalfKatakana(m_teachRawKeys);
                break;
            case TeachQuickMode::FullAscii: {
                uint8_t step = (m_activeQuickMode == TeachQuickMode::FullAscii)
                    ? static_cast<uint8_t>(m_fullAsciiCycle + 1)
                    : 0;
                m_fullAsciiCycle = step;
                converted = TranslitFullAscii(m_teachRawKeys, step);
                break;
            }
            case TeachQuickMode::HalfAscii: {
                uint8_t step = (m_activeQuickMode == TeachQuickMode::HalfAscii)
                    ? static_cast<uint8_t>(m_halfAsciiCycle + 1)
                    : 0;
                m_halfAsciiCycle = step;
                converted = TranslitHalfAscii(m_teachRawKeys, step);
                break;
            }
        }
        m_activeQuickMode = mode;
        m_suppressUiEvents = true;
        m_teachInputBox.Text(converted);
        m_suppressUiEvents = false;
        SyncQuickPillsChecked();
        m_teachInputBox.Focus(FocusState::Programmatic);
        m_teachInputBox.SelectAll();
    }

    void RestoreTargetForegroundBeforeTeachClose() {
        AllowSetForegroundWindow(ASFW_ANY);
        if (m_teachTargetFgHwnd && IsWindow(m_teachTargetFgHwnd)) {
            SetForegroundWindow(m_teachTargetFgHwnd);
        }
    }

    void SubmitOrCancelFromTeachBox() {
        if (!m_teachVisible || m_teachClosing) return;
        m_teachClosing = true;
        m_teachVisible = false;
        if (m_candVisible && m_candOwnerClientId != m_teachOwnerClientId) {
            m_candVisible = false;
            m_candAppWin.Hide();
        }

        std::wstring textW = m_teachInputBox.Text().c_str();
        // Strip CR/LF/NUL
        textW.erase(
            std::remove_if(textW.begin(), textW.end(), [](wchar_t c) {
                return c == L'\r' || c == L'\n' || c == L'\0';
            }),
            textW.end());

        m_teachAppWin.Hide();
        RestoreTargetForegroundBeforeTeachClose();

        uint64_t owner = m_teachOwnerClientId;
        if (textW.empty()) {
            SendEventToClient(owner, { EVT_TEACH_CANCEL });
        } else {
            std::string utf8 = WideToUtf8(textW);
            std::vector<uint8_t> pkt = { EVT_TEACH_SUBMIT };
            PutStr(pkt, utf8);
            SendEventToClient(owner, pkt);
        }
    }

    void CancelTeachWindow() {
        if (!m_teachVisible || m_teachClosing) return;
        m_teachClosing = true;
        m_teachVisible = false;
        if (m_candVisible && m_candOwnerClientId != m_teachOwnerClientId) {
            m_candVisible = false;
            m_candAppWin.Hide();
        }
        m_teachAppWin.Hide();
        RestoreTargetForegroundBeforeTeachClose();
        SendEventToClient(m_teachOwnerClientId, { EVT_TEACH_CANCEL });
    }

    void DismissTeachWindowOnFocusLoss() {
        if (!m_teachVisible || m_teachClosing) return;
        m_teachClosing = true;
        m_teachVisible = false;
        m_teachAppWin.Hide();
        SendEventToClient(m_teachOwnerClientId, { EVT_TEACH_DISMISS });
    }

    void ShowTeachOverlay(uint64_t clientId, TeachShowReq const& req) {
        if (!m_teachAppWin || !m_teachHwnd || m_shuttingDown.load()) return;

        // Hide any candidate popup belonging to the target application while TeachWindow is open.
        if (m_candVisible && m_candOwnerClientId == clientId) {
            m_candVisible = false;
            m_candAppWin.Hide();
        }

        m_teachClosing = true;
        m_teachOwnerClientId = clientId;
        m_teachTargetFgHwnd = reinterpret_cast<HWND>(static_cast<uintptr_t>(req.targetFgHwnd));
        m_teachTargetFocusHwnd = reinterpret_cast<HWND>(static_cast<uintptr_t>(req.targetFocusHwnd));
        m_teachRawKeys = req.rawKeys;
        m_fullAsciiCycle = 0;
        m_halfAsciiCycle = 0;

        std::wstring initW = Utf8ToWide(req.initialSurface);
        m_activeQuickMode = DetectMatchingQuickMode(m_teachRawKeys, initW);

        m_suppressUiEvents = true;
        m_teachContextText.Text(Utf8ToWide(req.contextText));
        m_teachInputBox.Text(initW);
        m_suppressUiEvents = false;
        SyncQuickPillsChecked();

        auto mon = QueryMonitorMetricsForRect(req.caret);
        UINT winDpi = GetDpiForWindow(m_teachHwnd);
        if (winDpi < 72 || winDpi != mon.dpi) winDpi = mon.dpi;

        m_teachRoot.Measure(Windows::Foundation::Size{ 416.0f, 600.0f });
        auto desired = m_teachRoot.DesiredSize();
        float dipW = 416.0f;
        float dipH = std::max<float>(desired.Height, 152.0f);

        int clientW = static_cast<int>(std::ceil(dipW * static_cast<float>(winDpi) / 96.0f));
        int clientH = static_cast<int>(std::ceil(dipH * static_cast<float>(winDpi) / 96.0f));
        int cardW = clientW + 2;
        int cardH = clientH + 2;
        int sideGap = ScaleDip(10, winDpi);
        int vertGap = ScaleDip(6, winDpi);

        int anchorLeft  = req.hasCandAnchor ? req.candRect.left  : req.caret.left;
        int anchorRight = req.hasCandAnchor ? req.candRect.right : req.caret.right;
        int anchorTop   = req.hasCandAnchor ? req.candRect.top   : (req.caret.top - ScaleDip(4, winDpi));

        int visX = anchorRight + sideGap;
        int visY = anchorTop;
        bool placedToSide = true;

        if (visX + cardW > mon.workArea.right) {
            int leftX = anchorLeft - cardW - sideGap;
            if (leftX >= mon.workArea.left) {
                visX = leftX;
            } else {
                placedToSide = false;
                visX = std::max<int>(mon.workArea.left, mon.workArea.right - cardW);
                visY = req.caret.bottom + vertGap;
            }
        }
        if (visY + cardH > mon.workArea.bottom) {
            int aboveY = req.caret.top - cardH - vertGap;
            if (!placedToSide && aboveY >= mon.workArea.top) {
                visY = aboveY;
            } else {
                visY = std::max<int>(mon.workArea.top, mon.workArea.bottom - cardH);
            }
        }
        if (visX < mon.workArea.left) visX = mon.workArea.left;
        if (visY < mon.workArea.top)  visY = mon.workArea.top;

        ResizeAndMoveVisibleCard(
            m_teachHwnd, m_teachAppWin, visX, visY, dipW, dipH,
            mon.dpi, mon.workArea, req.caret, false, false, 0, false);

        m_teachVisible = true;
        m_teachHasActivated = false;
        m_teachClosing = false;

        m_teachAppWin.Show(true);
        m_teachWin.Activate();
        SetWindowPos(m_teachHwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
        SetForegroundWindow(m_teachHwnd);

        m_teachInputBox.Focus(FocusState::Programmatic);
        m_teachInputBox.SelectAll();
    }

    void HideTeachOverlay(uint64_t clientId) {
        if (!m_teachAppWin || !m_teachVisible) return;
        if (clientId != 0 && m_teachOwnerClientId != 0 && m_teachOwnerClientId != clientId) return;
        m_teachClosing = true;
        m_teachVisible = false;
        m_teachAppWin.Hide();
    }

    // ------------------------------------------------------------------------
    // Window Initialization & Event Wiring
    // ------------------------------------------------------------------------
    void InitCandidateWindow() {
        m_candWin = Window();
        m_candWin.Title(L"Halfcut Candidates");
        m_candWin.SystemBackdrop(DesktopAcrylicBackdrop());

        m_candRoot = XamlReader::Load(LoadEmbeddedXamlResource(101)).as<FrameworkElement>();
        m_candWin.Content(m_candRoot);

        m_candPredBadge    = FindIn<Border>(m_candRoot, L"CandPredBadge");
        m_candBodyPanel    = FindIn<StackPanel>(m_candRoot, L"CandBodyPanel");
        m_candCounter      = FindIn<TextBlock>(m_candRoot, L"CandCounterText");
        m_candPageNavPanel = FindIn<StackPanel>(m_candRoot, L"CandPageNavPanel");
        m_candPrevPageBtn  = FindIn<Button>(m_candRoot, L"CandPrevPageBtn");
        m_candNextPageBtn  = FindIn<Button>(m_candRoot, L"CandNextPageBtn");

        m_candPrevPageBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            if (m_suppressUiEvents) return;
            SendEventToClient(m_candOwnerClientId, { EVT_CANDIDATE_KEY, kActionPageUp });
        });
        m_candNextPageBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            if (m_suppressUiEvents) return;
            SendEventToClient(m_candOwnerClientId, { EVT_CANDIDATE_KEY, kActionPageDown });
        });

        m_candRoot.PointerWheelChanged([this](IInspectable const&, PointerRoutedEventArgs const& args) {
            if (!m_candVisible || m_suppressUiEvents) return;
            auto props = args.GetCurrentPoint(m_candRoot).Properties();
            int32_t delta = props.MouseWheelDelta();
            if (delta != 0) {
                args.Handled(true);
                HandleWheelDelta(static_cast<short>(std::clamp<int32_t>(delta, -32768, 32767)));
            }
        });

        for (size_t i = 0; i < 6; ++i) {
            wchar_t name[24]{};
            std::swprintf(name, std::size(name), L"ModePill%zu", i);
            m_modePills[i] = FindIn<ToggleButton>(m_candRoot, name);
            uint8_t actionCode = static_cast<uint8_t>(1 + i);
            m_modePills[i].Click([this, i, actionCode](IInspectable const&, RoutedEventArgs const&) {
                if (m_suppressUiEvents) return;
                SyncModePillsChecked(m_candActiveMode);
                SendEventToClient(m_candOwnerClientId, { EVT_CANDIDATE_KEY, actionCode });
            });
        }

        for (size_t i = 0; i < 9; ++i) {
            wchar_t wName[24]{}, bgName[24]{}, acName[24]{}, rName[24]{}, dName[24]{}, tName[24]{}, aName[24]{};
            std::swprintf(wName,  std::size(wName),  L"CandRowWrap%zu", i);
            std::swprintf(bgName, std::size(bgName), L"CandSelBg%zu", i);
            std::swprintf(acName, std::size(acName), L"CandAccent%zu", i);
            std::swprintf(rName,  std::size(rName),  L"CandRow%zu", i);
            std::swprintf(dName,  std::size(dName),  L"CandDigit%zu", i);
            std::swprintf(tName,  std::size(tName),  L"CandText%zu", i);
            std::swprintf(aName,  std::size(aName),  L"CandAnn%zu", i);

            m_candRowWraps[i] = FindIn<Grid>(m_candRoot, wName);
            m_candSelBgs[i]   = FindIn<Border>(m_candRoot, bgName);
            m_candAccents[i]  = FindIn<Border>(m_candRoot, acName);
            m_candRows[i]     = FindIn<Button>(m_candRoot, rName);
            m_candDigits[i]   = FindIn<TextBlock>(m_candRoot, dName);
            m_candTexts[i]    = FindIn<TextBlock>(m_candRoot, tName);
            m_candAnns[i]     = FindIn<TextBlock>(m_candRoot, aName);

            uint8_t actionCode = static_cast<uint8_t>(100 + i);
            m_candRows[i].Click([this, actionCode](IInspectable const&, RoutedEventArgs const&) {
                if (m_suppressUiEvents) return;
                SendEventToClient(m_candOwnerClientId, { EVT_CANDIDATE_KEY, actionCode });
            });
        }

        if (auto native = m_candWin.as<::IWindowNative>()) {
            native->get_WindowHandle(&m_candHwnd);
        }
        if (m_candHwnd) {
            auto winId = Microsoft::UI::GetWindowIdFromWindow(m_candHwnd);
            m_candAppWin = AppWindow::GetFromWindowId(winId);
            ConfigureBorderlessPopupChrome(m_candHwnd, m_candAppWin, true);
            AllowUiMessagesForUipi(m_candHwnd);
            g_origCandWndProc = reinterpret_cast<WNDPROC>(
                SetWindowLongPtrW(m_candHwnd, GWLP_WNDPROC, reinterpret_cast<LONG_PTR>(&NonActivatingCandWndProc)));

            m_candAppWin.Closing([this](AppWindow const&, AppWindowClosingEventArgs const& args) {
                if (!m_shuttingDown.load()) {
                    args.Cancel(true);
                    HideCandidateOverlay(0);
                }
            });

            // Pre-warm XAML visual tree & DesktopAcrylicBackdrop offscreen without stealing focus!
            m_candAppWin.Move({ -32000, -32000 });
            m_candAppWin.Show(false);
            SetWindowPos(m_candHwnd, nullptr, -32000, -32000, 338, 53, SWP_NOZORDER | SWP_NOACTIVATE);
            m_candRoot.UpdateLayout();
            m_candAppWin.Hide();
        }
    }

    void InitTeachWindow() {
        m_teachWin = Window();
        m_teachWin.Title(L"Halfcut Inline Correction");
        m_teachWin.SystemBackdrop(DesktopAcrylicBackdrop());

        m_teachRoot = XamlReader::Load(LoadEmbeddedXamlResource(102)).as<FrameworkElement>();
        m_teachWin.Content(m_teachRoot);

        m_teachContextText = FindIn<TextBlock>(m_teachRoot, L"TeachContextText");
        m_teachInputBox    = FindIn<TextBox>(m_teachRoot, L"TeachInputBox");
        m_teachCancelBtn   = FindIn<Button>(m_teachRoot, L"TeachCancelBtn");
        m_teachSubmitBtn   = FindIn<Button>(m_teachRoot, L"TeachSubmitBtn");

        for (size_t i = 0; i < 5; ++i) {
            wchar_t name[24]{};
            std::swprintf(name, std::size(name), L"QuickPill%zu", i);
            m_quickPills[i] = FindIn<ToggleButton>(m_teachRoot, name);
            TeachQuickMode qm = static_cast<TeachQuickMode>(i);
            m_quickPills[i].Click([this, qm](IInspectable const&, RoutedEventArgs const&) {
                if (m_suppressUiEvents) return;
                ApplyTeachQuickMode(qm);
            });
        }

        m_teachInputBox.TextChanged([this](IInspectable const&, TextChangedEventArgs const&) {
            if (m_suppressUiEvents) return;
            std::wstring curW = m_teachInputBox.Text().c_str();
            auto matched = DetectMatchingQuickMode(m_teachRawKeys, curW);
            if (matched != m_activeQuickMode) {
                m_activeQuickMode = matched;
                SyncQuickPillsChecked();
            }
        });

        m_teachInputBox.PreviewKeyDown([this](IInspectable const&, KeyRoutedEventArgs const& args) {
            int vk = static_cast<int>(args.Key());
            bool ctrl  = (GetKeyState(VK_CONTROL) & 0x8000) != 0;
            bool shift = (GetKeyState(VK_SHIFT)   & 0x8000) != 0;
            bool alt   = (GetKeyState(VK_MENU)    & 0x8000) != 0;
            if (alt) return;

            if (vk == VK_RETURN) {
                args.Handled(true);
                SubmitOrCancelFromTeachBox();
                return;
            }
            if (vk == VK_ESCAPE) {
                args.Handled(true);
                CancelTeachWindow();
                return;
            }

            std::optional<TeachQuickMode> qm;
            if (!ctrl) {
                switch (vk) {
                    case VK_F6:  qm = TeachQuickMode::Hiragana;     break;
                    case VK_F7:  qm = TeachQuickMode::Katakana;     break;
                    case VK_F8:  qm = TeachQuickMode::HalfKatakana; break;
                    case VK_F9:  qm = TeachQuickMode::FullAscii;    break;
                    case VK_F10: qm = TeachQuickMode::HalfAscii;    break;
                    default: break;
                }
            } else if (!shift) {
                if (vk == 'J' || vk == 'U') qm = TeachQuickMode::Hiragana;
                else if (vk == 'K' || vk == 'I') qm = TeachQuickMode::Katakana;
                else if (vk == 'O') qm = TeachQuickMode::HalfKatakana;
                else if (vk == 'L' || vk == 'P') qm = TeachQuickMode::FullAscii;
                else if (vk == 'T' || vk == VK_OEM_1 || vk == VK_OEM_PLUS) qm = TeachQuickMode::HalfAscii;
            }

            if (qm.has_value()) {
                args.Handled(true);
                ApplyTeachQuickMode(*qm);
                if (shift && !ctrl) {
                    SubmitOrCancelFromTeachBox();
                }
            }
        });

        m_teachCancelBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            CancelTeachWindow();
        });
        m_teachSubmitBtn.Click([this](IInspectable const&, RoutedEventArgs const&) {
            SubmitOrCancelFromTeachBox();
        });

        m_teachWin.Activated([this](IInspectable const&, WindowActivatedEventArgs const& args) {
            if (!m_teachVisible || m_teachClosing) return;
            if (args.WindowActivationState() == WindowActivationState::Deactivated) {
                if (!m_teachHasActivated) return;
                DWORD fgPid = 0;
                if (HWND fg = GetForegroundWindow()) {
                    GetWindowThreadProcessId(fg, &fgPid);
                }
                if (fgPid == GetCurrentProcessId()) return;
                DismissTeachWindowOnFocusLoss();
            } else {
                m_teachHasActivated = true;
            }
        });

        if (auto native = m_teachWin.as<::IWindowNative>()) {
            native->get_WindowHandle(&m_teachHwnd);
        }
        if (m_teachHwnd) {
            auto winId = Microsoft::UI::GetWindowIdFromWindow(m_teachHwnd);
            m_teachAppWin = AppWindow::GetFromWindowId(winId);
            ConfigureBorderlessPopupChrome(m_teachHwnd, m_teachAppWin, false);
            AllowUiMessagesForUipi(m_teachHwnd);
            g_origTeachWndProc = reinterpret_cast<WNDPROC>(
                SetWindowLongPtrW(m_teachHwnd, GWLP_WNDPROC, reinterpret_cast<LONG_PTR>(&TeachPopupWndProc)));

            m_teachAppWin.Closing([this](AppWindow const&, AppWindowClosingEventArgs const& args) {
                if (!m_shuttingDown.load()) {
                    args.Cancel(true);
                    CancelTeachWindow();
                }
            });

            // Pre-warm XAML visual tree offscreen without stealing focus!
            m_teachAppWin.Move({ -32000, -32000 });
            m_teachAppWin.ResizeClient({ 416, 168 });
            m_teachAppWin.Show(false);
            m_teachRoot.UpdateLayout();
            m_teachAppWin.Hide();
        }
    }

    // ------------------------------------------------------------------------
    // Per-User Named Pipe (AppContainer ACL) + Explicit TCP Fallback IPC Server
    // ------------------------------------------------------------------------
    bool AuthorizeClientCommand(std::shared_ptr<ClientConn> const& conn, uint8_t cmd) {
        if (cmd == CMD_PING || cmd == CMD_AUTH) {
            return true;
        }
        if (conn->authenticated.load()) {
            return true;
        }
        if (conn->authFailed.load()) {
            return false;
        }

        // TCP fallback ALWAYS requires explicit CMD_AUTH authentication.
        if (conn->kind == TransportKind::Tcp) {
            return false;
        }

        // Named Pipe path: ACL already restricts access to owning user + AppContainer.
        std::array<uint8_t, kAuthTokenLen> tok{};
        TokenLoadStatus tokenStatus = RefreshAuthTokenIfNeeded(tok, false);
        if (tokenStatus == TokenLoadStatus::NotFound) {
            return true;
        }
        if (tokenStatus != TokenLoadStatus::Loaded) {
            return false;
        }

        // ipc.token exists: allow AppContainer peers for overlay UI commands (they cannot read %LOCALAPPDATA%\halfcut\ipc.token),
        // while rejecting unauthenticated non-AppContainer peers and unauthenticated shutdown requests.
        if (cmd == CMD_SHUTDOWN_HOST) {
            return false;
        }
        if (!conn->appContainerChecked) {
            conn->appContainerChecked = true;
            conn->isAppContainer = QueryNamedPipeClientIsAppContainer(conn->pipe);
        }
        return conn->isAppContainer;
    }

    void HandleClientConnection(uint64_t clientId, std::shared_ptr<ClientConn> conn) {
        auto recvAll = [this, &conn](uint8_t* ptr, size_t n) -> bool {
            if (conn->kind == TransportKind::NamedPipe) {
                return PipeReadAll(conn->pipe, ptr, n, m_shutdownEvent);
            }
            return TcpRecvAll(conn->sock, ptr, n);
        };

        while (!m_shuttingDown.load() && !conn->closed.load()) {
            uint8_t hdr[8]{};
            if (!recvAll(hdr, 8)) break;
            if (std::memcmp(hdr, "HCU1", 4) != 0) break;

            uint32_t len = 0;
            std::memcpy(&len, hdr + 4, 4);
            if (len == 0 || len > kMaxFrameLen) break;

            std::vector<uint8_t> payload(len);
            if (!recvAll(payload.data(), len)) break;

            BinReader r{ payload, 0 };
            uint8_t cmd = 0;
            if (!r.GetU8(cmd)) break;

            if (cmd == CMD_AUTH) {
                if (payload.size() != 1 + kAuthTokenLen) {
                    conn->authFailed.store(true);
                    conn->authenticated.store(false);
                    SendEventToClient(clientId, { EVT_AUTH_FAIL });
                    break;
                }
                std::array<uint8_t, kAuthTokenLen> expected{};
                // Reload from disk if not cached yet (e.g. daemon created ipc.token after UI host launch).
                TokenLoadStatus st = RefreshAuthTokenIfNeeded(expected, false);
                if (st == TokenLoadStatus::NotFound) {
                    st = RefreshAuthTokenIfNeeded(expected, true);
                }
                if (st != TokenLoadStatus::Loaded ||
                    !ConstantTimeEqual32(expected.data(), payload.data() + 1)) {
                    conn->authFailed.store(true);
                    conn->authenticated.store(false);
                    SendEventToClient(clientId, { EVT_AUTH_FAIL });
                    break;
                }
                conn->authenticated.store(true);
                conn->authFailed.store(false);
                SendEventToClient(clientId, { EVT_AUTH_OK });
                continue;
            }

            if (cmd == CMD_PING) {
                SendEventToClient(clientId, { EVT_PONG });
                continue;
            }

            if (!AuthorizeClientCommand(conn, cmd)) {
                SendEventToClient(clientId, { EVT_AUTH_FAIL });
                continue;
            }

            if (cmd == CMD_SHUTDOWN_HOST) {
                RequestGracefulShutdown();
                break;
            } else if (cmd == CMD_SHOW_CANDIDATES) {
                CandShowReq req;
                if (!DecodeShowCandidatesPayload(r, req)) {
                    break;
                }

                uint64_t seq = ++m_candSeq;
                if (m_dispatcher) {
                    m_dispatcher.TryEnqueue([this, clientId, seq, req = std::move(req)]() {
                        if (seq == m_candSeq.load()) {
                            ShowCandidateOverlay(clientId, req);
                        }
                    });
                }
            } else if (cmd == CMD_HIDE_CANDIDATES) {
                uint64_t seq = ++m_candSeq;
                if (m_dispatcher) {
                    m_dispatcher.TryEnqueue([this, clientId, seq]() {
                        if (seq == m_candSeq.load()) {
                            HideCandidateOverlay(clientId);
                        }
                    });
                }
            } else if (cmd == CMD_SHOW_TEACH) {
                TeachShowReq req;
                int32_t cl = 0, ct = 0, cr = 0, cb = 0;
                uint8_t hasAnchor = 0;
                int32_t ax = 0, ay = 0, aw = 0, ah = 0;
                if (!r.GetU64(req.targetFgHwnd) || !r.GetU64(req.targetFocusHwnd) ||
                    !r.GetI32(cl) || !r.GetI32(ct) || !r.GetI32(cr) || !r.GetI32(cb) ||
                    !r.GetU8(hasAnchor) ||
                    !r.GetI32(ax) || !r.GetI32(ay) || !r.GetI32(aw) || !r.GetI32(ah) ||
                    !r.GetStr(req.rawKeys) || !r.GetStr(req.initialSurface) || !r.GetStr(req.contextText)) {
                    break;
                }
                req.caret = RECT{ cl, ct, cr, cb };
                req.hasCandAnchor = (hasAnchor != 0 && aw > 0 && ah > 0);
                req.candRect = RECT{ ax, ay, ax + aw, ay + ah };

                if (m_dispatcher) {
                    m_dispatcher.TryEnqueue([this, clientId, req = std::move(req)]() {
                        ShowTeachOverlay(clientId, req);
                    });
                }
            } else if (cmd == CMD_HIDE_TEACH) {
                if (m_dispatcher) {
                    m_dispatcher.TryEnqueue([this, clientId]() {
                        HideTeachOverlay(clientId);
                    });
                }
            }
        }

        {
            std::lock_guard<std::mutex> lock(m_clientsMutex);
            m_clients.erase(clientId);
        }
        conn->closed.store(true);
        {
            std::lock_guard<std::mutex> wlock(conn->writeMutex);
            if (conn->kind == TransportKind::NamedPipe) {
                if (conn->pipe != INVALID_HANDLE_VALUE) {
                    CancelIoEx(conn->pipe, nullptr);
                    DisconnectNamedPipe(conn->pipe);
                    CloseHandle(conn->pipe);
                    conn->pipe = INVALID_HANDLE_VALUE;
                }
            } else {
                if (conn->sock != INVALID_SOCKET) {
                    shutdown(conn->sock, SD_BOTH);
                    closesocket(conn->sock);
                    conn->sock = INVALID_SOCKET;
                }
            }
        }

        if (!m_shuttingDown.load() && m_dispatcher) {
            m_dispatcher.TryEnqueue([this, clientId]() {
                HideCandidateOverlay(clientId);
                HideTeachOverlay(clientId);
            });
        }
    }

    void StartNamedPipeServer(std::wstring pipeName) {
        PSECURITY_DESCRIPTOR rawSd = nullptr;
        if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(
                kPipeSddl, SDDL_REVISION_1, &rawSd, nullptr)) {
            rawSd = nullptr;
        }
        std::unique_ptr<void, LocalFreeDeleter> sdGuard(rawSd);

        HANDLE firstPipe = CreatePipeInstanceWithSd(pipeName, sdGuard.get(), true);
        if (firstPipe == INVALID_HANDLE_VALUE) {
            // Retry without FIRST_PIPE_INSTANCE only if needed isn't safe for hijacking prevention; fail closed.
            return;
        }

        std::thread([this, pipeName = std::move(pipeName), sd = std::move(sdGuard), pendingPipe = firstPipe]() mutable {
            while (!m_shuttingDown.load()) {
                if (pendingPipe == INVALID_HANDLE_VALUE) {
                    pendingPipe = CreatePipeInstanceWithSd(pipeName, sd.get(), false);
                    if (pendingPipe == INVALID_HANDLE_VALUE) {
                        if (m_shuttingDown.load()) break;
                        Sleep(50);
                        continue;
                    }
                }

                HANDLE ev = CreateEventW(nullptr, TRUE, FALSE, nullptr);
                if (!ev) break;
                UniqueHandle evGuard(ev);

                OVERLAPPED ov{};
                ov.hEvent = ev;
                BOOL ok = ConnectNamedPipe(pendingPipe, &ov);
                bool connected = false;
                if (ok) {
                    connected = true;
                } else {
                    DWORD err = GetLastError();
                    if (err == ERROR_PIPE_CONNECTED) {
                        connected = true;
                    } else if (err == ERROR_IO_PENDING) {
                        HANDLE waitHandles[2] = { ev, m_shutdownEvent };
                        DWORD count = m_shutdownEvent ? 2 : 1;
                        DWORD w = WaitForMultipleObjects(count, waitHandles, FALSE, INFINITE);
                        if (w == WAIT_OBJECT_0) {
                            DWORD dummy = 0;
                            if (GetOverlappedResult(pendingPipe, &ov, &dummy, FALSE)) {
                                connected = true;
                            } else if (GetLastError() == ERROR_PIPE_CONNECTED) {
                                connected = true;
                            }
                        } else {
                            CancelIoEx(pendingPipe, &ov);
                            DWORD dummy = 0;
                            GetOverlappedResult(pendingPipe, &ov, &dummy, TRUE);
                            break;
                        }
                    }
                }

                if (!connected) {
                    CloseHandle(pendingPipe);
                    pendingPipe = INVALID_HANDLE_VALUE;
                    continue;
                }

                HANDLE clientPipe = pendingPipe;
                pendingPipe = CreatePipeInstanceWithSd(pipeName, sd.get(), false);

                auto conn = std::make_shared<ClientConn>();
                conn->kind = TransportKind::NamedPipe;
                conn->pipe = clientPipe;

                uint64_t cid = m_nextClientId.fetch_add(1);
                {
                    std::lock_guard<std::mutex> lock(m_clientsMutex);
                    m_clients[cid] = conn;
                }
                std::thread([this, cid, conn]() {
                    HandleClientConnection(cid, conn);
                }).detach();
            }

            if (pendingPipe != INVALID_HANDLE_VALUE) {
                CloseHandle(pendingPipe);
            }
        }).detach();
    }

    void StartTcpFallbackServer(std::string const& hostPort) {
        std::string host;
        std::string portStr;
        if (!hostPort.empty() && hostPort.front() == '[') {
            auto rb = hostPort.find(']');
            if (rb == std::string::npos || rb + 2 >= hostPort.size() || hostPort[rb + 1] != ':') {
                return;
            }
            host = hostPort.substr(1, rb - 1);
            portStr = hostPort.substr(rb + 2);
        } else {
            auto colon = hostPort.rfind(':');
            if (colon == std::string::npos || colon + 1 >= hostPort.size()) {
                return;
            }
            host = hostPort.substr(0, colon);
            portStr = hostPort.substr(colon + 1);
        }
        if (host.empty()) host = "127.0.0.1";

        addrinfo hints{};
        hints.ai_family = AF_UNSPEC;
        hints.ai_socktype = SOCK_STREAM;
        hints.ai_protocol = IPPROTO_TCP;
        addrinfo* res = nullptr;
        if (getaddrinfo(host.c_str(), portStr.c_str(), &hints, &res) != 0 || !res) {
            return;
        }

        SOCKET ls = INVALID_SOCKET;
        for (addrinfo* p = res; p != nullptr; p = p->ai_next) {
            SOCKET s = socket(p->ai_family, p->ai_socktype, p->ai_protocol);
            if (s == INVALID_SOCKET) continue;
            if (bind(s, p->ai_addr, static_cast<int>(p->ai_addrlen)) == 0 && listen(s, SOMAXCONN) == 0) {
                ls = s;
                break;
            }
            closesocket(s);
        }
        freeaddrinfo(res);
        if (ls == INVALID_SOCKET) return;
        m_listenSock = ls;

        std::thread([this, ls]() {
            while (!m_shuttingDown.load()) {
                SOCKET client = accept(ls, nullptr, nullptr);
                if (client == INVALID_SOCKET) {
                    if (m_shuttingDown.load()) break;
                    continue;
                }
                BOOL nodelay = TRUE;
                setsockopt(client, IPPROTO_TCP, TCP_NODELAY, reinterpret_cast<char const*>(&nodelay), sizeof(nodelay));

                auto conn = std::make_shared<ClientConn>();
                conn->kind = TransportKind::Tcp;
                conn->sock = client;

                uint64_t cid = m_nextClientId.fetch_add(1);
                {
                    std::lock_guard<std::mutex> lock(m_clientsMutex);
                    m_clients[cid] = conn;
                }
                std::thread([this, cid, conn]() {
                    HandleClientConnection(cid, conn);
                }).detach();
            }
        }).detach();
    }

    void StartIpcServer() {
        std::array<uint8_t, kAuthTokenLen> tok{};
        RefreshAuthTokenIfNeeded(tok, true);

        if (g_endpoint.kind == TransportKind::Tcp) {
            StartTcpFallbackServer(g_endpoint.tcpAddr);
        } else {
            StartNamedPipeServer(g_endpoint.pipeName);
        }
    }

    void RequestGracefulShutdown() {
        bool expected = false;
        if (!m_shuttingDown.compare_exchange_strong(expected, true)) return;

        if (m_shutdownEvent) {
            SetEvent(m_shutdownEvent);
        }
        if (m_listenSock != INVALID_SOCKET) {
            closesocket(m_listenSock);
            m_listenSock = INVALID_SOCKET;
        }
        {
            std::lock_guard<std::mutex> lock(m_clientsMutex);
            for (auto& kv : m_clients) {
                if (kv.second) {
                    kv.second->closed.store(true);
                    if (kv.second->kind == TransportKind::Tcp && kv.second->sock != INVALID_SOCKET) {
                        shutdown(kv.second->sock, SD_BOTH);
                    }
                }
            }
        }
        if (m_dispatcher) {
            m_dispatcher.TryEnqueue([this]() {
                if (m_candWin)  m_candWin.Close();
                if (m_teachWin) m_teachWin.Close();
            });
        }
    }

    static bool RunProtocolSelfTest() {
        // 1. FNV-1a & default pipe name check
        if (Fnv1a64("") != 0xcbf29ce484222325ULL) return false;
        if (Fnv1a64("alice") == Fnv1a64("bob")) return false;
        std::wstring pipeName = DefaultUiHostPipeName();
        constexpr std::wstring_view kPrefix = L"\\\\.\\pipe\\halfcut-ui-";
        if (pipeName.size() != kPrefix.size() + 16 || pipeName.substr(0, kPrefix.size()) != kPrefix) {
            return false;
        }
        for (wchar_t ch : pipeName.substr(kPrefix.size())) {
            bool hexOk = (ch >= L'0' && ch <= L'9') || (ch >= L'a' && ch <= L'f');
            if (!hexOk) return false;
        }

        // 2. Constant-time 32-byte compare check
        std::array<uint8_t, kAuthTokenLen> tokA{};
        tokA.fill(0xA5);
        std::array<uint8_t, kAuthTokenLen> tokB = tokA;
        if (!ConstantTimeEqual32(tokA.data(), tokB.data())) return false;
        tokB[31] ^= 0x01;
        if (ConstantTimeEqual32(tokA.data(), tokB.data())) return false;

        // 3. HCU1 v1 decode backward-compat check
        {
            std::vector<uint8_t> buf;
            auto putI32 = [&buf](int32_t v) { uint8_t t[4]; std::memcpy(t, &v, 4); buf.insert(buf.end(), t, t + 4); };
            putI32(10); putI32(20); putI32(12); putI32(44);
            buf.push_back(1); // activeMode
            buf.push_back(0); // compact
            PutU32(buf, 2);   // selectedIdx
            PutU32(buf, 3);   // totalItems
            PutU32(buf, 3);   // count
            PutStr(buf, "一"); PutStr(buf, "二"); PutStr(buf, "三");

            BinReader r{ buf, 0 };
            CandShowReq req;
            if (!DecodeShowCandidatesPayload(r, req)) return false;
            if (req.isPrediction || req.verticalWriting || req.pageStart != 0 || req.pageSize != 9 || !req.annotations.empty()) {
                return false;
            }
            if (req.selectedIdx != 2 || req.totalItems != 3 || req.items.size() != 3) return false;
        }

        // 4. HCU1 v2 decode check (prediction + vertical writing + paging + annotations)
        {
            std::vector<uint8_t> buf;
            auto putI32 = [&buf](int32_t v) { uint8_t t[4]; std::memcpy(t, &v, 4); buf.insert(buf.end(), t, t + 4); };
            putI32(300); putI32(300); putI32(302); putI32(324);
            buf.push_back(0); // activeMode
            buf.push_back(0); // compact
            PutU32(buf, 13);  // global selectedIdx (14th item)
            PutU32(buf, 52);  // totalItems
            PutU32(buf, 2);   // count
            PutStr(buf, "意義"); PutStr(buf, "異議");
            buf.push_back(2); // ext_version = 2
            buf.push_back(kCandFlagPrediction | kCandFlagVerticalWriting);
            PutU32(buf, 9);   // page_start
            buf.push_back(9); // page_size
            PutU32(buf, 2);   // ann_count
            PutStr(buf, "価値・意味"); PutStr(buf, "反対意見");

            BinReader r{ buf, 0 };
            CandShowReq req;
            if (!DecodeShowCandidatesPayload(r, req)) return false;
            if (!req.isPrediction || !req.verticalWriting || req.pageStart != 9 || req.pageSize != 9) return false;
            if (req.selectedIdx != 13 || req.totalItems != 52) return false;
            if (req.annotations.size() != 2 || req.annotations[0] != "価値・意味" || req.annotations[1] != "反対意見") {
                return false;
            }
        }

        // 5. Endpoint resolution check (default Named Pipe vs explicit TCP fallback)
        EndpointSpec defSpec = ResolveEndpointSpec(L"");
        if (defSpec.kind != TransportKind::NamedPipe || defSpec.pipeName != pipeName) return false;
        EndpointSpec tcpSpec = ResolveEndpointSpec(L"127.0.0.1:41920");
        if (tcpSpec.kind != TransportKind::Tcp || tcpSpec.tcpAddr != "127.0.0.1:41920") return false;
        EndpointSpec pipeSpec = ResolveEndpointSpec(L"pipe://\\\\.\\pipe\\halfcut-ui-test");
        if (pipeSpec.kind != TransportKind::NamedPipe || pipeSpec.pipeName != L"\\\\.\\pipe\\halfcut-ui-test") return false;

        return true;
    }

    void OnLaunched(LaunchActivatedEventArgs const&) {
        g_app = this;
        m_shutdownEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        Resources().MergedDictionaries().Append(XamlControlsResources());
        m_dispatcher = DispatcherQueue::GetForCurrentThread();

        InitCandidateWindow();
        InitTeachWindow();

        if (g_smokeTest) {
            if (!RunProtocolSelfTest()) {
                std::abort();
            }

            // Exercise live v2 layout measurement (paging + annotations + prediction badge) & transliteration parity!
            CandShowReq dummyCand;
            dummyCand.caret = RECT{ 300, 300, 302, 324 };
            dummyCand.activeMode = 1;
            dummyCand.selectedIdx = 13;
            dummyCand.totalItems = 52;
            dummyCand.isPrediction = true;
            dummyCand.verticalWriting = false;
            dummyCand.pageStart = 9;
            dummyCand.pageSize = 9;
            dummyCand.items = { "意義", "異議", "日本語" };
            dummyCand.annotations = { "価値・意味", "反対意見", "" };
            ApplyCandidateReqToUi(dummyCand);
            m_candRoot.Measure(Windows::Foundation::Size{ 560.0f, 1200.0f });
            m_teachRoot.Measure(Windows::Foundation::Size{ 416.0f, 600.0f });

            std::wstring expectedCounter = L"14 / 52  (2/6頁)";
            if (std::wstring(m_candCounter.Text().c_str()) != expectedCounter ||
                m_candPredBadge.Visibility() != Visibility::Visible ||
                m_candPageNavPanel.Visibility() != Visibility::Visible ||
                m_candAnns[0].Visibility() != Visibility::Visible ||
                m_candAnns[2].Visibility() != Visibility::Collapsed) {
                std::abort();
            }

            // Verify vertical writing placement stays left of caret (or flips right when near left edge).
            RECT work{ 0, 0, 1920, 1080 };
            RECT caret{ 800, 200, 802, 224 };
            RECT placed = ResizeAndMoveVisibleCard(
                m_candHwnd, m_candAppWin, caret.left, caret.bottom + 4,
                340.0f, 160.0f, 96, work, caret, true, true, 4, false);
            if (placed.right > caret.left) {
                std::abort();
            }

            RECT wr{}, cr{};
            POINT pt{ 0, 0 };
            if (m_candHwnd) {
                GetWindowRect(m_candHwnd, &wr);
                GetClientRect(m_candHwnd, &cr);
                ClientToScreen(m_candHwnd, &pt);
            }

            if (TranslitHiragana("NIHON") != L"にほん" ||
                TranslitKatakana("garoa") != L"ガロア" ||
                TranslitHalfKatakana("garoa") != L"ｶﾞﾛｱ") {
                std::abort();
            }

            char msg[256]{};
            int n = std::snprintf(
                msg,
                sizeof(msg),
                "HALFCUT_WINUI3_UI_HOST_VERIFIED client=%ldx%ld win=%ldx%ld inset=%ld,%ld\n",
                cr.right,
                cr.bottom,
                wr.right - wr.left,
                wr.bottom - wr.top,
                pt.x - wr.left,
                pt.y - wr.top);
            HANDLE hOut = GetStdHandle(STD_OUTPUT_HANDLE);
            if (hOut && hOut != INVALID_HANDLE_VALUE && n > 0) {
                DWORD written = 0;
                WriteFile(hOut, msg, static_cast<DWORD>(n), &written, nullptr);
            }
            RequestGracefulShutdown();
            return;
        }

        StartIpcServer();
    }
};

void NotifyCandidateWheelDelta(short delta) {
    if (g_app) {
        g_app->HandleWheelDelta(delta);
    }
}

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
    g_explicitEndpointEnv = TrimWide(GetEnvVarWide(L"HALFCUT_UI_ENDPOINT"));
    g_hasExplicitEndpoint = !g_explicitEndpointEnv.empty();

    int argc = 0;
    if (LPWSTR* argv = CommandLineToArgvW(GetCommandLineW(), &argc)) {
        for (int i = 1; i < argc; ++i) {
            std::wstring arg = argv[i];
            if (arg == L"--smoke-test") {
                g_smokeTest = true;
            }
        }
        LocalFree(argv);
    }

    g_endpoint = ResolveEndpointSpec(g_explicitEndpointEnv);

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
        std::wstring mutexName = kSingleInstanceMutex;
        if (g_hasExplicitEndpoint) {
            wchar_t hex[17]{};
            std::swprintf(hex, std::size(hex), L"%016llx", static_cast<unsigned long long>(Fnv1a64(WideToUtf8(g_explicitEndpointEnv))));
            mutexName += L"_";
            mutexName += hex;
        }
        hMutex = CreateMutexW(nullptr, TRUE, mutexName.c_str());
        if (hMutex && GetLastError() == ERROR_ALREADY_EXISTS) {
            CloseHandle(hMutex);
            return 0;
        }
    }

    SetCurrentProcessExplicitAppUserModelID(L"Halfcut.JapaneseIME.UiHost");

    WSADATA wsa{};
    if (g_endpoint.kind == TransportKind::Tcp) {
        WSAStartup(MAKEWORD(2, 2), &wsa);
    }
    init_apartment(apartment_type::single_threaded);

    HRESULT hr = BootstrapWindowsAppRuntime();
    if (FAILED(hr)) {
        if (g_smokeTest) {
            char buf[96]{};
            std::snprintf(buf, sizeof(buf), "MddBootstrapInitialize2 failed: 0x%08X\n", static_cast<unsigned>(hr));
            writeSmokeErr(buf);
        }
        if (g_endpoint.kind == TransportKind::Tcp) WSACleanup();
        if (hMutex) CloseHandle(hMutex);
        return 1;
    }

    int exitCode = 0;
    try {
        Application::Start([](auto&&) { make<HalfcutUiHostApp>(); });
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

    g_app = nullptr;
    MddBootstrapShutdown();
    if (g_endpoint.kind == TransportKind::Tcp) {
        WSACleanup();
    }
    if (hMutex) {
        ReleaseMutex(hMutex);
        CloseHandle(hMutex);
    }
    return exitCode;
}
