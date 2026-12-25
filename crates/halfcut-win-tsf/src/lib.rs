#![allow(clippy::upper_case_acronyms)]

pub mod candidate_ui;
pub mod com_tsf;
pub mod composition;
pub mod daemon_launcher;
pub mod key_mapper;
pub mod registry;
pub mod teach_ui;
pub mod translit;
pub mod tsf_abi;
pub mod ui_host_client;
pub mod win32_theme;

pub use candidate_ui::{CandidatePopupLayout, ScreenRect, is_vertical_caret_rect};
pub use com_tsf::{
    ClassFactory, HalfcutEditSession, HalfcutTipService, PRESERVED_KEY_COUNT, active_dll_ref_count,
    dll_can_unload_now_impl, dll_get_class_object_impl, next_client_id,
};
pub use composition::{
    IpcTransport, TeachSessionSnapshot, TextRange, TransportBackend, TsfEditAction,
    TsfTipController,
};
pub use daemon_launcher::{
    candidate_daemon_paths, is_current_process_elevated, resolve_existing_daemon_binary,
};
pub use key_mapper::{
    KeyAction, KeyContext, KeyModifiers, VK_0, VK_1, VK_9, VK_A, VK_ADD, VK_BACK, VK_CAPITAL,
    VK_CONTROL, VK_CONVERT, VK_DECIMAL, VK_DELETE, VK_DIVIDE, VK_DOWN, VK_END, VK_ESCAPE, VK_F6,
    VK_F7, VK_F8, VK_F9, VK_F10, VK_F11, VK_HOME, VK_KANA, VK_KANJI, VK_LCONTROL, VK_LEFT,
    VK_LWIN, VK_MENU, VK_MULTIPLY, VK_NEXT, VK_NONCONVERT, VK_NUMPAD0, VK_NUMPAD1, VK_NUMPAD2,
    VK_NUMPAD3, VK_NUMPAD4, VK_NUMPAD5, VK_NUMPAD6, VK_NUMPAD7, VK_NUMPAD8, VK_NUMPAD9, VK_OEM_1,
    VK_OEM_2, VK_OEM_3, VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_8, VK_OEM_102, VK_OEM_ATTN,
    VK_OEM_AUTO, VK_OEM_COMMA, VK_OEM_COPY, VK_OEM_ENLW, VK_OEM_FINISH, VK_OEM_MINUS,
    VK_OEM_PERIOD, VK_OEM_PLUS, VK_PRIOR, VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RWIN, VK_SHIFT,
    VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP, VK_Z, is_ctrl_vk, is_excluded_app,
    is_hankaku_zenkaku_vk, is_ime_toggle, is_printable_vk_candidate, map_vk_to_jis_kana,
    map_vk_to_key, map_vk_to_wire_key, map_vk_with_char, map_vk_with_config,
};
pub use registry::{
    ALL_HALFCUT_TIP_CATEGORIES, CLSID_HALFCUT_TIP, GUID_HALFCUT_ATTR_CONVERTED,
    GUID_HALFCUT_ATTR_INPUT, GUID_HALFCUT_ATTR_TARGET_CONVERTED, GUID_HALFCUT_CANDIDATE_UIELEMENT,
    GUID_HALFCUT_PROFILE, GUID_PRESERVED_KEY_ALT_TILDE, GUID_PRESERVED_KEY_F6,
    GUID_PRESERVED_KEY_F7, GUID_PRESERVED_KEY_F8, GUID_PRESERVED_KEY_F9, GUID_PRESERVED_KEY_F10,
    GUID_PRESERVED_KEY_F11, GUID_PRESERVED_KEY_KANJI, GUID_PRESERVED_KEY_SHIFT_F6,
    GUID_PRESERVED_KEY_SHIFT_F7, GUID_PRESERVED_KEY_SHIFT_F8, GUID_PRESERVED_KEY_SHIFT_F9,
    GUID_PRESERVED_KEY_SHIFT_F10, GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER, GUID_TFCAT_TIP_KEYBOARD,
    GUID_TFCAT_TIPCAP_COMLESS, GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
    GUID_TFCAT_TIPCAP_INPUTMODECOMPARTMENT, GUID_TFCAT_TIPCAP_SECUREMODE,
    GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT, GUID_TFCAT_TIPCAP_UIELEMENTENABLED, Guid, HALFCUT_DLL_NAME,
    HALFCUT_LANGID_JA_JP, HALFCUT_LOADER_DLL_NAME, HALFCUT_TIP_NAME, LEGACY_CLSID_HALFCUT_TIP_V010,
    generate_hklm_registration_reg_script, generate_registration_reg_script,
    generate_unregistration_reg_script, previous_halfcut_tip_clsids, tip_clsid_for_semver,
};
pub use teach_ui::{CtrlDoubleTapDetector, TeachPopupEvent, TeachPopupLayout};
pub use translit::{ForcedModeBadge, TeachQuickMode};
pub use win32_theme::{BASE_DPI, scale_px};

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::ffi::c_void;
    use std::path::Path;
    use std::ptr;
    use std::sync::{Arc, Mutex};

    use halfcut_ipc::{
        IpcRequest, IpcResponse, WireImeConfig, WireImeView, WireInputMethod, WireKey,
        WireKeymapPreset, WireSegment, WireSpaceWidth,
    };

    use super::*;
    use crate::tsf_abi::*;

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
            has_selection: false,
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

        // Composing forced-conversion bindings (Meltype-style半角/全角 flip, 無変換, 変換, Ctrl+J/K/L/;)
        let comp = KeyContext {
            ime_enabled: true,
            composing: true,
            selecting: false,
            has_selection: false,
        };
        assert_eq!(
            map_vk_to_key(VK_KANJI, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::TogglePreeditLang)
        );
        assert_eq!(
            map_vk_to_key(VK_NONCONVERT, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::F10)
        );
        assert_eq!(
            map_vk_to_key(VK_CONVERT, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::ForceJapanese)
        );
        assert_eq!(
            map_vk_to_key(b'J' as u16, KeyModifiers::ctrl(), comp),
            KeyAction::Handle(WireKey::F6)
        );
        assert_eq!(
            map_vk_to_key(b'K' as u16, KeyModifiers::ctrl(), comp),
            KeyAction::Handle(WireKey::F7)
        );
        assert_eq!(
            map_vk_to_key(b'L' as u16, KeyModifiers::ctrl(), comp),
            KeyAction::Handle(WireKey::F9)
        );
        assert_eq!(
            map_vk_to_key(VK_OEM_1, KeyModifiers::ctrl(), comp),
            KeyAction::Handle(WireKey::F10)
        );
        // Japanese JIS 106/109 ';' key is VK_OEM_PLUS (0xBB) — Ctrl+; must trigger F10 too!
        assert_eq!(
            map_vk_to_key(VK_OEM_PLUS, KeyModifiers::ctrl(), comp),
            KeyAction::Handle(WireKey::F10)
        );
        // Ctrl + Shift + ';' on both US (VK_OEM_1) and JIS (VK_OEM_PLUS) triggers 1-stroke CommitAscii!
        let ctrl_shift = KeyModifiers {
            shift: true,
            ctrl: true,
            ..KeyModifiers::none()
        };
        assert_eq!(
            map_vk_to_key(VK_OEM_1, ctrl_shift, comp),
            KeyAction::Handle(WireKey::CommitAscii)
        );
        assert_eq!(
            map_vk_to_key(VK_OEM_PLUS, ctrl_shift, comp),
            KeyAction::Handle(WireKey::CommitAscii)
        );
        assert_eq!(
            map_vk_to_key(b'J' as u16, ctrl_shift, comp),
            KeyAction::Handle(WireKey::CommitHiragana)
        );
        assert_eq!(
            map_vk_to_key(b'K' as u16, ctrl_shift, comp),
            KeyAction::Handle(WireKey::CommitKatakana)
        );
        assert_eq!(
            map_vk_to_key(b'O' as u16, ctrl_shift, comp),
            KeyAction::Handle(WireKey::CommitHalfKatakana)
        );
        assert_eq!(
            map_vk_to_key(b'L' as u16, ctrl_shift, comp),
            KeyAction::Handle(WireKey::CommitFullAscii)
        );
        assert_eq!(
            map_vk_to_key(VK_F6, KeyModifiers::shift(), comp),
            KeyAction::Handle(WireKey::CommitHiragana)
        );
        assert_eq!(
            map_vk_to_key(VK_F7, KeyModifiers::shift(), comp),
            KeyAction::Handle(WireKey::CommitKatakana)
        );
        assert_eq!(
            map_vk_to_key(VK_KANA, KeyModifiers::shift(), comp),
            KeyAction::Handle(WireKey::F7)
        );
        // JIS dedicated 半角/全角 (VK_OEM_AUTO / VK_OEM_ENLW), 英数 (VK_OEM_ATTN), カタカナ (VK_OEM_FINISH)
        assert_eq!(
            map_vk_to_key(VK_OEM_AUTO, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::TogglePreeditLang)
        );
        assert_eq!(
            map_vk_to_key(VK_OEM_ENLW, KeyModifiers::none(), idle),
            KeyAction::ToggleIme
        );
        assert_eq!(
            map_vk_to_key(VK_OEM_ATTN, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::F10)
        );
        assert_eq!(
            map_vk_to_key(VK_OEM_ATTN, KeyModifiers::none(), idle),
            KeyAction::SetImeEnabled(false)
        );
        assert_eq!(
            map_vk_to_key(VK_OEM_FINISH, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::F7)
        );
        // Layout-aware ToUnicode override (JIS Shift+2 = '"', VK_OEM_PLUS = ';', VK_OEM_1 = ':', Shift+VK_OEM_102 = '_')
        assert_eq!(
            map_vk_with_char(VK_0 + 2, KeyModifiers::shift(), Some('"'), idle),
            KeyAction::Handle(WireKey::Char('"'))
        );
        assert_eq!(
            map_vk_with_char(VK_OEM_PLUS, KeyModifiers::none(), Some(';'), idle),
            KeyAction::Handle(WireKey::Char(';'))
        );
        assert_eq!(
            map_vk_with_char(VK_OEM_1, KeyModifiers::none(), Some(':'), idle),
            KeyAction::Handle(WireKey::Char(':'))
        );
        assert_eq!(
            map_vk_with_char(VK_OEM_102, KeyModifiers::shift(), Some('_'), idle),
            KeyAction::Handle(WireKey::Char('_'))
        );
        // Candidate selection digits 1..9 must still take precedence over ToUnicode '1'..'9'!
        let selecting = KeyContext {
            ime_enabled: true,
            composing: true,
            selecting: true,
            has_selection: false,
        };
        assert_eq!(
            map_vk_with_char(VK_1, KeyModifiers::none(), Some('1'), selecting),
            KeyAction::Handle(WireKey::Select(0))
        );
        // ITfInputProcessorProfilesVtbl (21 slots) & ITfKeystrokeMgrVtbl (17 slots) & ITfContextVtbl (18 slots) ABI size check.
        assert_eq!(
            std::mem::size_of::<ITfInputProcessorProfilesVtbl>(),
            21 * std::mem::size_of::<*const c_void>()
        );
        assert_eq!(
            std::mem::size_of::<ITfKeystrokeMgrVtbl>(),
            17 * std::mem::size_of::<*const c_void>()
        );
        assert_eq!(
            std::mem::size_of::<ITfContextVtbl>(),
            18 * std::mem::size_of::<*const c_void>()
        );
        assert_eq!(
            std::mem::size_of::<ITfRangeVtbl>(),
            25 * std::mem::size_of::<*const c_void>()
        );
        assert_eq!(
            std::mem::size_of::<ITfCategoryMgrVtbl>(),
            16 * std::mem::size_of::<*const c_void>()
        );
        assert_eq!(CLSID_HALFCUT_TIP, LEGACY_CLSID_HALFCUT_TIP_V010);
        assert!(previous_halfcut_tip_clsids().contains(&tip_clsid_for_semver(0, 1, 9)));
        assert!(!previous_halfcut_tip_clsids().contains(&CLSID_HALFCUT_TIP));
        assert_eq!(
            map_vk_to_key(VK_F11, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::CommitAscii)
        );
        assert_eq!(
            map_vk_to_key(VK_F10, KeyModifiers::shift(), comp),
            KeyAction::Handle(WireKey::CommitAscii)
        );
        assert_eq!(
            map_vk_to_key(VK_RETURN, KeyModifiers::ctrl(), comp),
            KeyAction::Handle(WireKey::Enter)
        );
        assert_eq!(
            map_vk_to_key(VK_F11, KeyModifiers::none(), idle),
            KeyAction::PassThrough
        );
        // When Idle, Ctrl+J passes through to the host editor!
        assert_eq!(
            map_vk_to_key(b'J' as u16, KeyModifiers::ctrl(), idle),
            KeyAction::PassThrough
        );
    }

    #[test]
    fn test_ime_toggle_chords_and_test_key_down_consistency() {
        let mut ctrl = TsfTipController::new(42, MockTransport::new());

        assert!(is_ime_toggle(VK_KANJI, KeyModifiers::none()));
        assert!(is_ime_toggle(VK_OEM_3, KeyModifiers::alt()));
        assert!(is_ime_toggle(VK_SPACE, KeyModifiers::ctrl()));
        assert!(!is_ime_toggle(VK_SPACE, KeyModifiers::none()));

        assert!(!ctrl.on_test_key_down(VK_RETURN, KeyModifiers::none()));
        assert!(!ctrl.on_test_key_down(VK_BACK, KeyModifiers::none()));
        assert!(ctrl.on_test_key_down(VK_A, KeyModifiers::none()));
        assert!(!ctrl.on_test_key_down(b'C' as u16, KeyModifiers::ctrl()));

        ctrl.backend_mut().push_response(Ok(IpcResponse::Ack));
        assert!(ctrl.on_test_key_down(VK_SPACE, KeyModifiers::ctrl()));
        let (eat, actions) = ctrl.on_key_down(VK_SPACE, KeyModifiers::ctrl());
        assert!(eat);
        assert!(actions.is_empty());
        assert!(!ctrl.is_ime_enabled());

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
        mock.push_response(Ok(key_outcome(
            false,
            None,
            WireImeView {
                composing: true,
                selecting: false,
                raw_preedit: "k".to_owned(),
                display_preedit: "k".to_owned(),
                caret_pos: 1,
                ..WireImeView::default()
            },
        )));
        mock.push_response(Ok(key_outcome(
            false,
            None,
            WireImeView {
                composing: true,
                selecting: false,
                raw_preedit: "ka".to_owned(),
                display_preedit: "か".to_owned(),
                caret_pos: 1,
                ..WireImeView::default()
            },
        )));
        mock.push_response(Ok(key_outcome(
            false,
            None,
            WireImeView {
                composing: true,
                selecting: true,
                raw_preedit: "ka".to_owned(),
                display_preedit: "蚊".to_owned(),
                caret_pos: 1,
                candidates: vec!["蚊".to_owned(), "課".to_owned(), "火".to_owned()],
                selected_idx: 0,
                ..WireImeView::default()
            },
        )));
        mock.push_response(Ok(key_outcome(false, Some("課"), WireImeView::default())));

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
                    segments: Vec::new(),
                    focused_segment: 0,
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
                segments: Vec::new(),
                focused_segment: 0,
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
                    segments: Vec::new(),
                    focused_segment: 0,
                },
                TsfEditAction::UpdateCandidatePopup {
                    visible: true,
                    items: vec!["蚊".to_owned(), "課".to_owned(), "火".to_owned()],
                    annotations: Vec::new(),
                    selected: 0,
                    page_start: 0,
                    page_size: 9,
                    is_prediction: false,
                },
            ]
        );

        let (eat, a4) = ctrl.on_key_down(b'2' as u16, KeyModifiers::none());
        assert!(eat);
        assert!(!ctrl.is_composing());
        assert!(!ctrl.is_selecting());
        assert!(!ctrl.is_popup_visible());
        assert_eq!(ctrl.last_committed_text(), "課");
        assert_eq!(
            a4,
            vec![
                TsfEditAction::EndCompositionCommit {
                    text: "課".to_owned(),
                },
                TsfEditAction::UpdateCandidatePopup {
                    visible: false,
                    items: Vec::new(),
                    annotations: Vec::new(),
                    selected: 0,
                    page_start: 0,
                    page_size: 9,
                    is_prediction: false,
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
                caret_pos: 1,
                ..WireImeView::default()
            },
        )));

        let mut ctrl = TsfTipController::new(9, mock);
        let (eat, actions) = ctrl.on_key_down(VK_A, KeyModifiers::none());
        assert!(eat);
        assert_eq!(ctrl.backend().reconnect_count, 1);
        assert!(ctrl.is_composing());
        assert_eq!(actions.len(), 2);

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
    fn test_reg_script_generation_contains_clsid_and_all_win11_categories() {
        let script =
            generate_registration_reg_script(r"C:\Program Files\halfcut\halfcut_win_tsf.dll");
        assert!(script.starts_with("Windows Registry Editor Version 5.00\r\n"));
        let clsid = CLSID_HALFCUT_TIP.to_windows_guid_string();
        let profile = GUID_HALFCUT_PROFILE.to_windows_guid_string();

        assert!(script.contains(&format!(
            r"[HKEY_CURRENT_USER\Software\Classes\CLSID\{clsid}\InprocServer32]"
        )));
        assert!(script.contains(r#"@="C:\\Program Files\\halfcut\\halfcut_win_tsf.dll""#));
        assert!(script.contains(r#""ThreadingModel"="Apartment""#));
        assert!(script.contains(&format!(
            r"[HKEY_CURRENT_USER\Software\Microsoft\CTF\TIP\{clsid}\LanguageProfile\0x00000411\{profile}]"
        )));
        for cat in ALL_HALFCUT_TIP_CATEGORIES {
            assert!(script.contains(&cat.to_windows_guid_string()));
        }

        let hklm = generate_hklm_registration_reg_script(
            r"C:\Program Files\halfcut\tsf\0.1.0-a1b2c3d4\halfcut_win_tsf.dll",
        );
        assert!(hklm.contains("HKEY_LOCAL_MACHINE\\Software\\Classes\\CLSID"));
        assert!(hklm.contains(&GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT.to_windows_guid_string()));
        assert!(hklm.contains(&GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT.to_windows_guid_string()));

        let unreg = generate_unregistration_reg_script();
        assert!(unreg.contains(&format!(
            r"[-HKEY_LOCAL_MACHINE\Software\Microsoft\CTF\TIP\{clsid}]"
        )));
        assert!(unreg.contains(&format!(
            r"[-HKEY_CURRENT_USER\Software\Classes\CLSID\{clsid}]"
        )));
    }

    #[test]
    fn test_candidate_popup_layout_flips_above_bottom_edge_and_clamps_right() {
        let work = ScreenRect::new(0, 0, 1920, 1040);
        let items = vec![
            "日本語".to_string(),
            "にほんご".to_string(),
            "日本".to_string(),
        ];

        // Normal placement below caret
        let normal =
            CandidatePopupLayout::compute(ScreenRect::new(300, 200, 302, 224), work, &items, 1)
                .expect("layout");
        assert_eq!(normal.x, 300);
        assert_eq!(normal.y, 228);
        assert!(!normal.flipped_above_caret);
        assert_eq!(normal.selected, 1);
        assert_eq!(normal.formatted_rows[0], "1. 日本語");

        // Near bottom-right corner -> flips above caret and clamps right edge
        let flipped =
            CandidatePopupLayout::compute(ScreenRect::new(1880, 1000, 1882, 1024), work, &items, 0)
                .expect("layout");
        assert!(flipped.flipped_above_caret);
        assert!(flipped.y + flipped.height <= 1000);
        assert!(flipped.x + flipped.width <= 1920);
    }

    #[test]
    fn test_daemon_launcher_discovers_side_by_side_tsf_slot_layout() {
        let dll = Path::new("/opt/halfcut/tsf/0.1.0-deadbeef/halfcut_win_tsf.dll");
        let cands = candidate_daemon_paths(
            Some(dll),
            None,
            Some(Path::new("/home/user/AppData/Local")),
            Some(Path::new("/opt/ProgramFiles")),
        );
        let exe_name = if cfg!(windows) {
            "halfcutd.exe"
        } else {
            "halfcutd"
        };
        assert!(
            cands
                .iter()
                .any(|p| p == &Path::new("/opt/halfcut/bin").join(exe_name)),
            "expected grandparent bin/<exe> for side-by-side tsf/<slot>/ layout, got: {cands:?}"
        );
    }

    static COM_REFCOUNT_TEST_MUTEX: Mutex<()> = Mutex::new(());

    #[test]
    fn test_com_class_factory_create_instance_and_all_tearoff_interfaces() {
        let _guard = COM_REFCOUNT_TEST_MUTEX.lock().unwrap();
        let base_refs = active_dll_ref_count();
        let mut cf_ptr: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            dll_get_class_object_impl(&CLSID_HALFCUT_TIP, &IID_ICLASS_FACTORY, &mut cf_ptr)
        };
        assert_eq!(hr, S_OK);
        assert!(!cf_ptr.is_null());

        let cf_vtbl = unsafe { &**(cf_ptr as *const *const IClassFactoryVtbl) };
        let mut tip_ex_ptr: *mut c_void = ptr::null_mut();
        let hr_inst = unsafe {
            (cf_vtbl.create_instance)(
                cf_ptr,
                ptr::null_mut(),
                &IID_ITF_TEXT_INPUT_PROCESSOR_EX,
                &mut tip_ex_ptr,
            )
        };
        assert_eq!(hr_inst, S_OK);
        assert!(!tip_ex_ptr.is_null());

        // Query every TSF sink / provider tear-off interface and back to IUnknown!
        for iid in [
            IID_IUNKNOWN,
            IID_ITF_TEXT_INPUT_PROCESSOR,
            IID_ITF_KEY_EVENT_SINK,
            IID_ITF_THREAD_FOCUS_SINK,
            IID_ITF_COMPOSITION_SINK,
            IID_ITF_COMPARTMENT_EVENT_SINK,
            IID_ITF_DISPLAY_ATTRIBUTE_PROVIDER,
            IID_ITF_FUNCTION_PROVIDER,
            IID_ITF_FN_RECONVERSION,
        ] {
            let iface =
                unsafe { com_query_interface(tip_ex_ptr, &iid).expect("QI should succeed") };
            let back_unk =
                unsafe { com_query_interface(iface, &IID_IUNKNOWN).expect("QI back to IUnknown") };
            assert_eq!(back_unk, tip_ex_ptr);
            unsafe {
                com_release(back_unk);
                com_release(iface);
            }
        }

        unsafe {
            com_release(tip_ex_ptr);
            com_release(cf_ptr);
        }
        assert_eq!(active_dll_ref_count(), base_refs);
    }

    // Mock TSF Host Objects for End-to-End COM Typing -> Composition -> Commit Test
    #[derive(Default)]
    struct MockHostDoc {
        text_utf16: Vec<u16>,
        composition_started: u32,
        composition_ended: u32,
        advised_key_sink: Option<*mut c_void>,
        advised_focus_sink: Option<*mut c_void>,
        advised_comp_sink: Option<*mut c_void>,
        reentrant_set_focus_calls: u32,
        reentrant_comp_terminated_calls: u32,
        preserved_keys_registered: u32,
        preserved_keys_unregistered: u32,
    }

    unsafe impl Send for MockHostDoc {}

    #[repr(C)]
    struct FakeThreadMgr {
        vtbl: *const ITfThreadMgrVtbl,
        ks_vtbl: *const ITfKeystrokeMgrVtbl,
        src_vtbl: *const ITfSourceVtbl,
        dm_vtbl: *const ITfDocumentMgrVtbl,
        top_ctx: *mut ITfContext,
        doc: Arc<Mutex<MockHostDoc>>,
    }

    #[repr(C)]
    struct FakeContext {
        vtbl: *const ITfContextVtbl,
        ias_vtbl: *const ITfInsertAtSelectionVtbl,
        cc_vtbl: *const ITfContextCompositionVtbl,
        comp_vtbl: *const ITfCompositionVtbl,
        range_vtbl: *const ITfRangeVtbl,
        view_vtbl: *const ITfContextViewVtbl,
        doc: Arc<Mutex<MockHostDoc>>,
    }

    unsafe extern "system" fn noop_add_ref(_this: *mut c_void) -> ULONG {
        2
    }
    unsafe extern "system" fn noop_release(_this: *mut c_void) -> ULONG {
        1
    }

    unsafe extern "system" fn fake_tm_qi(
        this: *mut c_void,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        let tm = this as *mut FakeThreadMgr;
        let iid = unsafe { *riid };
        unsafe {
            if iid == IID_IUNKNOWN || iid == IID_ITF_THREAD_MGR {
                *ppv = tm as *mut c_void;
                S_OK
            } else if iid == IID_ITF_KEYSTROKE_MGR {
                *ppv = (&raw mut (*tm).ks_vtbl) as *mut c_void;
                S_OK
            } else if iid == IID_ITF_SOURCE {
                *ppv = (&raw mut (*tm).src_vtbl) as *mut c_void;
                S_OK
            } else {
                *ppv = ptr::null_mut();
                E_NOINTERFACE
            }
        }
    }

    unsafe extern "system" fn fake_tm_stub(_this: *mut c_void) -> HRESULT {
        S_OK
    }
    unsafe extern "system" fn fake_tm_act(_this: *mut c_void, _ptid: *mut TfClientId) -> HRESULT {
        S_OK
    }
    unsafe extern "system" fn fake_tm_focus(this: *mut c_void, ppdim: *mut *mut c_void) -> HRESULT {
        let tm = this as *mut FakeThreadMgr;
        unsafe {
            if (*tm).top_ctx.is_null() {
                *ppdim = ptr::null_mut();
                S_FALSE
            } else {
                *ppdim = (&raw mut (*tm).dm_vtbl) as *mut c_void;
                S_OK
            }
        }
    }

    unsafe extern "system" fn fake_dm_qi(
        this: *mut c_void,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        let iid = unsafe { *riid };
        unsafe {
            if iid == IID_IUNKNOWN || iid == IID_ITF_DOCUMENT_MGR {
                *ppv = this;
                S_OK
            } else {
                *ppv = ptr::null_mut();
                E_NOINTERFACE
            }
        }
    }

    unsafe extern "system" fn fake_dm_get_top(
        this: *mut c_void,
        ppic: *mut *mut ITfContext,
    ) -> HRESULT {
        let tm = unsafe {
            (this as *mut u8).sub(std::mem::offset_of!(FakeThreadMgr, dm_vtbl))
                as *mut FakeThreadMgr
        };
        unsafe {
            *ppic = (*tm).top_ctx;
        }
        S_OK
    }

    static FAKE_DM_VTBL: ITfDocumentMgrVtbl = ITfDocumentMgrVtbl {
        base: IUnknownVtbl {
            query_interface: fake_dm_qi,
            add_ref: noop_add_ref,
            release: noop_release,
        },
        create_context: ptr::null(),
        push: ptr::null(),
        pop: ptr::null(),
        get_top: fake_dm_get_top,
        get_base: ptr::null(),
        enum_contexts: ptr::null(),
    };

    unsafe extern "system" fn fake_ks_advise(
        this: *mut c_void,
        _tid: TfClientId,
        psink: *mut c_void,
        fg: BOOL,
    ) -> HRESULT {
        let tm = unsafe {
            (this as *mut u8).sub(std::mem::offset_of!(FakeThreadMgr, ks_vtbl))
                as *mut FakeThreadMgr
        };
        unsafe {
            let mut d = (*tm).doc.lock().unwrap();
            d.advised_key_sink = Some(psink);
            d.reentrant_set_focus_calls += 1;
        }
        // Reproduce real Windows `msctf.dll` behavior: `AdviseKeyEventSink` synchronously
        // invokes `ITfKeyEventSink::OnSetFocus(fForeground)` on the calling thread!
        if !psink.is_null() {
            let sink_vtbl = unsafe { &**(psink as *const *const ITfKeyEventSinkVtbl) };
            let _ = unsafe { (sink_vtbl.on_set_focus)(psink, fg) };
            let _ = unsafe { (sink_vtbl.on_set_focus)(psink, 0) };
            let _ = unsafe { (sink_vtbl.on_set_focus)(psink, 1) };
        }
        S_OK
    }

    unsafe extern "system" fn fake_ks_unadvise(_this: *mut c_void, _tid: TfClientId) -> HRESULT {
        S_OK
    }

    unsafe extern "system" fn fake_ks_preserve(
        this: *mut c_void,
        _tid: TfClientId,
        _rguid: *const Guid,
        _prekey: *const TF_PRESERVEDKEY,
        _pch_desc: *const u16,
        _cch_desc: ULONG,
    ) -> HRESULT {
        let tm = unsafe {
            (this as *mut u8).sub(std::mem::offset_of!(FakeThreadMgr, ks_vtbl))
                as *mut FakeThreadMgr
        };
        unsafe {
            (*tm).doc.lock().unwrap().preserved_keys_registered += 1;
        }
        S_OK
    }

    unsafe extern "system" fn fake_ks_unpreserve(
        this: *mut c_void,
        _rguid: *const Guid,
        _pprekey: *const TF_PRESERVEDKEY,
    ) -> HRESULT {
        let tm = unsafe {
            (this as *mut u8).sub(std::mem::offset_of!(FakeThreadMgr, ks_vtbl))
                as *mut FakeThreadMgr
        };
        unsafe {
            (*tm).doc.lock().unwrap().preserved_keys_unregistered += 1;
        }
        S_OK
    }

    unsafe extern "system" fn fake_src_advise(
        this: *mut c_void,
        _riid: *const Guid,
        punk: *mut c_void,
        pdw_cookie: *mut DWORD,
    ) -> HRESULT {
        let tm = unsafe {
            (this as *mut u8).sub(std::mem::offset_of!(FakeThreadMgr, src_vtbl))
                as *mut FakeThreadMgr
        };
        unsafe {
            (*tm).doc.lock().unwrap().advised_focus_sink = Some(punk);
            *pdw_cookie = 77;
        }
        S_OK
    }

    unsafe extern "system" fn fake_src_unadvise(_this: *mut c_void, _cookie: DWORD) -> HRESULT {
        S_OK
    }

    unsafe extern "system" fn fake_ctx_qi(
        this: *mut c_void,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        let ctx = this as *mut FakeContext;
        let iid = unsafe { *riid };
        unsafe {
            if iid == IID_IUNKNOWN || iid == IID_ITF_CONTEXT {
                *ppv = ctx as *mut c_void;
                S_OK
            } else if iid == IID_ITF_INSERT_AT_SELECTION {
                *ppv = (&raw mut (*ctx).ias_vtbl) as *mut c_void;
                S_OK
            } else if iid == IID_ITF_CONTEXT_COMPOSITION {
                *ppv = (&raw mut (*ctx).cc_vtbl) as *mut c_void;
                S_OK
            } else {
                *ppv = ptr::null_mut();
                E_NOINTERFACE
            }
        }
    }

    unsafe extern "system" fn fake_ctx_req_edit(
        _this: *mut c_void,
        _tid: TfClientId,
        pes: *mut c_void,
        _flags: DWORD,
        phr: *mut HRESULT,
    ) -> HRESULT {
        let es_vtbl = unsafe { &**(pes as *const *const ITfEditSessionVtbl) };
        let hr = unsafe { (es_vtbl.do_edit_session)(pes, 0xCAFE) };
        unsafe {
            *phr = hr;
        }
        S_OK
    }

    unsafe extern "system" fn fake_ctx_set_sel(
        _this: *mut c_void,
        _ec: TfEditCookie,
        _cnt: ULONG,
        _sel: *const TF_SELECTION,
    ) -> HRESULT {
        S_OK
    }

    unsafe extern "system" fn fake_ctx_get_view(
        this: *mut c_void,
        pp_view: *mut *mut ITfContextView,
    ) -> HRESULT {
        let ctx = this as *mut FakeContext;
        unsafe {
            *pp_view = (&raw mut (*ctx).view_vtbl) as *mut ITfContextView;
        }
        S_OK
    }

    unsafe extern "system" fn fake_ias_insert(
        this: *mut c_void,
        _ec: TfEditCookie,
        flags: DWORD,
        pch: *const u16,
        cch: i32,
        pp_range: *mut *mut ITfRange,
    ) -> HRESULT {
        let ctx = unsafe {
            (this as *mut u8).sub(std::mem::offset_of!(FakeContext, ias_vtbl)) as *mut FakeContext
        };
        if (flags & TF_IAS_QUERYONLY) == 0 && !pch.is_null() && cch > 0 {
            let slice = unsafe { std::slice::from_raw_parts(pch, cch as usize) };
            unsafe { (*ctx).doc.lock().unwrap().text_utf16 = slice.to_vec() };
        }
        unsafe {
            *pp_range = (&raw mut (*ctx).range_vtbl) as *mut ITfRange;
        }
        S_OK
    }

    unsafe extern "system" fn fake_cc_start(
        this: *mut c_void,
        _ec: TfEditCookie,
        _range: *mut ITfRange,
        sink: *mut c_void,
        pp_comp: *mut *mut ITfComposition,
    ) -> HRESULT {
        let ctx = unsafe {
            (this as *mut u8).sub(std::mem::offset_of!(FakeContext, cc_vtbl)) as *mut FakeContext
        };
        unsafe {
            let mut d = (*ctx).doc.lock().unwrap();
            d.composition_started += 1;
            d.advised_comp_sink = if sink.is_null() { None } else { Some(sink) };
            *pp_comp = (&raw mut (*ctx).comp_vtbl) as *mut ITfComposition;
        }
        S_OK
    }

    unsafe extern "system" fn fake_comp_get_range(
        this: *mut c_void,
        pp_range: *mut *mut ITfRange,
    ) -> HRESULT {
        let ctx = unsafe {
            (this as *mut u8).sub(std::mem::offset_of!(FakeContext, comp_vtbl)) as *mut FakeContext
        };
        unsafe {
            *pp_range = (&raw mut (*ctx).range_vtbl) as *mut ITfRange;
        }
        S_OK
    }

    unsafe extern "system" fn fake_comp_end(this: *mut c_void, ec: TfEditCookie) -> HRESULT {
        let ctx = unsafe {
            (this as *mut u8).sub(std::mem::offset_of!(FakeContext, comp_vtbl)) as *mut FakeContext
        };
        let sink = unsafe {
            let mut d = (*ctx).doc.lock().unwrap();
            d.composition_ended += 1;
            d.reentrant_comp_terminated_calls += 1;
            d.advised_comp_sink.take()
        };
        // Reproduce real Windows `msctf.dll` behavior: `EndComposition` can synchronously
        // invoke `ITfCompositionSink::OnCompositionTerminated` on the calling thread!
        if let Some(comp_sink) = sink {
            let sink_vtbl = unsafe { &**(comp_sink as *const *const ITfCompositionSinkVtbl) };
            let _ = unsafe {
                (sink_vtbl.on_composition_terminated)(comp_sink, ec, this as *mut ITfComposition)
            };
        }
        S_OK
    }

    unsafe extern "system" fn fake_range_set_text(
        this: *mut c_void,
        _ec: TfEditCookie,
        _flags: DWORD,
        pch: *const u16,
        cch: i32,
    ) -> HRESULT {
        let ctx = unsafe {
            (this as *mut u8).sub(std::mem::offset_of!(FakeContext, range_vtbl)) as *mut FakeContext
        };
        let slice = if pch.is_null() || cch <= 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(pch, cch as usize) }
        };
        unsafe {
            (*ctx).doc.lock().unwrap().text_utf16 = slice.to_vec();
        }
        S_OK
    }

    unsafe extern "system" fn fake_range_collapse(
        _this: *mut c_void,
        _ec: TfEditCookie,
        _pos: u32,
    ) -> HRESULT {
        S_OK
    }

    unsafe extern "system" fn fake_range_clone(
        this: *mut c_void,
        pp_clone: *mut *mut ITfRange,
    ) -> HRESULT {
        unsafe {
            *pp_clone = this as *mut ITfRange;
        }
        S_OK
    }

    unsafe extern "system" fn fake_view_get_ext(
        _this: *mut c_void,
        _ec: TfEditCookie,
        _range: *mut ITfRange,
        prc: *mut TsfRect,
        pf_clipped: *mut BOOL,
    ) -> HRESULT {
        unsafe {
            *prc = TsfRect {
                left: 420,
                top: 300,
                right: 460,
                bottom: 324,
            };
            *pf_clipped = 0;
        }
        S_OK
    }

    unsafe extern "system" fn fake_ctx_get_sel(
        _this: *mut c_void,
        _ec: TfEditCookie,
        _ul_index: ULONG,
        _ul_count: ULONG,
        _p_selection: *mut TF_SELECTION,
        pc_fetched: *mut ULONG,
    ) -> HRESULT {
        if !pc_fetched.is_null() {
            unsafe { *pc_fetched = 0 };
        }
        S_FALSE
    }

    unsafe extern "system" fn stub_get_prop(
        _this: *mut c_void,
        _guid: *const Guid,
        pp: *mut *mut ITfProperty,
    ) -> HRESULT {
        if !pp.is_null() {
            unsafe { *pp = ptr::null_mut() };
        }
        E_NOINTERFACE
    }

    unsafe extern "system" fn stub_get_app_prop(
        _this: *mut c_void,
        _guid: *const Guid,
        pp: *mut *mut ITfReadOnlyProperty,
    ) -> HRESULT {
        if !pp.is_null() {
            unsafe { *pp = ptr::null_mut() };
        }
        E_NOINTERFACE
    }

    unsafe extern "system" fn fake_ctx_get_status(
        _this: *mut c_void,
        pdcs: *mut TS_STATUS,
    ) -> HRESULT {
        if !pdcs.is_null() {
            unsafe { *pdcs = TS_STATUS::default() };
        }
        S_OK
    }

    unsafe extern "system" fn fake_range_get_text(
        this: *mut c_void,
        _ec: TfEditCookie,
        _flags: DWORD,
        pch_text: *mut u16,
        cch_max: ULONG,
        pcch: *mut ULONG,
    ) -> HRESULT {
        let ctx = unsafe {
            (this as *mut u8).sub(std::mem::offset_of!(FakeContext, range_vtbl)) as *mut FakeContext
        };
        let doc = unsafe { (*ctx).doc.lock().unwrap() };
        let n = doc.text_utf16.len().min(cch_max as usize);
        if !pch_text.is_null() && n > 0 {
            unsafe {
                ptr::copy_nonoverlapping(doc.text_utf16.as_ptr(), pch_text, n);
            }
        }
        if !pcch.is_null() {
            unsafe { *pcch = n as ULONG };
        }
        S_OK
    }

    unsafe extern "system" fn fake_range_shift(
        _this: *mut c_void,
        _ec: TfEditCookie,
        cch_req: i32,
        pcch: *mut i32,
        _p_halt: *const c_void,
    ) -> HRESULT {
        if !pcch.is_null() {
            unsafe { *pcch = cch_req };
        }
        S_OK
    }

    #[test]
    fn test_end_to_end_tsf_com_typing_preedit_popup_and_commit_into_host_document() {
        let _guard = COM_REFCOUNT_TEST_MUTEX.lock().unwrap();
        static FAKE_TM_VTBL: ITfThreadMgrVtbl = ITfThreadMgrVtbl {
            base: IUnknownVtbl {
                query_interface: fake_tm_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            activate: fake_tm_act,
            deactivate: fake_tm_stub,
            create_document_mgr: ptr::null(),
            enum_document_mgrs: ptr::null(),
            get_focus: fake_tm_focus,
            set_focus: ptr::null(),
            associate_focus: ptr::null(),
            is_thread_focus: ptr::null(),
            get_function_provider: ptr::null(),
            enum_function_providers: ptr::null(),
            get_global_compartment: ptr::null(),
        };
        static FAKE_KS_VTBL: ITfKeystrokeMgrVtbl = ITfKeystrokeMgrVtbl {
            base: IUnknownVtbl {
                query_interface: fake_tm_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            advise_key_event_sink: fake_ks_advise,
            unadvise_key_event_sink: fake_ks_unadvise,
            _unused_mid: [ptr::null(); 7],
            preserve_key: fake_ks_preserve,
            unpreserve_key: fake_ks_unpreserve,
            _unused_tail: [ptr::null(); 3],
        };
        static FAKE_SRC_VTBL: ITfSourceVtbl = ITfSourceVtbl {
            base: IUnknownVtbl {
                query_interface: fake_tm_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            advise_sink: fake_src_advise,
            unadvise_sink: fake_src_unadvise,
        };
        static FAKE_CTX_VTBL: ITfContextVtbl = ITfContextVtbl {
            base: IUnknownVtbl {
                query_interface: fake_ctx_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            request_edit_session: fake_ctx_req_edit,
            in_write_session: ptr::null(),
            get_selection: fake_ctx_get_sel,
            set_selection: fake_ctx_set_sel,
            get_start: ptr::null(),
            get_end: ptr::null(),
            get_active_view: fake_ctx_get_view,
            enum_views: ptr::null(),
            get_status: fake_ctx_get_status,
            get_property: stub_get_prop,
            get_app_property: stub_get_app_prop,
            track_properties: ptr::null(),
            enum_properties: ptr::null(),
            get_document_mgr: ptr::null(),
            create_range_backup: ptr::null(),
        };
        static FAKE_IAS_VTBL: ITfInsertAtSelectionVtbl = ITfInsertAtSelectionVtbl {
            base: IUnknownVtbl {
                query_interface: fake_ctx_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            insert_text_at_selection: fake_ias_insert,
        };
        static FAKE_CC_VTBL: ITfContextCompositionVtbl = ITfContextCompositionVtbl {
            base: IUnknownVtbl {
                query_interface: fake_ctx_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            start_composition: fake_cc_start,
            enum_compositions: ptr::null(),
            find_composition: ptr::null(),
            take_ownership: ptr::null(),
        };
        static FAKE_COMP_VTBL: ITfCompositionVtbl = ITfCompositionVtbl {
            base: IUnknownVtbl {
                query_interface: fake_ctx_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            get_range: fake_comp_get_range,
            shift_start: ptr::null(),
            shift_end: ptr::null(),
            end_composition: fake_comp_end,
        };
        static FAKE_RANGE_VTBL: ITfRangeVtbl = ITfRangeVtbl {
            base: IUnknownVtbl {
                query_interface: fake_ctx_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            get_text: fake_range_get_text,
            set_text: fake_range_set_text,
            get_formatted_text: ptr::null(),
            get_embedded: ptr::null(),
            insert_embedded: ptr::null(),
            shift_start: fake_range_shift,
            shift_end: fake_range_shift,
            shift_start_to_range: ptr::null(),
            shift_end_to_range: ptr::null(),
            shift_start_region: ptr::null(),
            shift_end_region: ptr::null(),
            is_empty: ptr::null(),
            collapse: fake_range_collapse,
            is_equal_start: ptr::null(),
            is_equal_end: ptr::null(),
            compare_start: ptr::null(),
            compare_end: ptr::null(),
            adjust_for_insert: ptr::null(),
            get_gravity: ptr::null(),
            set_gravity: ptr::null(),
            clone_range: fake_range_clone,
            get_context: ptr::null(),
        };
        static FAKE_VIEW_VTBL: ITfContextViewVtbl = ITfContextViewVtbl {
            base: IUnknownVtbl {
                query_interface: fake_ctx_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            get_range_from_point: ptr::null(),
            get_text_ext: fake_view_get_ext,
            get_screen_ext: ptr::null(),
            get_wnd: ptr::null(),
        };

        let mut mock = MockTransport::new();
        // 1. Key 'n' -> composing "n"
        mock.push_response(Ok(key_outcome(
            false,
            None,
            WireImeView {
                composing: true,
                selecting: false,
                raw_preedit: "nhng".to_owned(),
                display_preedit: "日本語".to_owned(),
                caret_pos: 3,
                ..WireImeView::default()
            },
        )));
        // 2. Space -> selecting candidates ["日本語", "にほんご"]
        mock.push_response(Ok(key_outcome(
            false,
            None,
            WireImeView {
                composing: true,
                selecting: true,
                raw_preedit: "nhng".to_owned(),
                display_preedit: "日本語".to_owned(),
                caret_pos: 3,
                candidates: vec!["日本語".to_owned(), "にほんご".to_owned()],
                selected_idx: 0,
                ..WireImeView::default()
            },
        )));
        // 3. OnPreservedKey(GUID_PRESERVED_KEY_F10) -> half-width ASCII "nhng"
        mock.push_response(Ok(key_outcome(
            false,
            None,
            WireImeView {
                composing: true,
                selecting: false,
                raw_preedit: "nhng".to_owned(),
                display_preedit: "nhng".to_owned(),
                caret_pos: 4,
                ..WireImeView::default()
            },
        )));
        // 4. Return -> commit "nhng"
        mock.push_response(Ok(key_outcome(false, Some("nhng"), WireImeView::default())));
        // 5. Deactivate ResetPreedit Ack
        mock.push_response(Ok(IpcResponse::Ack));

        let doc = Arc::new(Mutex::new(MockHostDoc::default()));
        let mut ctx = FakeContext {
            vtbl: &FAKE_CTX_VTBL,
            ias_vtbl: &FAKE_IAS_VTBL,
            cc_vtbl: &FAKE_CC_VTBL,
            comp_vtbl: &FAKE_COMP_VTBL,
            range_vtbl: &FAKE_RANGE_VTBL,
            view_vtbl: &FAKE_VIEW_VTBL,
            doc: Arc::clone(&doc),
        };
        let mut tm = FakeThreadMgr {
            vtbl: &FAKE_TM_VTBL,
            ks_vtbl: &FAKE_KS_VTBL,
            src_vtbl: &FAKE_SRC_VTBL,
            dm_vtbl: &FAKE_DM_VTBL,
            top_ctx: (&raw mut ctx) as *mut ITfContext,
            doc: Arc::clone(&doc),
        };

        let tip = HalfcutTipService::new_boxed_with_backend(Box::new(mock));
        let tip_vtbl = unsafe { &**(tip as *const *const ITfTextInputProcessorExVtbl) };

        // ActivateEx
        let hr_act = unsafe {
            (tip_vtbl.activate_ex)(
                tip as *mut c_void,
                (&raw mut tm) as *mut ITfThreadMgr,
                11,
                0,
            )
        };
        assert_eq!(hr_act, S_OK);
        let key_sink = doc
            .lock()
            .unwrap()
            .advised_key_sink
            .expect("ITfKeyEventSink should be advised");
        let ks_vtbl = unsafe { &**(key_sink as *const *const ITfKeyEventSinkVtbl) };

        // OnTestKeyDown('N')
        let mut eaten: BOOL = 0;
        assert_eq!(
            unsafe {
                (ks_vtbl.on_test_key_down)(
                    key_sink,
                    (&raw mut ctx) as *mut ITfContext,
                    b'N' as usize,
                    0,
                    &mut eaten,
                )
            },
            S_OK
        );
        assert_eq!(eaten, 1);

        // OnKeyDown('N') -> starts composition and writes UTF-16 preedit "日本語"
        assert_eq!(
            unsafe {
                (ks_vtbl.on_key_down)(
                    key_sink,
                    (&raw mut ctx) as *mut ITfContext,
                    b'N' as usize,
                    0,
                    &mut eaten,
                )
            },
            S_OK
        );
        assert_eq!(eaten, 1);
        assert_eq!(
            String::from_utf16_lossy(&doc.lock().unwrap().text_utf16),
            "日本語"
        );
        assert_eq!(doc.lock().unwrap().composition_started, 1);

        // OnKeyDown(VK_SPACE) -> shows candidate popup positioned at caret (420, 328)
        assert_eq!(
            unsafe {
                (ks_vtbl.on_key_down)(
                    key_sink,
                    (&raw mut ctx) as *mut ITfContext,
                    VK_SPACE as usize,
                    0,
                    &mut eaten,
                )
            },
            S_OK
        );
        let layout = unsafe { (*tip).last_popup_layout().expect("popup layout active") };
        assert_eq!(layout.x, 420);
        assert_eq!(layout.y, 328);
        assert_eq!(layout.formatted_rows, vec!["1. 日本語", "2. にほんご"]);
        assert_eq!(
            doc.lock().unwrap().preserved_keys_registered,
            PRESERVED_KEY_COUNT
        );

        // OnPreservedKey(GUID_PRESERVED_KEY_F10) with null `pic` -> resolves focused DocumentMgr::GetTop
        // and delivers WM_SYSKEYDOWN VK_F10 converting preedit to "nhng"!
        assert_eq!(
            unsafe {
                (ks_vtbl.on_preserved_key)(
                    key_sink,
                    ptr::null_mut(),
                    &GUID_PRESERVED_KEY_F10,
                    &mut eaten,
                )
            },
            S_OK
        );
        assert_eq!(eaten, 1);
        assert_eq!(
            String::from_utf16_lossy(&doc.lock().unwrap().text_utf16),
            "nhng"
        );

        // OnKeyDown(VK_RETURN) -> commits "nhng", hides popup, ends composition
        assert_eq!(
            unsafe {
                (ks_vtbl.on_key_down)(
                    key_sink,
                    (&raw mut ctx) as *mut ITfContext,
                    VK_RETURN as usize,
                    0,
                    &mut eaten,
                )
            },
            S_OK
        );
        assert!(unsafe { (*tip).last_popup_layout().is_none() });
        assert_eq!(
            String::from_utf16_lossy(&doc.lock().unwrap().text_utf16),
            "nhng"
        );
        assert_eq!(doc.lock().unwrap().composition_ended, 1);

        // When Idle (!composing), OnPreservedKey(GUID_PRESERVED_KEY_F10) sets eaten = 0!
        assert_eq!(
            unsafe {
                (ks_vtbl.on_preserved_key)(
                    key_sink,
                    (&raw mut ctx) as *mut ITfContext,
                    &GUID_PRESERVED_KEY_F10,
                    &mut eaten,
                )
            },
            S_OK
        );
        assert_eq!(eaten, 0);
        assert_eq!(doc.lock().unwrap().reentrant_set_focus_calls, 1);
        assert_eq!(doc.lock().unwrap().reentrant_comp_terminated_calls, 1);

        // Idle focus kill must NOT deadlock or send redundant IPC traffic
        let focus_sink = doc
            .lock()
            .unwrap()
            .advised_focus_sink
            .expect("ITfThreadFocusSink should be advised");
        let fs_vtbl = unsafe { &**(focus_sink as *const *const ITfThreadFocusSinkVtbl) };
        assert_eq!(unsafe { (fs_vtbl.on_kill_thread_focus)(focus_sink) }, S_OK);

        // Deactivate & Release
        assert_eq!(
            unsafe { (tip_vtbl.base.deactivate)(tip as *mut c_void) },
            S_OK
        );
        assert_eq!(
            doc.lock().unwrap().preserved_keys_unregistered,
            PRESERVED_KEY_COUNT
        );
        unsafe {
            com_release(tip as *mut c_void);
        }
    }

    #[test]
    fn test_controller_teach_popup_begin_submit_and_cancel_restore() {
        let mut mock = MockTransport::new();
        mock.push_response(Ok(IpcResponse::KeyOutcome {
            pass_through: false,
            committed: None,
            view: WireImeView {
                composing: true,
                selecting: false,
                raw_preedit: "garoa".to_string(),
                display_preedit: "ガロア".to_string(),
                caret_pos: 3,
                candidates: vec!["ガロア".to_string()],
                selected_idx: 0,
                ..WireImeView::default()
            },
        }));
        mock.push_response(Ok(IpcResponse::Ack));
        mock.push_response(Ok(IpcResponse::Ack));
        mock.push_response(Ok(IpcResponse::KeyOutcome {
            pass_through: false,
            committed: None,
            view: WireImeView {
                composing: true,
                selecting: false,
                raw_preedit: "kawakami".to_string(),
                display_preedit: "川神".to_string(),
                caret_pos: 2,
                candidates: vec!["川神".to_string()],
                selected_idx: 0,
                ..WireImeView::default()
            },
        }));
        mock.push_response(Ok(IpcResponse::Ack));
        mock.push_response(Ok(IpcResponse::KeyOutcome {
            pass_through: false,
            committed: None,
            view: WireImeView {
                composing: true,
                selecting: false,
                raw_preedit: "kawakami".to_string(),
                display_preedit: "川神".to_string(),
                caret_pos: 2,
                candidates: vec!["川神".to_string()],
                selected_idx: 0,
                ..WireImeView::default()
            },
        }));

        let mut ctrl = TsfTipController::new(99, mock);
        let (eat, _) = ctrl.on_key_down_with_char(b'A' as u16, KeyModifiers::none(), Some('a'));
        assert!(eat);
        assert!(ctrl.is_composing());
        assert_eq!(ctrl.last_raw_preedit(), "garoa");

        let (snap, cleanup) = ctrl.begin_teach_popup().expect("should capture snapshot");
        assert_eq!(snap.raw_keys, "garoa");
        assert_eq!(snap.initial_surface, "ガロア");
        assert_eq!(cleanup, vec![TsfEditAction::CancelComposition]);
        assert!(!ctrl.is_composing());

        let submit_cleanup = ctrl.complete_teach_submit(&snap.raw_keys, "Galois");
        assert!(submit_cleanup.is_empty());

        let _ = ctrl.on_key_down_with_char(b'K' as u16, KeyModifiers::none(), Some('k'));
        let (snap2, _) = ctrl
            .begin_teach_popup()
            .expect("should capture second snapshot");
        assert_eq!(snap2.raw_keys, "kawakami");
        let restore_actions = ctrl.cancel_teach_restore(&snap2.raw_keys);
        assert!(ctrl.is_composing());
        assert_eq!(ctrl.last_display_preedit(), "川神");
        assert_eq!(
            restore_actions,
            vec![
                TsfEditAction::StartComposition,
                TsfEditAction::UpdateCompositionText {
                    text: "川神".to_string(),
                    selection_range: TextRange { start: 2, end: 2 },
                    segments: Vec::new(),
                    focused_segment: 0,
                },
            ]
        );

        let recorded = &ctrl.backend().recorded;
        assert!(recorded.contains(&IpcRequest::TeachCommit {
            raw_keys: "garoa".to_string(),
            committed_text: "Galois".to_string(),
        }));
        assert!(recorded.contains(&IpcRequest::RestorePreedit {
            client_id: 99,
            raw_keys: "kawakami".to_string(),
        }));
    }

    #[test]
    fn test_win_key_guard_composing_nav_numpad_jis_kana_presets_and_excluded_apps() {
        let idle = KeyContext {
            ime_enabled: true,
            composing: false,
            selecting: false,
            has_selection: false,
        };
        let comp = KeyContext {
            ime_enabled: true,
            composing: true,
            selecting: false,
            has_selection: false,
        };
        let sel = KeyContext {
            ime_enabled: true,
            composing: true,
            selecting: true,
            has_selection: false,
        };

        // Win key unconditionally passes through
        assert_eq!(
            map_vk_to_key(VK_SPACE, KeyModifiers::win(), comp),
            KeyAction::PassThrough
        );
        assert_eq!(
            map_vk_to_key(VK_A, KeyModifiers::win(), idle),
            KeyAction::PassThrough
        );
        assert_eq!(
            map_vk_to_key(VK_KANJI, KeyModifiers::win(), comp),
            KeyAction::PassThrough
        );
        assert!(!is_ime_toggle(VK_SPACE, KeyModifiers::win()));
        assert!(!is_ime_toggle(VK_KANJI, KeyModifiers::win()));

        // Navigation & editing keys during composing must be consumed (never PassThrough)
        assert_eq!(
            map_vk_to_key(VK_LEFT, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::Left)
        );
        assert_eq!(
            map_vk_to_key(VK_LEFT, KeyModifiers::shift(), comp),
            KeyAction::Handle(WireKey::ShiftLeft)
        );
        assert_eq!(
            map_vk_to_key(VK_RIGHT, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::Right)
        );
        assert_eq!(
            map_vk_to_key(VK_RIGHT, KeyModifiers::shift(), comp),
            KeyAction::Handle(WireKey::ShiftRight)
        );
        assert_eq!(
            map_vk_to_key(VK_HOME, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::Home)
        );
        assert_eq!(
            map_vk_to_key(VK_END, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::End)
        );
        assert_eq!(
            map_vk_to_key(VK_DELETE, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::Delete)
        );
        assert_eq!(
            map_vk_to_key(VK_DELETE, KeyModifiers::ctrl(), sel),
            KeyAction::Handle(WireKey::DeleteHistory)
        );
        assert_eq!(
            map_vk_to_key(VK_PRIOR, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::PageUp)
        );
        assert_eq!(
            map_vk_to_key(VK_NEXT, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::PageDown)
        );
        assert_eq!(
            map_vk_to_key(VK_UP, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::Up)
        );
        assert_eq!(
            map_vk_to_key(VK_UP, KeyModifiers::none(), sel),
            KeyAction::Handle(WireKey::Up)
        );
        assert_eq!(
            map_vk_to_key(VK_DOWN, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::Down)
        );
        assert_eq!(
            map_vk_to_key(VK_DOWN, KeyModifiers::ctrl(), sel),
            KeyAction::Handle(WireKey::PartialCommit)
        );

        // Numpad keys
        assert_eq!(
            map_vk_to_key(VK_NUMPAD0, KeyModifiers::none(), idle),
            KeyAction::Handle(WireKey::Char('0'))
        );
        assert_eq!(
            map_vk_to_key(VK_NUMPAD3, KeyModifiers::none(), comp),
            KeyAction::Handle(WireKey::Char('3'))
        );
        assert_eq!(
            map_vk_to_key(VK_NUMPAD3, KeyModifiers::none(), sel),
            KeyAction::Handle(WireKey::Select(2))
        );
        assert_eq!(
            map_vk_to_key(VK_NUMPAD9, KeyModifiers::none(), sel),
            KeyAction::Handle(WireKey::Select(8))
        );
        assert_eq!(
            map_vk_to_key(VK_MULTIPLY, KeyModifiers::none(), idle),
            KeyAction::Handle(WireKey::Char('*'))
        );
        assert_eq!(
            map_vk_to_key(VK_ADD, KeyModifiers::none(), idle),
            KeyAction::Handle(WireKey::Char('+'))
        );
        assert_eq!(
            map_vk_to_key(VK_SUBTRACT, KeyModifiers::none(), idle),
            KeyAction::Handle(WireKey::Char('-'))
        );
        assert_eq!(
            map_vk_to_key(VK_DECIMAL, KeyModifiers::none(), idle),
            KeyAction::Handle(WireKey::Char('.'))
        );
        assert_eq!(
            map_vk_to_key(VK_DIVIDE, KeyModifiers::none(), idle),
            KeyAction::Handle(WireKey::Char('/'))
        );

        // Idle Ctrl+Backspace -> UndoCommit
        assert_eq!(
            map_vk_to_key(VK_BACK, KeyModifiers::ctrl(), idle),
            KeyAction::Handle(WireKey::UndoCommit)
        );

        // Idle VK_CONVERT with selection -> Reconvert
        let idle_sel = KeyContext {
            has_selection: true,
            ..idle
        };
        assert_eq!(
            map_vk_to_key(VK_CONVERT, KeyModifiers::none(), idle_sel),
            KeyAction::Reconvert
        );
        assert_eq!(
            map_vk_to_key(VK_CONVERT, KeyModifiers::none(), idle),
            KeyAction::SetImeEnabled(true)
        );

        // Full-width space when idle
        let full_space_cfg = WireImeConfig {
            space_width: WireSpaceWidth::Full,
            ..WireImeConfig::default()
        };
        assert_eq!(
            map_vk_with_config(VK_SPACE, KeyModifiers::none(), None, idle, &full_space_cfg),
            KeyAction::InsertLiteral('\u{3000}')
        );

        // JIS Kana input method
        let kana_cfg = WireImeConfig {
            input_method: WireInputMethod::JisKana,
            ..WireImeConfig::default()
        };
        assert_eq!(
            map_vk_with_config(VK_1, KeyModifiers::none(), None, idle, &kana_cfg),
            KeyAction::Handle(WireKey::KanaChar('ぬ'))
        );
        assert_eq!(
            map_vk_with_config(VK_A, KeyModifiers::none(), None, comp, &kana_cfg),
            KeyAction::Handle(WireKey::KanaChar('ち'))
        );
        // Selection digits 1..=9 still win in JIS Kana mode!
        assert_eq!(
            map_vk_with_config(VK_1, KeyModifiers::none(), None, sel, &kana_cfg),
            KeyAction::Handle(WireKey::Select(0))
        );

        // Keymap presets
        let atok_cfg = WireImeConfig {
            keymap_preset: WireKeymapPreset::Atok,
            ..WireImeConfig::default()
        };
        assert_eq!(
            map_vk_with_config(b'S' as u16, KeyModifiers::ctrl(), None, comp, &atok_cfg),
            KeyAction::Handle(WireKey::Left)
        );
        let msime_cfg = WireImeConfig {
            keymap_preset: WireKeymapPreset::MsIme,
            ..WireImeConfig::default()
        };
        assert_eq!(
            map_vk_with_config(b'Z' as u16, KeyModifiers::ctrl(), None, comp, &msime_cfg),
            KeyAction::Handle(WireKey::Escape)
        );

        // Excluded apps matching
        let excluded = vec!["KeePassXC.exe".to_owned(), "1Password".to_owned()];
        assert!(is_excluded_app(
            r"C:\Program Files\KeePassXC\keepassxc.exe",
            &excluded
        ));
        assert!(is_excluded_app("1password.exe", &excluded));
        assert!(!is_excluded_app("notepad.exe", &excluded));
    }

    #[test]
    fn test_process_unique_client_id_and_undo_commit_and_reconvert_controller() {
        let id1 = next_client_id();
        let id2 = next_client_id();
        assert_ne!(id1, id2);
        assert_eq!((id1 >> 32) as u32, std::process::id());
        assert_eq!((id2 >> 32) as u32, std::process::id());

        let mock = MockTransport::new();
        let mut ctrl = TsfTipController::new(id1, mock);

        // Idle Ctrl+Backspace without prior commit -> PassThrough!
        assert!(!ctrl.on_test_key_down(VK_BACK, KeyModifiers::ctrl()));
        let (eat, actions) = ctrl.on_key_down(VK_BACK, KeyModifiers::ctrl());
        assert!(!eat);
        assert!(actions.is_empty());

        // Commit "東京", then UndoCommit restores composition and emits DeleteBeforeCaretIfMatches
        ctrl.backend_mut().push_response(Ok(key_outcome(
            false,
            Some("東京"),
            WireImeView::default(),
        )));
        let (eat, _) = ctrl.on_key_down(VK_A, KeyModifiers::none());
        assert!(eat);
        assert_eq!(ctrl.last_committed_text(), "東京");
        assert!(ctrl.on_test_key_down(VK_BACK, KeyModifiers::ctrl()));

        ctrl.backend_mut().push_response(Ok(key_outcome(
            false,
            None,
            WireImeView {
                composing: true,
                selecting: true,
                raw_preedit: "toukyou".to_owned(),
                display_preedit: "東京".to_owned(),
                caret_pos: 2,
                candidates: vec!["東京".to_owned(), "とうきょう".to_owned()],
                candidate_annotations: vec!["[地名]".to_owned(), "".to_owned()],
                selected_idx: 0,
                segments: vec![WireSegment {
                    display: "東京".to_owned(),
                    reading: "とうきょう".to_owned(),
                }],
                focused_segment: 0,
                is_prediction: false,
            },
        )));
        let (eat, undo_actions) = ctrl.on_key_down(VK_BACK, KeyModifiers::ctrl());
        assert!(eat);
        assert!(ctrl.is_composing());
        assert_eq!(
            undo_actions[0],
            TsfEditAction::DeleteBeforeCaretIfMatches {
                expected_text: "東京".to_owned()
            }
        );

        // Reconvert API
        ctrl.backend_mut().push_response(Ok(key_outcome(
            false,
            None,
            WireImeView {
                composing: true,
                selecting: true,
                raw_preedit: "日本".to_owned(),
                display_preedit: "日本".to_owned(),
                caret_pos: 2,
                candidates: vec!["日本".to_owned(), "にほん".to_owned()],
                selected_idx: 0,
                ..WireImeView::default()
            },
        )));
        let (ok, reconv_actions) = ctrl.reconvert("日本");
        assert!(ok);
        assert!(!reconv_actions.is_empty());
        assert!(ctrl.backend().recorded.contains(&IpcRequest::Reconvert {
            client_id: id1,
            surface: "日本".to_owned(),
        }));
    }

    #[test]
    fn test_display_attributes_provider_and_input_scope_password_and_uiless_mode() {
        let _guard = COM_REFCOUNT_TEST_MUTEX.lock().unwrap();
        let base_refs = active_dll_ref_count();
        let tip = HalfcutTipService::new_boxed_with_backend(Box::new(MockTransport::new()));

        // 1. Display Attribute Provider returns all 3 underline styles
        let dap = unsafe {
            com_query_interface(tip as *mut c_void, &IID_ITF_DISPLAY_ATTRIBUTE_PROVIDER)
                .expect("QI ITfDisplayAttributeProvider")
        };
        let dap_vtbl = unsafe { &**(dap as *const *const ITfDisplayAttributeProviderVtbl) };
        for (guid, expected_style, expected_bold) in [
            (GUID_HALFCUT_ATTR_INPUT, TF_LS_DOT, 0),
            (GUID_HALFCUT_ATTR_CONVERTED, TF_LS_SOLID, 0),
            (GUID_HALFCUT_ATTR_TARGET_CONVERTED, TF_LS_SOLID, 1),
        ] {
            let mut info_ptr: *mut c_void = ptr::null_mut();
            assert_eq!(
                unsafe { (dap_vtbl.get_display_attribute_info)(dap, &guid, &mut info_ptr) },
                S_OK
            );
            let info_vtbl = unsafe { &**(info_ptr as *const *const ITfDisplayAttributeInfoVtbl) };
            let mut da = TF_DISPLAYATTRIBUTE::default();
            assert_eq!(unsafe { (info_vtbl.get_attribute_info)(info_ptr, &mut da) }, S_OK);
            assert_eq!(da.lsStyle, expected_style);
            assert_eq!(da.fBoldLine, expected_bold);
            #[cfg(not(target_os = "windows"))]
            {
                let mut bstr: *mut u16 = ptr::null_mut();
                assert_eq!(unsafe { (info_vtbl.get_description)(info_ptr, &mut bstr) }, S_OK);
                let desc = unsafe { crate::com_tsf::read_and_free_test_bstr(bstr) };
                assert!(desc.starts_with("Halfcut"));
            }
            unsafe { com_release(info_ptr) };
        }
        unsafe { com_release(dap) };

        // 2. ReadOnly context forces PassThrough without touching daemon
        static RO_CTX_VTBL: ITfContextVtbl = ITfContextVtbl {
            base: IUnknownVtbl {
                query_interface: ro_ctx_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            request_edit_session: fake_ctx_req_edit,
            in_write_session: ptr::null(),
            get_selection: fake_ctx_get_sel,
            set_selection: fake_ctx_set_sel,
            get_start: ptr::null(),
            get_end: ptr::null(),
            get_active_view: fake_ctx_get_view,
            enum_views: ptr::null(),
            get_status: ro_ctx_get_status,
            get_property: stub_get_prop,
            get_app_property: stub_get_app_prop,
            track_properties: ptr::null(),
            enum_properties: ptr::null(),
            get_document_mgr: ptr::null(),
            create_range_backup: ptr::null(),
        };
        unsafe extern "system" fn ro_ctx_qi(
            this: *mut c_void,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> HRESULT {
            let iid = unsafe { *riid };
            if iid == IID_IUNKNOWN || iid == IID_ITF_CONTEXT {
                unsafe { *ppv = this };
                S_OK
            } else {
                unsafe { *ppv = ptr::null_mut() };
                E_NOINTERFACE
            }
        }
        unsafe extern "system" fn ro_ctx_get_status(
            _this: *mut c_void,
            pdcs: *mut TS_STATUS,
        ) -> HRESULT {
            unsafe {
                *pdcs = TS_STATUS {
                    dwDynamicFlags: TS_SD_READONLY,
                    dwStaticFlags: 0,
                };
            }
            S_OK
        }
        #[repr(C)]
        struct RoContext {
            vtbl: *const ITfContextVtbl,
        }
        let mut ro_ctx = RoContext {
            vtbl: &RO_CTX_VTBL,
        };
        let key_sink = unsafe {
            com_query_interface(tip as *mut c_void, &IID_ITF_KEY_EVENT_SINK).unwrap()
        };
        let ks_vtbl = unsafe { &**(key_sink as *const *const ITfKeyEventSinkVtbl) };
        let mut eaten: BOOL = 1;
        assert_eq!(
            unsafe {
                (ks_vtbl.on_test_key_down)(
                    key_sink,
                    (&raw mut ro_ctx) as *mut ITfContext,
                    VK_A as usize,
                    0,
                    &mut eaten,
                )
            },
            S_OK
        );
        assert_eq!(eaten, 0);

        // 3. InputScope IS_PASSWORD forces PassThrough
        #[repr(C)]
        struct MockInputScope {
            vtbl: *const ITfInputScopeVtbl,
            scope: u32,
        }
        static MOCK_IS_VTBL: ITfInputScopeVtbl = ITfInputScopeVtbl {
            base: IUnknownVtbl {
                query_interface: mock_is_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            get_input_scopes: mock_is_get,
            get_phrase: ptr::null(),
            get_regular_expression: ptr::null(),
            get_srgs: ptr::null(),
            get_word_list: ptr::null(),
        };
        unsafe extern "system" fn mock_is_qi(
            this: *mut c_void,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> HRESULT {
            let iid = unsafe { *riid };
            if iid == IID_IUNKNOWN || iid == IID_ITF_INPUT_SCOPE {
                unsafe { *ppv = this };
                S_OK
            } else {
                unsafe { *ppv = ptr::null_mut() };
                E_NOINTERFACE
            }
        }
        unsafe extern "system" fn mock_is_get(
            this: *mut c_void,
            pprg: *mut *mut u32,
            pc: *mut u32,
        ) -> HRESULT {
            let m = unsafe { &mut *(this as *mut MockInputScope) };
            #[cfg(target_os = "windows")]
            {
                #[link(name = "ole32")]
                unsafe extern "system" {
                    fn CoTaskMemAlloc(cb: usize) -> *mut c_void;
                }
                let buf = unsafe { CoTaskMemAlloc(std::mem::size_of::<u32>()) as *mut u32 };
                if buf.is_null() {
                    return E_FAIL;
                }
                unsafe {
                    *buf = m.scope;
                    *pprg = buf;
                    *pc = 1;
                }
            }
            #[cfg(not(target_os = "windows"))]
            unsafe {
                *pprg = &raw mut m.scope;
                *pc = 1;
            }
            S_OK
        }
        #[repr(C)]
        struct MockReadOnlyProp {
            vtbl: *const ITfReadOnlyPropertyVtbl,
            is_obj: *mut MockInputScope,
        }
        static MOCK_ROP_VTBL: ITfReadOnlyPropertyVtbl = ITfReadOnlyPropertyVtbl {
            base: IUnknownVtbl {
                query_interface: mock_rop_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            get_type: mock_rop_type,
            enum_ranges: ptr::null(),
            get_value: mock_rop_val,
            get_context: ptr::null(),
        };
        unsafe extern "system" fn mock_rop_qi(
            this: *mut c_void,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> HRESULT {
            let iid = unsafe { *riid };
            if iid == IID_IUNKNOWN || iid == IID_ITF_READONLY_PROPERTY {
                unsafe { *ppv = this };
                S_OK
            } else {
                unsafe { *ppv = ptr::null_mut() };
                E_NOINTERFACE
            }
        }
        unsafe extern "system" fn mock_rop_type(_this: *mut c_void, pguid: *mut Guid) -> HRESULT {
            unsafe { *pguid = GUID_PROP_INPUTSCOPE };
            S_OK
        }
        unsafe extern "system" fn mock_rop_val(
            this: *mut c_void,
            _ec: TfEditCookie,
            _range: *mut ITfRange,
            pvar: *mut VARIANT,
        ) -> HRESULT {
            let prop = unsafe { &*(this as *const MockReadOnlyProp) };
            unsafe {
                *pvar = VARIANT {
                    vt: VT_UNKNOWN,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    data: VARIANT_DATA {
                        punkVal: prop.is_obj as *mut c_void,
                    },
                };
            }
            S_OK
        }
        #[repr(C)]
        struct PwdContext {
            vtbl: *const ITfContextVtbl,
            range_vtbl: *const ITfRangeVtbl,
            prop: *mut MockReadOnlyProp,
        }
        static PWD_CTX_VTBL: ITfContextVtbl = ITfContextVtbl {
            base: IUnknownVtbl {
                query_interface: ro_ctx_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            request_edit_session: fake_ctx_req_edit,
            in_write_session: ptr::null(),
            get_selection: pwd_ctx_get_sel,
            set_selection: fake_ctx_set_sel,
            get_start: ptr::null(),
            get_end: ptr::null(),
            get_active_view: fake_ctx_get_view,
            enum_views: ptr::null(),
            get_status: fake_ctx_get_status,
            get_property: stub_get_prop,
            get_app_property: pwd_ctx_get_app_prop,
            track_properties: ptr::null(),
            enum_properties: ptr::null(),
            get_document_mgr: ptr::null(),
            create_range_backup: ptr::null(),
        };
        static PWD_RANGE_VTBL: ITfRangeVtbl = ITfRangeVtbl {
            base: IUnknownVtbl {
                query_interface: ro_ctx_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            get_text: pwd_range_get_text,
            set_text: fake_range_set_text,
            get_formatted_text: ptr::null(),
            get_embedded: ptr::null(),
            insert_embedded: ptr::null(),
            shift_start: fake_range_shift,
            shift_end: fake_range_shift,
            shift_start_to_range: ptr::null(),
            shift_end_to_range: ptr::null(),
            shift_start_region: ptr::null(),
            shift_end_region: ptr::null(),
            is_empty: ptr::null(),
            collapse: fake_range_collapse,
            is_equal_start: ptr::null(),
            is_equal_end: ptr::null(),
            compare_start: ptr::null(),
            compare_end: ptr::null(),
            adjust_for_insert: ptr::null(),
            get_gravity: ptr::null(),
            set_gravity: ptr::null(),
            clone_range: fake_range_clone,
            get_context: ptr::null(),
        };
        unsafe extern "system" fn pwd_ctx_get_sel(
            this: *mut c_void,
            _ec: TfEditCookie,
            _idx: ULONG,
            _cnt: ULONG,
            psel: *mut TF_SELECTION,
            pfetched: *mut ULONG,
        ) -> HRESULT {
            let ctx = this as *mut PwdContext;
            unsafe {
                (*psel).range = (&raw mut (*ctx).range_vtbl) as *mut ITfRange;
                *pfetched = 1;
            }
            S_OK
        }
        unsafe extern "system" fn pwd_ctx_get_app_prop(
            this: *mut c_void,
            guid: *const Guid,
            pp_prop: *mut *mut ITfReadOnlyProperty,
        ) -> HRESULT {
            if unsafe { *guid } == GUID_PROP_INPUTSCOPE {
                let ctx = unsafe { &*(this as *const PwdContext) };
                unsafe { *pp_prop = ctx.prop as *mut ITfReadOnlyProperty };
                S_OK
            } else {
                unsafe { *pp_prop = ptr::null_mut() };
                E_NOINTERFACE
            }
        }
        unsafe extern "system" fn pwd_range_get_text(
            _this: *mut c_void,
            _ec: TfEditCookie,
            _flags: DWORD,
            _pch: *mut u16,
            _max: ULONG,
            pcch: *mut ULONG,
        ) -> HRESULT {
            unsafe { *pcch = 0 };
            S_OK
        }

        // ActivateEx with TF_TMAE_UIELEMENTENABLEDONLY and test InputScope password block
        let doc = Arc::new(Mutex::new(MockHostDoc::default()));
        static U_TM_VTBL: ITfThreadMgrVtbl = ITfThreadMgrVtbl {
            base: IUnknownVtbl {
                query_interface: fake_tm_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            activate: fake_tm_act,
            deactivate: fake_tm_stub,
            create_document_mgr: ptr::null(),
            enum_document_mgrs: ptr::null(),
            get_focus: fake_tm_focus,
            set_focus: ptr::null(),
            associate_focus: ptr::null(),
            is_thread_focus: ptr::null(),
            get_function_provider: ptr::null(),
            enum_function_providers: ptr::null(),
            get_global_compartment: ptr::null(),
        };
        static U_KS_VTBL: ITfKeystrokeMgrVtbl = ITfKeystrokeMgrVtbl {
            base: IUnknownVtbl {
                query_interface: fake_tm_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            advise_key_event_sink: fake_ks_advise,
            unadvise_key_event_sink: fake_ks_unadvise,
            _unused_mid: [ptr::null(); 7],
            preserve_key: fake_ks_preserve,
            unpreserve_key: fake_ks_unpreserve,
            _unused_tail: [ptr::null(); 3],
        };
        static U_SRC_VTBL: ITfSourceVtbl = ITfSourceVtbl {
            base: IUnknownVtbl {
                query_interface: fake_tm_qi,
                add_ref: noop_add_ref,
                release: noop_release,
            },
            advise_sink: fake_src_advise,
            unadvise_sink: fake_src_unadvise,
        };
        let mut tm = FakeThreadMgr {
            vtbl: &U_TM_VTBL,
            ks_vtbl: &U_KS_VTBL,
            src_vtbl: &U_SRC_VTBL,
            dm_vtbl: &FAKE_DM_VTBL,
            top_ctx: ptr::null_mut(),
            doc,
        };
        let tip_vtbl = unsafe { &**(tip as *const *const ITfTextInputProcessorExVtbl) };
        assert_eq!(
            unsafe {
                (tip_vtbl.activate_ex)(
                    tip as *mut c_void,
                    (&raw mut tm) as *mut ITfThreadMgr,
                    55,
                    TF_TMAE_UIELEMENTENABLEDONLY,
                )
            },
            S_OK
        );
        assert!(unsafe { (*tip).is_ui_element_only() });

        let mut is_obj = MockInputScope {
            vtbl: &MOCK_IS_VTBL,
            scope: IS_PASSWORD,
        };
        let mut rop = MockReadOnlyProp {
            vtbl: &MOCK_ROP_VTBL,
            is_obj: &raw mut is_obj,
        };
        let mut pwd_ctx = PwdContext {
            vtbl: &PWD_CTX_VTBL,
            range_vtbl: &PWD_RANGE_VTBL,
            prop: &raw mut rop,
        };
        let mut eaten2: BOOL = 1;
        assert_eq!(
            unsafe {
                (ks_vtbl.on_test_key_down)(
                    key_sink,
                    (&raw mut pwd_ctx) as *mut ITfContext,
                    VK_A as usize,
                    0,
                    &mut eaten2,
                )
            },
            S_OK
        );
        assert_eq!(eaten2, 0);

        unsafe {
            let _ = (tip_vtbl.base.deactivate)(tip as *mut c_void);
            com_release(key_sink);
            com_release(tip as *mut c_void);
        }
        assert_eq!(active_dll_ref_count(), base_refs);
    }
}
