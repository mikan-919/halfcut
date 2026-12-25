#include "halfcut.h"

#include <algorithm>
#include <cctype>
#include <cerrno>
#include <cstdlib>
#include <cstring>
#include <fcntl.h>
#include <signal.h>
#include <sstream>
#include <sys/wait.h>
#include <unistd.h>
#include <utility>
#include <variant>

#include <fcitx-utils/key.h>
#include <fcitx-utils/keysym.h>
#include <fcitx-utils/log.h>
#include <fcitx-utils/utf8.h>
#include <fcitx/addonmanager.h>
#include <fcitx/candidatelist.h>
#include <fcitx/event.h>
#include <fcitx/inputcontext.h>
#include <fcitx/inputcontextmanager.h>
#include <fcitx/inputpanel.h>
#include <fcitx/surroundingtext.h>
#include <fcitx/text.h>

#ifndef HALFCUT_LINUX_IME_BIN
#define HALFCUT_LINUX_IME_BIN "halfcut-linux-ime"
#endif

namespace halfcut {

namespace {

constexpr uint32_t kShiftMask = 1u << 0;
constexpr uint32_t kLockMask = 1u << 1;
constexpr uint32_t kControlMask = 1u << 2;
constexpr uint32_t kMod1Mask = 1u << 3;
constexpr uint32_t kSuperMask = 1u << 26;
constexpr uint32_t kMetaMask = 1u << 28;
constexpr int kPageSize = 9;
constexpr size_t kMaxJsonDepth = 64;
constexpr size_t kMaxLineBytes = 1024 * 1024;

uint32_t toBridgeModifiers(fcitx::KeyStates states) {
    uint32_t mask = 0;
    if (states.test(fcitx::KeyState::Shift)) {
        mask |= kShiftMask;
    }
    if (states.test(fcitx::KeyState::CapsLock)) {
        mask |= kLockMask;
    }
    if (states.test(fcitx::KeyState::Ctrl)) {
        mask |= kControlMask;
    }
    if (states.test(fcitx::KeyState::Alt)) {
        mask |= kMod1Mask;
    }
    if (states.test(fcitx::KeyState::Super)) {
        mask |= kSuperMask;
    }
    if (states.test(fcitx::KeyState::Meta)) {
        mask |= kMetaMask;
    }
    return mask;
}

std::string jsonEscape(const std::string &input) {
    std::string out;
    out.reserve(input.size() + 8);
    for (unsigned char c : input) {
        switch (c) {
        case '"':
            out += "\\\"";
            break;
        case '\\':
            out += "\\\\";
            break;
        case '\b':
            out += "\\b";
            break;
        case '\f':
            out += "\\f";
            break;
        case '\n':
            out += "\\n";
            break;
        case '\r':
            out += "\\r";
            break;
        case '\t':
            out += "\\t";
            break;
        default:
            if (c < 0x20) {
                static constexpr char kHex[] = "0123456789abcdef";
                out += "\\u00";
                out.push_back(kHex[(c >> 4) & 0xf]);
                out.push_back(kHex[c & 0xf]);
            } else {
                out.push_back(static_cast<char>(c));
            }
            break;
        }
    }
    return out;
}

void appendUtf8(std::string &out, uint32_t cp) {
    if (cp <= 0x7fu) {
        out.push_back(static_cast<char>(cp));
    } else if (cp <= 0x7ffu) {
        out.push_back(static_cast<char>(0xc0u | (cp >> 6)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3fu)));
    } else if (cp <= 0xffffu) {
        out.push_back(static_cast<char>(0xe0u | (cp >> 12)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 6) & 0x3fu)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3fu)));
    } else if (cp <= 0x10ffffu) {
        out.push_back(static_cast<char>(0xf0u | (cp >> 18)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 12) & 0x3fu)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 6) & 0x3fu)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3fu)));
    }
}

struct JsonValue {
    using Array = std::vector<JsonValue>;
    using Object = std::vector<std::pair<std::string, JsonValue>>;
    std::variant<std::nullptr_t, bool, int64_t, std::string, Array, Object> data = nullptr;

    const Object *asObject() const { return std::get_if<Object>(&data); }
    const Array *asArray() const { return std::get_if<Array>(&data); }
    const std::string *asString() const { return std::get_if<std::string>(&data); }
    const bool *asBool() const { return std::get_if<bool>(&data); }
    const int64_t *asInt() const { return std::get_if<int64_t>(&data); }
};

class JsonParser {
public:
    explicit JsonParser(const std::string &src) : src_(src) {}

    bool parse(JsonValue &out) {
        if (!parseValue(out, 0)) {
            return false;
        }
        skipWs();
        return pos_ == src_.size();
    }

private:
    void skipWs() {
        while (pos_ < src_.size()) {
            char c = src_[pos_];
            if (c == ' ' || c == '\t' || c == '\r' || c == '\n') {
                ++pos_;
            } else {
                break;
            }
        }
    }

    bool parseValue(JsonValue &out, size_t depth) {
        if (depth > kMaxJsonDepth) {
            return false;
        }
        skipWs();
        if (pos_ >= src_.size()) {
            return false;
        }
        char c = src_[pos_];
        if (c == '{') {
            return parseObject(out, depth + 1);
        }
        if (c == '[') {
            return parseArray(out, depth + 1);
        }
        if (c == '"') {
            std::string s;
            if (!parseString(s)) {
                return false;
            }
            out.data = std::move(s);
            return true;
        }
        if (c == 't' && src_.compare(pos_, 4, "true") == 0) {
            pos_ += 4;
            out.data = true;
            return true;
        }
        if (c == 'f' && src_.compare(pos_, 5, "false") == 0) {
            pos_ += 5;
            out.data = false;
            return true;
        }
        if (c == 'n' && src_.compare(pos_, 4, "null") == 0) {
            pos_ += 4;
            out.data = nullptr;
            return true;
        }
        if (c == '-' || (c >= '0' && c <= '9')) {
            return parseNumber(out);
        }
        return false;
    }

    bool parseObject(JsonValue &out, size_t depth) {
        ++pos_; // '{'
        JsonValue::Object obj;
        skipWs();
        if (pos_ < src_.size() && src_[pos_] == '}') {
            ++pos_;
            out.data = std::move(obj);
            return true;
        }
        while (pos_ < src_.size()) {
            skipWs();
            std::string key;
            if (!parseString(key)) {
                return false;
            }
            skipWs();
            if (pos_ >= src_.size() || src_[pos_] != ':') {
                return false;
            }
            ++pos_;
            JsonValue val;
            if (!parseValue(val, depth)) {
                return false;
            }
            obj.emplace_back(std::move(key), std::move(val));
            skipWs();
            if (pos_ >= src_.size()) {
                return false;
            }
            if (src_[pos_] == ',') {
                ++pos_;
            } else if (src_[pos_] == '}') {
                ++pos_;
                out.data = std::move(obj);
                return true;
            } else {
                return false;
            }
        }
        return false;
    }

    bool parseArray(JsonValue &out, size_t depth) {
        ++pos_; // '['
        JsonValue::Array arr;
        skipWs();
        if (pos_ < src_.size() && src_[pos_] == ']') {
            ++pos_;
            out.data = std::move(arr);
            return true;
        }
        while (pos_ < src_.size()) {
            JsonValue val;
            if (!parseValue(val, depth)) {
                return false;
            }
            arr.push_back(std::move(val));
            skipWs();
            if (pos_ >= src_.size()) {
                return false;
            }
            if (src_[pos_] == ',') {
                ++pos_;
            } else if (src_[pos_] == ']') {
                ++pos_;
                out.data = std::move(arr);
                return true;
            } else {
                return false;
            }
        }
        return false;
    }

    bool parseHex4(uint32_t &out) {
        if (pos_ + 4 > src_.size()) {
            return false;
        }
        uint32_t val = 0;
        for (int i = 0; i < 4; ++i) {
            unsigned char ch = static_cast<unsigned char>(src_[pos_ + i]);
            uint32_t digit = 0;
            if (ch >= '0' && ch <= '9') {
                digit = ch - '0';
            } else if (ch >= 'a' && ch <= 'f') {
                digit = 10 + (ch - 'a');
            } else if (ch >= 'A' && ch <= 'F') {
                digit = 10 + (ch - 'A');
            } else {
                return false;
            }
            val = (val << 4) | digit;
        }
        pos_ += 4;
        out = val;
        return true;
    }

    bool parseString(std::string &out) {
        if (pos_ >= src_.size() || src_[pos_] != '"') {
            return false;
        }
        ++pos_;
        out.clear();
        while (pos_ < src_.size()) {
            unsigned char c = static_cast<unsigned char>(src_[pos_++]);
            if (c == '"') {
                return true;
            }
            if (c == '\\') {
                if (pos_ >= src_.size()) {
                    return false;
                }
                char esc = src_[pos_++];
                switch (esc) {
                case '"':
                    out.push_back('"');
                    break;
                case '\\':
                    out.push_back('\\');
                    break;
                case '/':
                    out.push_back('/');
                    break;
                case 'b':
                    out.push_back('\b');
                    break;
                case 'f':
                    out.push_back('\f');
                    break;
                case 'n':
                    out.push_back('\n');
                    break;
                case 'r':
                    out.push_back('\r');
                    break;
                case 't':
                    out.push_back('\t');
                    break;
                case 'u': {
                    uint32_t unit = 0;
                    if (!parseHex4(unit)) {
                        return false;
                    }
                    if (unit >= 0xd800u && unit <= 0xdbffu) {
                        if (pos_ + 2 > src_.size() || src_[pos_] != '\\' ||
                            src_[pos_ + 1] != 'u') {
                            return false;
                        }
                        pos_ += 2;
                        uint32_t low = 0;
                        if (!parseHex4(low) || low < 0xdc00u || low > 0xdfffu) {
                            return false;
                        }
                        uint32_t cp =
                            0x10000u + ((unit - 0xd800u) << 10) + (low - 0xdc00u);
                        appendUtf8(out, cp);
                    } else if (unit >= 0xdc00u && unit <= 0xdfffu) {
                        return false;
                    } else {
                        appendUtf8(out, unit);
                    }
                    break;
                }
                default:
                    return false;
                }
            } else if (c < 0x20) {
                return false;
            } else {
                out.push_back(static_cast<char>(c));
            }
        }
        return false;
    }

    bool parseNumber(JsonValue &out) {
        size_t start = pos_;
        if (src_[pos_] == '-') {
            ++pos_;
        }
        if (pos_ >= src_.size()) {
            return false;
        }
        if (src_[pos_] == '0') {
            ++pos_;
        } else if (src_[pos_] >= '1' && src_[pos_] <= '9') {
            while (pos_ < src_.size() && src_[pos_] >= '0' && src_[pos_] <= '9') {
                ++pos_;
            }
        } else {
            return false;
        }
        bool is_float = false;
        if (pos_ < src_.size() && src_[pos_] == '.') {
            is_float = true;
            ++pos_;
            if (pos_ >= src_.size() || src_[pos_] < '0' || src_[pos_] > '9') {
                return false;
            }
            while (pos_ < src_.size() && src_[pos_] >= '0' && src_[pos_] <= '9') {
                ++pos_;
            }
        }
        if (pos_ < src_.size() && (src_[pos_] == 'e' || src_[pos_] == 'E')) {
            is_float = true;
            ++pos_;
            if (pos_ < src_.size() && (src_[pos_] == '+' || src_[pos_] == '-')) {
                ++pos_;
            }
            if (pos_ >= src_.size() || src_[pos_] < '0' || src_[pos_] > '9') {
                return false;
            }
            while (pos_ < src_.size() && src_[pos_] >= '0' && src_[pos_] <= '9') {
                ++pos_;
            }
        }
        if (is_float) {
            out.data = int64_t{0};
            return true;
        }
        std::string token = src_.substr(start, pos_ - start);
        char *end = nullptr;
        errno = 0;
        long long v = std::strtoll(token.c_str(), &end, 10);
        if (errno != 0 || end != token.c_str() + token.size()) {
            return false;
        }
        out.data = static_cast<int64_t>(v);
        return true;
    }

    const std::string &src_;
    size_t pos_ = 0;
};

const JsonValue *findField(const JsonValue::Object &obj, const char *key) {
    for (auto it = obj.rbegin(); it != obj.rend(); ++it) {
        if (it->first == key) {
            return &it->second;
        }
    }
    return nullptr;
}

bool parseBridgeResponse(const std::string &line, BridgeResponse &out) {
    out = BridgeResponse{};
    JsonValue root;
    JsonParser parser(line);
    if (!parser.parse(root)) {
        return false;
    }
    const auto *obj = root.asObject();
    if (!obj) {
        return false;
    }

    if (const auto *v = findField(*obj, "ok"); v && v->asBool()) {
        out.ok = *v->asBool();
    }
    if (const auto *v = findField(*obj, "error"); v && v->asString()) {
        out.error = *v->asString();
    }
    if (!out.ok) {
        return true;
    }
    if (const auto *v = findField(*obj, "action"); v && v->asString()) {
        out.action = *v->asString();
    }
    if (const auto *v = findField(*obj, "active"); v && v->asBool()) {
        out.active = *v->asBool();
    }
    if (const auto *v = findField(*obj, "consumed"); v && v->asBool()) {
        out.consumed = *v->asBool();
    }
    if (const auto *v = findField(*obj, "composing"); v && v->asBool()) {
        out.composing = *v->asBool();
    }
    if (const auto *v = findField(*obj, "selecting"); v && v->asBool()) {
        out.selecting = *v->asBool();
    }
    if (const auto *v = findField(*obj, "is_prediction"); v && v->asBool()) {
        out.is_prediction = *v->asBool();
    }
    if (const auto *v = findField(*obj, "preedit"); v && v->asString()) {
        out.preedit = *v->asString();
    }
    if (const auto *v = findField(*obj, "raw_preedit"); v && v->asString()) {
        out.raw_preedit = *v->asString();
    }
    if (const auto *v = findField(*obj, "committed"); v && v->asString()) {
        out.has_committed = true;
        out.committed = *v->asString();
    }
    if (const auto *v = findField(*obj, "caret_pos"); v && v->asInt() && *v->asInt() >= 0) {
        out.caret_pos = static_cast<uint32_t>(*v->asInt());
    }
    if (const auto *v = findField(*obj, "focused_segment"); v && v->asInt() && *v->asInt() >= 0) {
        out.focused_segment = static_cast<uint16_t>(*v->asInt());
    }
    if (const auto *v = findField(*obj, "selected_idx"); v && v->asInt() && *v->asInt() >= 0) {
        out.selected_idx = static_cast<uint16_t>(*v->asInt());
    }
    if (const auto *v = findField(*obj, "segments"); v && v->asArray()) {
        for (const auto &item : *v->asArray()) {
            const auto *seg_obj = item.asObject();
            if (!seg_obj) {
                continue;
            }
            PreeditSegment seg;
            if (const auto *d = findField(*seg_obj, "display"); d && d->asString()) {
                seg.display = *d->asString();
            }
            if (const auto *r = findField(*seg_obj, "reading"); r && r->asString()) {
                seg.reading = *r->asString();
            }
            out.segments.push_back(std::move(seg));
        }
    }
    if (const auto *v = findField(*obj, "candidates"); v && v->asArray()) {
        for (const auto &item : *v->asArray()) {
            if (item.asString()) {
                out.candidates.push_back(*item.asString());
            }
        }
    }
    if (const auto *v = findField(*obj, "candidate_annotations"); v && v->asArray()) {
        for (const auto &item : *v->asArray()) {
            if (item.asString()) {
                out.candidate_annotations.push_back(*item.asString());
            } else {
                out.candidate_annotations.emplace_back();
            }
        }
    }
    return true;
}

int charIndexToByteOffset(const std::string &utf8, uint32_t char_index) {
    size_t byte_pos = 0;
    uint32_t count = 0;
    while (byte_pos < utf8.size() && count < char_index) {
        unsigned char c = static_cast<unsigned char>(utf8[byte_pos]);
        if ((c & 0x80u) == 0) {
            byte_pos += 1;
        } else if ((c & 0xe0u) == 0xc0u) {
            byte_pos += 2;
        } else if ((c & 0xf0u) == 0xe0u) {
            byte_pos += 3;
        } else if ((c & 0xf8u) == 0xf0u) {
            byte_pos += 4;
        } else {
            byte_pos += 1;
        }
        ++count;
    }
    return static_cast<int>(std::min(byte_pos, utf8.size()));
}

class HalfcutCandidateWord final : public fcitx::CandidateWord {
public:
    HalfcutCandidateWord(HalfcutEngine *engine, int global_index,
                         const std::string &surface, const std::string &annotation)
        : engine_(engine), global_index_(global_index) {
        setText(fcitx::Text(surface));
        if (!annotation.empty()) {
            setComment(fcitx::Text(annotation));
        }
    }

    void select(fcitx::InputContext *ic) const override {
        engine_->selectCandidate(ic, global_index_);
    }

private:
    HalfcutEngine *engine_;
    int global_index_;
};

void setCloexec(int fd) {
    int flags = fcntl(fd, F_GETFD);
    if (flags >= 0) {
        fcntl(fd, F_SETFD, flags | FD_CLOEXEC);
    }
}

} // namespace

HalfcutBridgeProcess::HalfcutBridgeProcess() = default;

HalfcutBridgeProcess::~HalfcutBridgeProcess() {
    stop();
}

std::string HalfcutBridgeProcess::resolveBinary() const {
    if (const char *env_bin = std::getenv("HALFCUT_LINUX_IME_BIN");
        env_bin && env_bin[0] != '\0') {
        return env_bin;
    }
    return HALFCUT_LINUX_IME_BIN;
}

bool HalfcutBridgeProcess::ensureStartedLocked() {
    if (pid_ > 0) {
        int status = 0;
        pid_t res = waitpid(pid_, &status, WNOHANG);
        if (res == 0) {
            return true;
        }
        stopLocked();
    }
    return startLocked();
}

bool HalfcutBridgeProcess::startLocked() {
    int in_pipe[2] = {-1, -1};
    int out_pipe[2] = {-1, -1};

    if (pipe(in_pipe) != 0) {
        return false;
    }
    if (pipe(out_pipe) != 0) {
        close(in_pipe[0]);
        close(in_pipe[1]);
        return false;
    }

    const std::string bin = resolveBinary();
    const char *env_endpoint = std::getenv("HALFCUT_ENDPOINT");
    std::string endpoint =
        (env_endpoint && env_endpoint[0] != '\0') ? env_endpoint : "";

    pid_t pid = fork();
    if (pid < 0) {
        close(in_pipe[0]);
        close(in_pipe[1]);
        close(out_pipe[0]);
        close(out_pipe[1]);
        return false;
    }

    if (pid == 0) {
        dup2(in_pipe[0], STDIN_FILENO);
        dup2(out_pipe[1], STDOUT_FILENO);
        close(in_pipe[0]);
        close(in_pipe[1]);
        close(out_pipe[0]);
        close(out_pipe[1]);

        if (!endpoint.empty()) {
            execlp(bin.c_str(), bin.c_str(), "--fcitx5-stdio",
                   "--endpoint", endpoint.c_str(), nullptr);
        } else {
            execlp(bin.c_str(), bin.c_str(), "--fcitx5-stdio", nullptr);
        }
        _exit(127);
    }

    close(in_pipe[0]);
    close(out_pipe[1]);
    setCloexec(in_pipe[1]);
    setCloexec(out_pipe[0]);

    pid_ = pid;
    to_child_fd_ = in_pipe[1];
    from_child_fd_ = out_pipe[0];
    read_buffer_.clear();
    return true;
}

void HalfcutBridgeProcess::stop() {
    std::lock_guard<std::mutex> lock(mutex_);
    stopLocked();
}

void HalfcutBridgeProcess::stopLocked() {
    if (to_child_fd_ >= 0) {
        close(to_child_fd_);
        to_child_fd_ = -1;
    }
    if (from_child_fd_ >= 0) {
        close(from_child_fd_);
        from_child_fd_ = -1;
    }
    if (pid_ > 0) {
        int status = 0;
        if (waitpid(pid_, &status, WNOHANG) == 0) {
            kill(pid_, SIGTERM);
            waitpid(pid_, &status, 0);
        }
        pid_ = -1;
    }
    read_buffer_.clear();
}

bool HalfcutBridgeProcess::writeAllLocked(const std::string &data) {
    size_t written = 0;
    while (written < data.size()) {
        ssize_t rc = write(to_child_fd_, data.data() + written, data.size() - written);
        if (rc < 0) {
            if (errno == EINTR) {
                continue;
            }
            return false;
        }
        if (rc == 0) {
            return false;
        }
        written += static_cast<size_t>(rc);
    }
    return true;
}

bool HalfcutBridgeProcess::readLineLocked(std::string &line) {
    line.clear();
    char buf[4096];
    for (;;) {
        size_t nl = read_buffer_.find('\n');
        if (nl != std::string::npos) {
            line = read_buffer_.substr(0, nl);
            read_buffer_.erase(0, nl + 1);
            return true;
        }
        if (read_buffer_.size() > kMaxLineBytes) {
            return false;
        }
        ssize_t rc = read(from_child_fd_, buf, sizeof(buf));
        if (rc < 0) {
            if (errno == EINTR) {
                continue;
            }
            return false;
        }
        if (rc == 0) {
            return false;
        }
        read_buffer_.append(buf, static_cast<size_t>(rc));
    }
}

bool HalfcutBridgeProcess::request(const std::string &json_line, BridgeResponse &out) {
    std::lock_guard<std::mutex> lock(mutex_);
    std::string payload = json_line;
    if (payload.empty() || payload.back() != '\n') {
        payload.push_back('\n');
    }

    for (int attempt = 0; attempt < 2; ++attempt) {
        if (!ensureStartedLocked()) {
            return false;
        }
        if (!writeAllLocked(payload)) {
            stopLocked();
            continue;
        }
        std::string reply;
        if (!readLineLocked(reply)) {
            stopLocked();
            continue;
        }
        if (!parseBridgeResponse(reply, out)) {
            return false;
        }
        return true;
    }
    return false;
}

HalfcutEngine::HalfcutEngine(fcitx::Instance *instance)
    : instance_(instance),
      factory_([this](fcitx::InputContext &) {
          return new HalfcutState(nextClientId());
      }) {
    instance_->inputContextManager().registerProperty("halfcutState", &factory_);
}

HalfcutEngine::~HalfcutEngine() {
    bridge_.stop();
}

uint64_t HalfcutEngine::nextClientId() {
    return next_client_id_++;
}

uint64_t HalfcutEngine::nextRequestId() {
    return next_request_id_++;
}

bool HalfcutEngine::sendJson(const std::string &payload, BridgeResponse &out) {
    return bridge_.request(payload, out);
}

void HalfcutEngine::activate(const fcitx::InputMethodEntry &,
                             fcitx::InputContextEvent &event) {
    auto *ic = event.inputContext();
    auto *state = ic->propertyFor(&factory_);
    syncSurroundingText(ic, state);
}

void HalfcutEngine::deactivate(const fcitx::InputMethodEntry &,
                               fcitx::InputContextEvent &event) {
    auto *ic = event.inputContext();
    auto *state = ic->propertyFor(&factory_);
    clearUi(ic, state);
}

void HalfcutEngine::reset(const fcitx::InputMethodEntry &,
                          fcitx::InputContextEvent &event) {
    auto *ic = event.inputContext();
    auto *state = ic->propertyFor(&factory_);
    if (state->composing || state->selecting) {
        BridgeResponse resp;
        std::ostringstream oss;
        oss << "{\"id\":" << nextRequestId()
            << ",\"client_id\":" << state->clientId()
            << ",\"method\":\"reset\"}";
        sendJson(oss.str(), resp);
    }
    clearUi(ic, state);
}

std::string HalfcutEngine::subMode(const fcitx::InputMethodEntry &,
                                   fcitx::InputContext &) {
    return "あ";
}

void HalfcutEngine::syncSurroundingText(fcitx::InputContext *ic,
                                        HalfcutState *state) {
    const auto &st = ic->surroundingText();
    if (!st.isValid()) {
        return;
    }
    const std::string &text = st.text();
    const size_t cursor = static_cast<size_t>(
        charIndexToByteOffset(text, static_cast<uint32_t>(st.cursor())));
    const size_t anchor = static_cast<size_t>(
        charIndexToByteOffset(text, static_cast<uint32_t>(st.anchor())));
    const size_t left_end = std::min(cursor, anchor);
    const size_t right_start = std::max(cursor, anchor);

    std::string before = text.substr(0, left_end);
    std::string after = text.substr(right_start);
    if (before == state->last_surrounding_before &&
        after == state->last_surrounding_after) {
        return;
    }

    state->last_surrounding_before = before;
    state->last_surrounding_after = after;

    std::ostringstream oss;
    oss << "{\"id\":" << nextRequestId()
        << ",\"client_id\":" << state->clientId()
        << ",\"method\":\"surrounding\""
        << ",\"before\":\"" << jsonEscape(before) << "\""
        << ",\"after\":\"" << jsonEscape(after) << "\"}";
    BridgeResponse resp;
    sendJson(oss.str(), resp);
}

bool HalfcutEngine::tryReconvert(fcitx::InputContext *ic, HalfcutState *state) {
    const auto &st = ic->surroundingText();
    if (!st.isValid()) {
        return false;
    }
    std::string selected = st.selectedText();
    if (selected.empty()) {
        return false;
    }

    std::ostringstream oss;
    oss << "{\"id\":" << nextRequestId()
        << ",\"client_id\":" << state->clientId()
        << ",\"method\":\"reconvert\""
        << ",\"surface\":\"" << jsonEscape(selected) << "\"}";
    BridgeResponse resp;
    if (!sendJson(oss.str(), resp) || !resp.ok) {
        return false;
    }
    if (resp.consumed) {
        const int sel_len = static_cast<int>(fcitx::utf8::length(selected));
        ic->deleteSurroundingText(-sel_len, sel_len);
        applyResponse(ic, state, resp);
        return true;
    }
    return false;
}

void HalfcutEngine::keyEvent(const fcitx::InputMethodEntry &,
                             fcitx::KeyEvent &keyEvent) {
    if (keyEvent.isRelease()) {
        return;
    }

    auto *ic = keyEvent.inputContext();
    auto *state = ic->propertyFor(&factory_);
    const fcitx::Key key = keyEvent.key();
    const uint32_t sym = static_cast<uint32_t>(key.sym());
    const uint32_t mods = toBridgeModifiers(key.states());

    if (!state->composing &&
        (key.sym() == FcitxKey_Henkan || key.sym() == FcitxKey_Henkan_Mode) &&
        !key.states().test(fcitx::KeyState::Ctrl) &&
        !key.states().test(fcitx::KeyState::Alt)) {
        if (tryReconvert(ic, state)) {
            keyEvent.filterAndAccept();
            return;
        }
    }

    syncSurroundingText(ic, state);

    std::ostringstream oss;
    oss << "{\"id\":" << nextRequestId()
        << ",\"client_id\":" << state->clientId()
        << ",\"method\":\"key\""
        << ",\"keysym\":" << sym
        << ",\"modifiers\":" << mods << "}";

    BridgeResponse resp;
    if (!sendJson(oss.str(), resp)) {
        return;
    }
    if (!resp.ok) {
        FCITX_LOG(Warn) << "halfcut bridge error: " << resp.error;
        return;
    }

    applyResponse(ic, state, resp);
    if (resp.consumed) {
        keyEvent.filterAndAccept();
    }
}

void HalfcutEngine::selectCandidate(fcitx::InputContext *ic, int global_index) {
    auto *state = ic->propertyFor(&factory_);
    if (global_index < 0) {
        return;
    }
    int page_offset = global_index % kPageSize;
    uint32_t digit_sym = static_cast<uint32_t>('1' + page_offset);
    if (digit_sym > static_cast<uint32_t>('9')) {
        return;
    }

    std::ostringstream oss;
    oss << "{\"id\":" << nextRequestId()
        << ",\"client_id\":" << state->clientId()
        << ",\"method\":\"key\""
        << ",\"keysym\":" << digit_sym
        << ",\"modifiers\":0}";
    BridgeResponse resp;
    if (sendJson(oss.str(), resp) && resp.ok) {
        applyResponse(ic, state, resp);
    }
}

void HalfcutEngine::clearUi(fcitx::InputContext *ic, HalfcutState *state) {
    state->composing = false;
    state->selecting = false;
    ic->inputPanel().reset();
    ic->updatePreedit();
    ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
}

void HalfcutEngine::applyResponse(fcitx::InputContext *ic, HalfcutState *state,
                                  const BridgeResponse &resp) {
    if (resp.has_committed && !resp.committed.empty()) {
        ic->commitString(resp.committed);
    }

    state->composing = resp.composing;
    state->selecting = resp.selecting;

    auto &panel = ic->inputPanel();
    panel.reset();

    if (!resp.preedit.empty()) {
        fcitx::Text preedit_text;
        if (!resp.segments.empty()) {
            for (size_t i = 0; i < resp.segments.size(); ++i) {
                fcitx::TextFormatFlags flags = fcitx::TextFormatFlag::Underline;
                if (i == resp.focused_segment) {
                    flags |= fcitx::TextFormatFlag::HighLight;
                }
                preedit_text.append(resp.segments[i].display, flags);
            }
        } else {
            preedit_text.append(resp.preedit, fcitx::TextFormatFlag::Underline);
        }
        preedit_text.setCursor(charIndexToByteOffset(resp.preedit, resp.caret_pos));

        if (ic->capabilityFlags().test(fcitx::CapabilityFlag::Preedit)) {
            panel.setClientPreedit(preedit_text);
        } else {
            panel.setPreedit(preedit_text);
        }
    }

    if (!resp.candidates.empty()) {
        auto cand_list = std::make_unique<fcitx::CommonCandidateList>();
        cand_list->setPageSize(kPageSize);
        cand_list->setLayoutHint(fcitx::CandidateLayoutHint::Vertical);

        fcitx::KeyList sel_keys;
        for (int i = 1; i <= kPageSize; ++i) {
            sel_keys.emplace_back(static_cast<fcitx::KeySym>(FcitxKey_0 + i));
        }
        cand_list->setSelectionKey(sel_keys);

        for (size_t i = 0; i < resp.candidates.size(); ++i) {
            std::string annotation;
            if (i < resp.candidate_annotations.size()) {
                annotation = resp.candidate_annotations[i];
            }
            cand_list->append(std::make_unique<HalfcutCandidateWord>(
                this, static_cast<int>(i), resp.candidates[i], annotation));
        }

        int cursor_idx = std::min<int>(resp.selected_idx,
                                       static_cast<int>(resp.candidates.size()) - 1);
        if (cursor_idx >= 0) {
            cand_list->setGlobalCursorIndex(cursor_idx);
        }
        panel.setCandidateList(std::move(cand_list));
    }

    ic->updatePreedit();
    ic->updateUserInterface(fcitx::UserInterfaceComponent::InputPanel);
}

fcitx::AddonInstance *HalfcutEngineFactory::create(fcitx::AddonManager *manager) {
    return new HalfcutEngine(manager->instance());
}

} // namespace halfcut

FCITX_ADDON_FACTORY(halfcut::HalfcutEngineFactory);
