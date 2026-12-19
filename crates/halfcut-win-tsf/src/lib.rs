pub mod com_tsf;
pub mod composition;
pub mod key_mapper;
pub mod registry;

pub use composition::{
    IpcTransport, TextRange, TransportBackend, TsfEditAction, TsfTipController,
};
pub use key_mapper::{
    KeyAction, KeyContext, KeyModifiers, VK_0, VK_1, VK_9, VK_A, VK_BACK, VK_CAPITAL, VK_CONTROL,
    VK_ESCAPE, VK_KANJI, VK_MENU, VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6,
    VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD, VK_OEM_PLUS, VK_RETURN, VK_SHIFT,
    VK_SPACE, VK_TAB, VK_Z, is_ime_toggle, map_vk_to_key, map_vk_to_wire_key,
};
pub use registry::{
    CLSID_HALFCUT_TIP, GUID_HALFCUT_PROFILE, GUID_TFCAT_TIP_KEYBOARD, Guid, HALFCUT_DLL_NAME,
    HALFCUT_LANGID_JA_JP, HALFCUT_TIP_NAME, generate_registration_reg_script,
    generate_unregistration_reg_script,
};

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use halfcut_ipc::{IpcRequest, IpcResponse, WireImeView, WireKey};

    use super::*;

    struct MockTransport {
        responses: VecDeque<Result<IpcResponse, String>>,
        recorded: Vec<IpcRequest>,
        reconnect_results: VecDeque<Result<(), String>>,
        reconnect_count: usize,
    }

    impl MockTransport {
        fn new() -> Self {
            Self {
                responses: VecDeque::new(),
                recorded: Vec::new(),
                reconnect_results: VecDeque::new(),
                reconnect_count: 0,
            }
        }

        fn push_response(&mut self, resp: Result<IpcResponse, String>) {
            self.responses.push_back(resp);
        }

        fn push_reconnect(&mut self, res: Result<(), String>) {
            self.reconnect_results.push_back(res);
        }
    }

    impl TransportBackend for MockTransport {
        fn send_request(&mut self, req: &IpcRequest) -> Result<IpcResponse, String> {
            self.recorded.push(req.clone());
            self.responses
                .pop_front()
                .unwrap_or_else(|| Err("no mock response queued".to_owned()))
        }

        fn reconnect(&mut self) -> Result<(), String> {
            self.reconnect_count += 1;
            self.reconnect_results.pop_front().unwrap_or(Ok(()))
        }
    }

    fn key_outcome(pass_through: bool, committed: Option<&str>, view: WireImeView) -> IpcResponse {
        IpcResponse::KeyOutcome {
            pass_through,
            committed: committed.map(str::to_owned),
            view,
        }
    }

    #[test]
    fn test_key_mapper_idle_vs_composing_and_modifiers() {
        let idle = KeyContext {
            ime_enabled: true,
            composing: false,
            selecting: false,
        };
        assert_eq!(
            map_vk_to_key(VK_RETURN, KeyModifiers::none(), idle),
            KeyAction::PassThrough
        );
        assert_eq!(
            map_vk_to_key(VK_BACK, KeyModifiers::none(), idle),
            KeyAction::PassThrough
        );
        assert_eq!(
            map_vk_to_key(VK_SPACE, KeyModifiers::none(), idle),
            KeyAction::PassThrough
        );
        assert_eq!(
            map_vk_to_key(VK_A, KeyModifiers::none(), idle),
            KeyAction::Handle(WireKey::Char('a'))
        );
        assert_eq!(
            map_vk_to_key(VK_A, KeyModifiers::shift(), idle),
            KeyAction::Handle(WireKey::Char('A'))
        );
        assert_eq!(
            map_vk_to_key(
                VK_A,
                KeyModifiers {
                    caps_lock: true,
                    ..KeyModifiers::none()
                },
                idle
            ),
            KeyAction::Handle(WireKey::Char('A'))
        );
        assert_eq!(
            map_vk_to_key(
                VK_A,
                KeyModifiers {
                    shift: true,
                    caps_lock: true,
                    ..KeyModifiers::none()
                },
                idle
            ),
            KeyAction::Handle(WireKey::Char('a'))
        );
        assert_eq!(
            map_vk_to_key(b'C' as u16, KeyModifiers::ctrl(), idle),
            KeyAction::PassThrough
        );
        assert_eq!(
            map_vk_to_key(VK_1, KeyModifiers::shift(), idle),
            KeyAction::Handle(WireKey::Char('!'))
        );
        assert_eq!(
            map_vk_to_key(VK_OEM_MINUS, KeyModifiers::none(), idle),
            KeyAction::Handle(WireKey::Char('-'))
        );
        assert_eq!(
            map_vk_to_key(VK_OEM_PERIOD, KeyModifiers::shift(), idle),
            KeyAction::Handle(WireKey::Char('>'))
        );
    }

    #[test]
    fn test_ime_toggle_chords_and_test_key_down_consistency() {
        let mut ctrl = TsfTipController::new(42, MockTransport::new());

        assert!(is_ime_toggle(VK_KANJI, KeyModifiers::none()));
        assert!(is_ime_toggle(VK_OEM_3, KeyModifiers::alt()));
        assert!(is_ime_toggle(VK_SPACE, KeyModifiers::ctrl()));
        assert!(!is_ime_toggle(VK_SPACE, KeyModifiers::none()));

        // Idle + IME enabled: eats printable letters, passes Return/Back/Ctrl+C.
        assert!(!ctrl.on_test_key_down(VK_RETURN, KeyModifiers::none()));
        assert!(!ctrl.on_test_key_down(VK_BACK, KeyModifiers::none()));
        assert!(ctrl.on_test_key_down(VK_A, KeyModifiers::none()));
        assert!(!ctrl.on_test_key_down(b'C' as u16, KeyModifiers::ctrl()));

        // Toggle off with Ctrl+Space.
        ctrl.backend_mut().push_response(Ok(IpcResponse::Ack));
        assert!(ctrl.on_test_key_down(VK_SPACE, KeyModifiers::ctrl()));
        let (eat, actions) = ctrl.on_key_down(VK_SPACE, KeyModifiers::ctrl());
        assert!(eat);
        assert!(actions.is_empty());
        assert!(!ctrl.is_ime_enabled());

        // IME disabled: printable letters pass through, toggle is still eaten.
        assert!(!ctrl.on_test_key_down(VK_A, KeyModifiers::none()));
        let (eat, _) = ctrl.on_key_down(VK_A, KeyModifiers::none());
        assert!(!eat);
        assert!(ctrl.on_test_key_down(VK_KANJI, KeyModifiers::none()));
        assert_eq!(
            ctrl.backend().recorded,
            vec![IpcRequest::ResetPreedit { client_id: 42 }]
        );
    }

    #[test]
    fn test_full_composition_lifecycle_candidate_select_and_focus_loss() {
        let mut mock = MockTransport::new();
        // 'k' -> StartComposition + preedit "k"
        mock.push_response(Ok(key_outcome(
            false,
            None,
            WireImeView {
                composing: true,
                selecting: false,
                raw_preedit: "k".to_owned(),
                display_preedit: "k".to_owned(),
                candidates: Vec::new(),
                selected_idx: 0,
            },
        )));
        // 'a' -> preedit "か"
        mock.push_response(Ok(key_outcome(
            false,
            None,
            WireImeView {
                composing: true,
                selecting: false,
                raw_preedit: "ka".to_owned(),
                display_preedit: "か".to_owned(),
                candidates: Vec::new(),
                selected_idx: 0,
            },
        )));
        // Space -> selecting candidates
        mock.push_response(Ok(key_outcome(
            false,
            None,
            WireImeView {
                composing: true,
                selecting: true,
                raw_preedit: "ka".to_owned(),
                display_preedit: "蚊".to_owned(),
                candidates: vec!["蚊".to_owned(), "課".to_owned(), "火".to_owned()],
                selected_idx: 0,
            },
        )));
        // '2' (VK_2 -> Select(1)) -> EndCompositionCommit("課") + hide popup
        mock.push_response(Ok(key_outcome(
            false,
            Some("課"),
            WireImeView::default(),
        )));

        let mut ctrl = TsfTipController::new(7, mock);

        let (eat, a1) = ctrl.on_key_down(b'K' as u16, KeyModifiers::none());
        assert!(eat);
        assert_eq!(
            a1,
            vec![
                TsfEditAction::StartComposition,
                TsfEditAction::UpdateCompositionText {
                    text: "k".to_owned(),
                    selection_range: TextRange { start: 1, end: 1 },
                },
            ]
        );
        assert!(ctrl.is_composing());
        assert!(ctrl.on_test_key_down(VK_RETURN, KeyModifiers::none()));

        let (eat, a2) = ctrl.on_key_down(VK_A, KeyModifiers::none());
        assert!(eat);
        assert_eq!(
            a2,
            vec![TsfEditAction::UpdateCompositionText {
                text: "か".to_owned(),
                selection_range: TextRange { start: 1, end: 1 },
            }]
        );

        let (eat, a3) = ctrl.on_key_down(VK_SPACE, KeyModifiers::none());
        assert!(eat);
        assert!(ctrl.is_selecting());
        assert_eq!(
            a3,
            vec![
                TsfEditAction::UpdateCompositionText {
                    text: "蚊".to_owned(),
                    selection_range: TextRange { start: 1, end: 1 },
                },
                TsfEditAction::UpdateCandidatePopup {
                    visible: true,
                    items: vec!["蚊".to_owned(), "課".to_owned(), "火".to_owned()],
                    selected: 0,
                },
            ]
        );

        let (eat, a4) = ctrl.on_key_down(b'2' as u16, KeyModifiers::none());
        assert!(eat);
        assert!(!ctrl.is_composing());
        assert!(!ctrl.is_selecting());
        assert!(!ctrl.is_popup_visible());
        assert_eq!(
            a4,
            vec![
                TsfEditAction::EndCompositionCommit {
                    text: "課".to_owned(),
                },
                TsfEditAction::UpdateCandidatePopup {
                    visible: false,
                    items: Vec::new(),
                    selected: 0,
                },
            ]
        );
        assert_eq!(
            ctrl.backend().recorded[3],
            IpcRequest::HandleKey {
                client_id: 7,
                key: WireKey::Select(1),
            }
        );

        // Focus loss sends ResetPreedit unconditionally.
        ctrl.backend_mut().push_response(Ok(IpcResponse::Ack));
        let focus_actions = ctrl.on_set_focus(false);
        assert!(focus_actions.is_empty());
        assert_eq!(
            ctrl.backend().recorded.last(),
            Some(&IpcRequest::ResetPreedit { client_id: 7 })
        );
    }

    #[test]
    fn test_reconnect_and_graceful_disconnect_fallback() {
        let mut mock = MockTransport::new();
        // First call fails -> reconnect succeeds -> retry succeeds.
        mock.push_response(Err("broken pipe".to_owned()));
        mock.push_reconnect(Ok(()));
        mock.push_response(Ok(key_outcome(
            false,
            None,
            WireImeView {
                composing: true,
                selecting: false,
                raw_preedit: "a".to_owned(),
                display_preedit: "あ".to_owned(),
                candidates: Vec::new(),
                selected_idx: 0,
            },
        )));

        let mut ctrl = TsfTipController::new(9, mock);
        let (eat, actions) = ctrl.on_key_down(VK_A, KeyModifiers::none());
        assert!(eat);
        assert_eq!(ctrl.backend().reconnect_count, 1);
        assert!(ctrl.is_composing());
        assert_eq!(actions.len(), 2);

        // Next call fails permanently even after reconnect -> cancels composition & passes through.
        ctrl.backend_mut()
            .push_response(Err("daemon down".to_owned()));
        ctrl.backend_mut()
            .push_reconnect(Err("connect refused".to_owned()));

        let (eat, actions) = ctrl.on_key_down(b'I' as u16, KeyModifiers::none());
        assert!(!eat);
        assert!(!ctrl.is_composing());
        assert_eq!(actions, vec![TsfEditAction::CancelComposition]);
    }

    #[test]
    fn test_reg_script_generation_contains_clsid_and_japanese_profile() {
        let script = generate_registration_reg_script(r"C:\Program Files\Halfcut\halfcut_win_tsf.dll");
        assert!(script.starts_with("Windows Registry Editor Version 5.00\r\n"));
        let clsid = CLSID_HALFCUT_TIP.to_windows_guid_string();
        let profile = GUID_HALFCUT_PROFILE.to_windows_guid_string();
        let cat = GUID_TFCAT_TIP_KEYBOARD.to_windows_guid_string();

        assert!(script.contains(&format!(
            r"[HKEY_CURRENT_USER\Software\Classes\CLSID\{clsid}\InprocServer32]"
        )));
        assert!(script.contains(r#"@="C:\\Program Files\\Halfcut\\halfcut_win_tsf.dll""#));
        assert!(script.contains(r#""ThreadingModel"="Apartment""#));
        assert!(script.contains(&format!(
            r"[HKEY_CURRENT_USER\Software\Microsoft\CTF\TIP\{clsid}\LanguageProfile\0x00000411\{profile}]"
        )));
        assert!(script.contains(&cat));

        let unreg = generate_unregistration_reg_script();
        assert!(unreg.contains(&format!(
            r"[-HKEY_CURRENT_USER\Software\Microsoft\CTF\TIP\{clsid}]"
        )));
        assert!(unreg.contains(&format!(
            r"[-HKEY_CURRENT_USER\Software\Classes\CLSID\{clsid}]"
        )));
    }
}
