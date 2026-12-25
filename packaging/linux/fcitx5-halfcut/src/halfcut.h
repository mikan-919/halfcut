#pragma once

#include <cstdint>
#include <memory>
#include <mutex>
#include <string>
#include <sys/types.h>
#include <vector>

#include <fcitx/addonfactory.h>
#include <fcitx/addoninstance.h>
#include <fcitx/inputcontextproperty.h>
#include <fcitx/inputmethodengine.h>
#include <fcitx/instance.h>

namespace halfcut {

struct PreeditSegment {
    std::string display;
    std::string reading;
};

struct BridgeResponse {
    bool ok = false;
    bool active = true;
    bool consumed = false;
    bool composing = false;
    bool selecting = false;
    bool is_prediction = false;
    bool has_committed = false;
    std::string action;
    std::string committed;
    std::string preedit;
    std::string raw_preedit;
    std::string error;
    uint32_t caret_pos = 0;
    uint16_t focused_segment = 0;
    uint16_t selected_idx = 0;
    std::vector<PreeditSegment> segments;
    std::vector<std::string> candidates;
    std::vector<std::string> candidate_annotations;
};

class HalfcutState final : public fcitx::InputContextProperty {
public:
    explicit HalfcutState(uint64_t client_id) : client_id_(client_id) {}

    uint64_t clientId() const { return client_id_; }
    bool composing = false;
    bool selecting = false;
    std::string last_surrounding_before;
    std::string last_surrounding_after;

private:
    uint64_t client_id_;
};

class HalfcutBridgeProcess {
public:
    HalfcutBridgeProcess();
    ~HalfcutBridgeProcess();

    HalfcutBridgeProcess(const HalfcutBridgeProcess &) = delete;
    HalfcutBridgeProcess &operator=(const HalfcutBridgeProcess &) = delete;

    bool request(const std::string &json_line, BridgeResponse &out);
    void stop();

private:
    bool ensureStartedLocked();
    bool startLocked();
    void stopLocked();
    bool writeAllLocked(const std::string &data);
    bool readLineLocked(std::string &line);
    std::string resolveBinary() const;

    std::mutex mutex_;
    pid_t pid_ = -1;
    int to_child_fd_ = -1;
    int from_child_fd_ = -1;
    std::string read_buffer_;
};

class HalfcutEngine final : public fcitx::InputMethodEngineV2 {
public:
    explicit HalfcutEngine(fcitx::Instance *instance);
    ~HalfcutEngine() override;

    void activate(const fcitx::InputMethodEntry &entry,
                  fcitx::InputContextEvent &event) override;
    void deactivate(const fcitx::InputMethodEntry &entry,
                    fcitx::InputContextEvent &event) override;
    void keyEvent(const fcitx::InputMethodEntry &entry,
                  fcitx::KeyEvent &keyEvent) override;
    void reset(const fcitx::InputMethodEntry &entry,
               fcitx::InputContextEvent &event) override;
    std::string subMode(const fcitx::InputMethodEntry &entry,
                        fcitx::InputContext &ic) override;

    void selectCandidate(fcitx::InputContext *ic, int global_index);

private:
    uint64_t nextClientId();
    uint64_t nextRequestId();
    void syncSurroundingText(fcitx::InputContext *ic, HalfcutState *state);
    bool tryReconvert(fcitx::InputContext *ic, HalfcutState *state);
    void applyResponse(fcitx::InputContext *ic, HalfcutState *state,
                       const BridgeResponse &resp);
    void clearUi(fcitx::InputContext *ic, HalfcutState *state);
    bool sendJson(const std::string &payload, BridgeResponse &out);

    fcitx::Instance *instance_;
    fcitx::FactoryFor<HalfcutState> factory_;
    HalfcutBridgeProcess bridge_;
    uint64_t next_client_id_ = 1;
    uint64_t next_request_id_ = 1;
};

class HalfcutEngineFactory final : public fcitx::AddonFactory {
public:
    fcitx::AddonInstance *create(fcitx::AddonManager *manager) override;
};

} // namespace halfcut
