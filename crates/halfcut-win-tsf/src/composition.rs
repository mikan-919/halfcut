use std::path::PathBuf;
use std::time::{Duration, Instant};

use halfcut_ipc::{IpcClient, IpcRequest, IpcResponse, WireImeView, WireKey};

use crate::daemon_launcher::ensure_daemon_running_async;
use crate::key_mapper::{KeyAction, KeyContext, KeyModifiers, map_vk_with_char};
use crate::translit::ForcedModeBadge;

const TSF_CONNECT_TIMEOUT: Duration = Duration::from_millis(40);
const TSF_IO_TIMEOUT: Duration = Duration::from_millis(600);
const CONNECT_FAILURE_BACKOFF: Duration = Duration::from_millis(1_000);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TsfEditAction {
    StartComposition,
    UpdateCompositionText {
        text: String,
        selection_range: TextRange,
    },
    EndCompositionCommit {
        text: String,
    },
    CancelComposition,
    UpdateCandidatePopup {
        visible: bool,
        items: Vec<String>,
        selected: usize,
    },
}

pub trait TransportBackend {
    fn send_request(&mut self, req: &IpcRequest) -> Result<IpcResponse, String>;
    fn reconnect(&mut self) -> Result<(), String>;
}

impl<T: TransportBackend + ?Sized> TransportBackend for Box<T> {
    fn send_request(&mut self, req: &IpcRequest) -> Result<IpcResponse, String> {
        (**self).send_request(req)
    }

    fn reconnect(&mut self) -> Result<(), String> {
        (**self).reconnect()
    }
}

/// Non-freezing `halfcut-ipc` transport with bounded 40ms connect timeout, 600ms I/O timeout,
/// 1-second failure backoff (preventing UI stalls in sandboxed AppContainers), and automatic
/// background `halfcutd.exe` auto-launching.
pub struct IpcTransport {
    endpoint: String,
    dll_path: Option<PathBuf>,
    client: Option<IpcClient>,
    last_connect_failure: Option<Instant>,
    had_established_session: bool,
}

impl IpcTransport {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            dll_path: None,
            client: None,
            last_connect_failure: None,
            had_established_session: false,
        }
    }

    pub fn with_default_endpoint() -> Self {
        Self::new(IpcClient::default_endpoint())
    }

    pub fn with_dll_path(mut self, dll_path: Option<PathBuf>) -> Self {
        self.dll_path = dll_path;
        self
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    fn connect_bounded(&mut self) -> Result<&mut IpcClient, String> {
        if let Some(failed_at) = self.last_connect_failure
            && failed_at.elapsed() < CONNECT_FAILURE_BACKOFF
        {
            return Err("halfcutd connect backoff active".to_owned());
        }

        match IpcClient::connect_with_timeout(
            &self.endpoint,
            TSF_CONNECT_TIMEOUT,
            Some(TSF_IO_TIMEOUT),
        ) {
            Ok(client) => {
                self.last_connect_failure = None;
                self.had_established_session = true;
                self.client = Some(client);
                Ok(self.client.as_mut().expect("client just connected"))
            }
            Err(err) => {
                self.last_connect_failure = Some(Instant::now());
                self.had_established_session = false;
                ensure_daemon_running_async(self.dll_path.clone());
                Err(format!("failed to connect to {}: {err}", self.endpoint))
            }
        }
    }
}

impl TransportBackend for IpcTransport {
    fn send_request(&mut self, req: &IpcRequest) -> Result<IpcResponse, String> {
        let was_cached = self.client.is_some();
        let client = match self.client.as_mut() {
            Some(existing) => existing,
            None => self.connect_bounded()?,
        };
        match client.call(req) {
            Ok(resp) => Ok(resp),
            Err(err) => {
                self.client = None;
                self.had_established_session = was_cached;
                Err(err)
            }
        }
    }

    fn reconnect(&mut self) -> Result<(), String> {
        self.client = None;
        // Only perform an immediate reconnect retry if an already-established socket broke
        // (e.g. daemon restarted mid-session). If a fresh connect just timed out or was refused,
        // skip the redundant second connect block and respect the backoff window.
        if !self.had_established_session && self.last_connect_failure.is_some() {
            return Err("skipping redundant reconnect after fresh connect failure".to_owned());
        }
        self.last_connect_failure = None;
        let _ = self.connect_bounded()?;
        Ok(())
    }
}

/// Platform-independent TSF Text Input Processor controller.
///
/// Tracks composition state, peeks keys for `OnTestKeyDown` without mutating state,
/// sends `HandleKey` / `ResetPreedit` to `halfcutd` via `TransportBackend` (with one
/// automatic reconnect retry), and computes exact `TsfEditAction` sequences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeachSessionSnapshot {
    pub raw_keys: String,
    pub initial_surface: String,
}

pub struct TsfTipController<B: TransportBackend> {
    client_id: u32,
    ime_enabled: bool,
    composing: bool,
    selecting: bool,
    popup_visible: bool,
    active_forced_mode: ForcedModeBadge,
    last_raw_preedit: String,
    last_display_preedit: String,
    backend: B,
}

impl<B: TransportBackend> TsfTipController<B> {
    pub fn new(client_id: u32, backend: B) -> Self {
        Self {
            client_id,
            ime_enabled: true,
            composing: false,
            selecting: false,
            popup_visible: false,
            active_forced_mode: ForcedModeBadge::Auto,
            last_raw_preedit: String::new(),
            last_display_preedit: String::new(),
            backend,
        }
    }

    pub fn with_ime_enabled(mut self, enabled: bool) -> Self {
        self.ime_enabled = enabled;
        self
    }

    pub const fn client_id(&self) -> u32 {
        self.client_id
    }

    pub const fn is_ime_enabled(&self) -> bool {
        self.ime_enabled
    }

    pub fn set_ime_enabled(&mut self, enabled: bool) {
        self.ime_enabled = enabled;
    }

    pub const fn is_composing(&self) -> bool {
        self.composing
    }

    pub const fn is_selecting(&self) -> bool {
        self.selecting
    }

    pub const fn is_popup_visible(&self) -> bool {
        self.popup_visible
    }

    pub const fn active_forced_mode(&self) -> ForcedModeBadge {
        self.active_forced_mode
    }

    pub fn last_raw_preedit(&self) -> &str {
        &self.last_raw_preedit
    }

    pub fn last_display_preedit(&self) -> &str {
        &self.last_display_preedit
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }

    fn key_context(&self) -> KeyContext {
        KeyContext {
            ime_enabled: self.ime_enabled,
            composing: self.composing,
            selecting: self.selecting,
        }
    }

    /// TSF `ITfKeyEventSink::OnTestKeyDown`.
    ///
    /// Strictly read-only peek: never mutates controller state or sends IPC requests.
    pub fn on_test_key_down(&self, vk: u16, mods: KeyModifiers) -> bool {
        self.on_test_key_down_with_char(vk, mods, None)
    }

    /// Layout-aware `ITfKeyEventSink::OnTestKeyDown` accepting an optional Win32 `ToUnicode` character.
    pub fn on_test_key_down_with_char(
        &self,
        vk: u16,
        mods: KeyModifiers,
        translated_char: Option<char>,
    ) -> bool {
        map_vk_with_char(vk, mods, translated_char, self.key_context()).should_eat()
    }

    /// TSF `ITfKeyEventSink::OnKeyDown`.
    ///
    /// Returns `(eat, actions)` where `eat == true` means TSF should swallow the keystroke
    /// and apply `actions` inside an edit session. On daemon disconnect, gracefully cancels
    /// any active composition and returns `eat == false` so the host application never crashes
    /// or locks up.
    pub fn on_key_down(&mut self, vk: u16, mods: KeyModifiers) -> (bool, Vec<TsfEditAction>) {
        self.on_key_down_with_char(vk, mods, None)
    }

    /// Layout-aware `ITfKeyEventSink::OnKeyDown` accepting an optional Win32 `ToUnicode` character.
    pub fn on_key_down_with_char(
        &mut self,
        vk: u16,
        mods: KeyModifiers,
        translated_char: Option<char>,
    ) -> (bool, Vec<TsfEditAction>) {
        match map_vk_with_char(vk, mods, translated_char, self.key_context()) {
            KeyAction::ToggleIme => {
                let enabling = !self.ime_enabled;
                self.ime_enabled = enabling;
                let mut actions = Vec::new();
                if !enabling {
                    self.reset_remote_and_local(&mut actions);
                }
                (true, actions)
            }
            KeyAction::SetImeEnabled(enabling) => {
                if self.ime_enabled == enabling {
                    return (false, Vec::new());
                }
                self.ime_enabled = enabling;
                let mut actions = Vec::new();
                if !enabling {
                    self.reset_remote_and_local(&mut actions);
                }
                (true, actions)
            }
            KeyAction::PassThrough => (false, Vec::new()),
            KeyAction::Handle(key) => {
                let (eat, actions) = self.dispatch_wire_key_internal(key);
                (eat, actions)
            }
        }
    }

    /// Dispatches an explicit `WireKey` (such as a mouse click on a candidate row or `[F6 かな]`
    /// mode pill inside `Win32CandidateWindow`) through the controller and returns edit actions.
    pub fn on_wire_key(&mut self, key: WireKey) -> Vec<TsfEditAction> {
        if !self.ime_enabled || !self.composing {
            return Vec::new();
        }
        let (_eat, actions) = self.dispatch_wire_key_internal(key);
        actions
    }

    fn dispatch_wire_key_internal(&mut self, key: WireKey) -> (bool, Vec<TsfEditAction>) {
        let prev_mode = self.active_forced_mode;
        let next_mode_hint = match key {
            WireKey::F6 => Some(ForcedModeBadge::Hiragana),
            WireKey::F7 => Some(ForcedModeBadge::Katakana),
            WireKey::F8 => Some(ForcedModeBadge::HalfKatakana),
            WireKey::F9 => Some(ForcedModeBadge::FullAscii),
            WireKey::F10 => Some(ForcedModeBadge::HalfAscii),
            WireKey::ForceJapanese | WireKey::Escape => Some(ForcedModeBadge::Auto),
            WireKey::TogglePreeditLang => Some(
                if matches!(
                    prev_mode,
                    ForcedModeBadge::HalfAscii | ForcedModeBadge::FullAscii
                ) {
                    ForcedModeBadge::Auto
                } else {
                    ForcedModeBadge::HalfAscii
                },
            ),
            _ => None,
        };
        let req = IpcRequest::HandleKey {
            client_id: self.client_id,
            key,
        };
        match self.send_with_reconnect(&req) {
            Ok(IpcResponse::KeyOutcome {
                pass_through,
                committed,
                view,
            }) => {
                if let Some(m) = next_mode_hint {
                    self.active_forced_mode = m;
                }
                let actions = self.apply_outcome(committed, view);
                (!pass_through, actions)
            }
            Ok(_) | Err(_) => {
                let mut actions = Vec::new();
                self.clear_local_composition(&mut actions);
                (false, actions)
            }
        }
    }

    /// TSF `ITfThreadFocusSink::OnSetFocus`.
    ///
    /// On focus loss (`false`), sends `ResetPreedit { client_id }` so preedit never leaks
    /// across windows, and cancels any active local composition / candidate popup.
    pub fn on_set_focus(&mut self, has_focus: bool) -> Vec<TsfEditAction> {
        let mut actions = Vec::new();
        if !has_focus {
            self.reset_remote_and_local(&mut actions);
        }
        actions
    }

    /// Clears local composition and popup tracking purely in memory without issuing any IPC call.
    /// Used during `Deactivate`, external composition termination, and idle focus transitions.
    pub fn abort_local_only(&mut self) -> Vec<TsfEditAction> {
        let mut actions = Vec::new();
        self.clear_local_composition(&mut actions);
        actions
    }

    /// Suspends the active composition to open the `Ctrl` double-tap inline feedback box,
    /// returning the captured `(raw_keys, initial_surface)` snapshot and host cleanup actions.
    pub fn begin_teach_popup(&mut self) -> Option<(TeachSessionSnapshot, Vec<TsfEditAction>)> {
        if !self.ime_enabled || !self.composing || self.last_raw_preedit.trim().is_empty() {
            return None;
        }
        let snapshot = TeachSessionSnapshot {
            raw_keys: self.last_raw_preedit.clone(),
            initial_surface: self.last_display_preedit.clone(),
        };
        let mut actions = Vec::new();
        self.reset_remote_and_local(&mut actions);
        Some((snapshot, actions))
    }

    /// Submits a user-corrected `(raw_keys -> final_text)` pair from the `Ctrl` double-tap
    /// feedback box to `halfcutd` (`TeachCommit`) and returns any cleanup actions for the popup edit session.
    pub fn complete_teach_submit(
        &mut self,
        raw_keys: &str,
        final_text: &str,
    ) -> Vec<TsfEditAction> {
        let mut actions = Vec::new();
        if self.composing || self.popup_visible {
            self.reset_remote_and_local(&mut actions);
        }
        let req = IpcRequest::TeachCommit {
            raw_keys: raw_keys.to_string(),
            committed_text: final_text.to_string(),
        };
        let _ = self.send_with_reconnect(&req);
        actions
    }

    /// Cancels the `Ctrl` double-tap feedback box (`Esc`) and restores the suspended `raw_keys`
    /// composition back into `halfcutd` and the host document.
    pub fn cancel_teach_restore(&mut self, raw_keys: &str) -> Vec<TsfEditAction> {
        let mut dump = Vec::new();
        if self.composing || self.popup_visible {
            self.reset_remote_and_local(&mut dump);
        }
        let req = IpcRequest::RestorePreedit {
            client_id: self.client_id,
            raw_keys: raw_keys.to_string(),
        };
        match self.send_with_reconnect(&req) {
            Ok(IpcResponse::KeyOutcome {
                committed, view, ..
            }) => self.apply_outcome(committed, view),
            Ok(_) | Err(_) => Vec::new(),
        }
    }

    fn send_with_reconnect(&mut self, req: &IpcRequest) -> Result<IpcResponse, String> {
        match self.backend.send_request(req) {
            Ok(resp) => Ok(resp),
            Err(_) => {
                self.backend.reconnect()?;
                self.backend.send_request(req)
            }
        }
    }

    fn reset_remote_and_local(&mut self, actions: &mut Vec<TsfEditAction>) {
        let req = IpcRequest::ResetPreedit {
            client_id: self.client_id,
        };
        let _ = self.send_with_reconnect(&req);
        self.clear_local_composition(actions);
    }

    fn clear_local_composition(&mut self, actions: &mut Vec<TsfEditAction>) {
        if self.popup_visible {
            actions.push(TsfEditAction::UpdateCandidatePopup {
                visible: false,
                items: Vec::new(),
                selected: 0,
            });
            self.popup_visible = false;
        }
        if self.composing {
            actions.push(TsfEditAction::CancelComposition);
            self.composing = false;
        }
        self.selecting = false;
        self.active_forced_mode = ForcedModeBadge::Auto;
        self.last_raw_preedit.clear();
        self.last_display_preedit.clear();
    }

    fn apply_outcome(
        &mut self,
        committed: Option<String>,
        view: WireImeView,
    ) -> Vec<TsfEditAction> {
        let mut actions = Vec::new();
        let was_composing = self.composing;
        let was_popup_visible = self.popup_visible;

        if let Some(text) = committed {
            if !was_composing && !text.is_empty() {
                actions.push(TsfEditAction::StartComposition);
            }
            if !text.is_empty() {
                actions.push(TsfEditAction::EndCompositionCommit { text });
            } else if was_composing {
                actions.push(TsfEditAction::CancelComposition);
            }
            self.composing = false;
            self.active_forced_mode = ForcedModeBadge::Auto;
            self.last_raw_preedit.clear();
            self.last_display_preedit.clear();
        }

        if view.composing {
            if !self.composing {
                actions.push(TsfEditAction::StartComposition);
                self.composing = true;
            }
            let caret = view.display_preedit.chars().count();
            actions.push(TsfEditAction::UpdateCompositionText {
                text: view.display_preedit.clone(),
                selection_range: TextRange {
                    start: caret,
                    end: caret,
                },
            });
            self.last_raw_preedit = view.raw_preedit;
            self.last_display_preedit = view.display_preedit;
        } else if self.composing {
            actions.push(TsfEditAction::CancelComposition);
            self.composing = false;
            self.active_forced_mode = ForcedModeBadge::Auto;
            self.last_raw_preedit.clear();
            self.last_display_preedit.clear();
        } else {
            self.active_forced_mode = ForcedModeBadge::Auto;
        }

        let show_popup = view.composing && view.selecting && !view.candidates.is_empty();
        if show_popup {
            let selected = (view.selected_idx as usize).min(view.candidates.len() - 1);
            actions.push(TsfEditAction::UpdateCandidatePopup {
                visible: true,
                items: view.candidates,
                selected,
            });
            self.popup_visible = true;
            self.selecting = true;
        } else {
            if was_popup_visible {
                actions.push(TsfEditAction::UpdateCandidatePopup {
                    visible: false,
                    items: Vec::new(),
                    selected: 0,
                });
            }
            self.popup_visible = false;
            self.selecting = view.composing && view.selecting;
        }

        actions
    }
}
