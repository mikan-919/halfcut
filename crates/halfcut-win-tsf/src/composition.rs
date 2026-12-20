use halfcut_ipc::{IpcClient, IpcRequest, IpcResponse, WireImeView};

use crate::key_mapper::{KeyAction, KeyContext, KeyModifiers, map_vk_to_key};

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

/// Real `halfcut-ipc` transport with lazy connect and automatic reconnect on daemon restart.
pub struct IpcTransport {
    endpoint: String,
    client: Option<IpcClient>,
}

impl IpcTransport {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            client: None,
        }
    }

    pub fn with_default_endpoint() -> Self {
        Self::new(IpcClient::default_endpoint())
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    fn ensure_connected(&mut self) -> Result<&mut IpcClient, String> {
        if self.client.is_none() {
            let client = IpcClient::connect(&self.endpoint)
                .map_err(|err| format!("failed to connect to {}: {err}", self.endpoint))?;
            self.client = Some(client);
        }
        Ok(self.client.as_mut().expect("client just connected"))
    }
}

impl TransportBackend for IpcTransport {
    fn send_request(&mut self, req: &IpcRequest) -> Result<IpcResponse, String> {
        let client = self.ensure_connected()?;
        match client.call(req) {
            Ok(resp) => Ok(resp),
            Err(err) => {
                self.client = None;
                Err(err)
            }
        }
    }

    fn reconnect(&mut self) -> Result<(), String> {
        self.client = None;
        let client = IpcClient::connect(&self.endpoint)
            .map_err(|err| format!("failed to reconnect to {}: {err}", self.endpoint))?;
        self.client = Some(client);
        Ok(())
    }
}

/// Platform-independent TSF Text Input Processor controller.
///
/// Tracks composition state, peeks keys for `OnTestKeyDown` without mutating state,
/// sends `HandleKey` / `ResetPreedit` to `halfcutd` via `TransportBackend` (with one
/// automatic reconnect retry), and computes exact `TsfEditAction` sequences.
pub struct TsfTipController<B: TransportBackend> {
    client_id: u32,
    ime_enabled: bool,
    composing: bool,
    selecting: bool,
    popup_visible: bool,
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
        map_vk_to_key(vk, mods, self.key_context()).should_eat()
    }

    /// TSF `ITfKeyEventSink::OnKeyDown`.
    ///
    /// Returns `(eat, actions)` where `eat == true` means TSF should swallow the keystroke
    /// and apply `actions` inside an edit session. On daemon disconnect, gracefully cancels
    /// any active composition and returns `eat == false` so the host application never crashes
    /// or locks up.
    pub fn on_key_down(&mut self, vk: u16, mods: KeyModifiers) -> (bool, Vec<TsfEditAction>) {
        match map_vk_to_key(vk, mods, self.key_context()) {
            KeyAction::ToggleIme => {
                let enabling = !self.ime_enabled;
                self.ime_enabled = enabling;
                let mut actions = Vec::new();
                if !enabling {
                    self.reset_remote_and_local(&mut actions);
                }
                (true, actions)
            }
            KeyAction::PassThrough => (false, Vec::new()),
            KeyAction::Handle(key) => {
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
            self.last_display_preedit = view.display_preedit;
        } else if self.composing {
            actions.push(TsfEditAction::CancelComposition);
            self.composing = false;
            self.last_display_preedit.clear();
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
