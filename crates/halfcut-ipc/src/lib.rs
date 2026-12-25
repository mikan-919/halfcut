#![cfg_attr(not(windows), forbid(unsafe_code))]
#![cfg_attr(windows, deny(unsafe_code))]

mod auth;
mod codec;
mod transport;
#[cfg(windows)]
mod win_pipe;

pub use auth::{load_auth_token, load_or_create_auth_token, token_path, verify_auth_token};
pub use codec::{
    decode_request, decode_response, encode_request, encode_response, read_frame, write_frame,
};
pub use transport::{IpcClient, default_endpoint, default_ui_host_endpoint};
#[cfg(windows)]
pub use win_pipe::{WinNamedPipeListener, WinNamedPipeStream};

pub const DEFAULT_TCP_ADDR: &str = "127.0.0.1:41919";
pub const IPC_MAGIC: [u8; 4] = *b"HCIP";
pub const MAX_FRAME_LEN: usize = 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ForcedInputMode {
    #[default]
    Auto,
    Hiragana,
    Katakana,
    HalfKatakana,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WireInputMethod {
    #[default]
    Romaji,
    JisKana,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WireKeymapPreset {
    #[default]
    Halfcut,
    MsIme,
    Google,
    Atok,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WirePunctuationStyle {
    #[default]
    ToutenKuten,
    CommaPeriod,
    ToutenPeriod,
    CommaKuten,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WireSpaceWidth {
    #[default]
    Context,
    Half,
    Full,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct WireImeConfig {
    pub live_conversion: bool,
    pub auto_jpen: bool,
    pub prediction_enabled: bool,
    pub special_convert_enabled: bool,
    pub incognito_mode: bool,
    pub initial_ime_enabled: bool,
    pub ctrl_double_tap_teach: bool,
    pub input_method: WireInputMethod,
    pub keymap_preset: WireKeymapPreset,
    pub punctuation_style: WirePunctuationStyle,
    pub space_width: WireSpaceWidth,
    pub show_annotations: bool,
    pub candidates_per_page: u8,
    pub excluded_apps: Vec<String>,
}

impl Default for WireImeConfig {
    fn default() -> Self {
        Self {
            live_conversion: true,
            auto_jpen: true,
            prediction_enabled: true,
            special_convert_enabled: true,
            incognito_mode: false,
            initial_ime_enabled: true,
            ctrl_double_tap_teach: true,
            input_method: WireInputMethod::default(),
            keymap_preset: WireKeymapPreset::default(),
            punctuation_style: WirePunctuationStyle::default(),
            space_width: WireSpaceWidth::default(),
            show_annotations: true,
            candidates_per_page: 9,
            excluded_apps: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WireUserPos {
    #[default]
    Noun,
    ProperNoun,
    SahenNoun,
    VerbGodanKa,
    VerbGodanGa,
    VerbGodanSa,
    VerbGodanTa,
    VerbGodanNa,
    VerbGodanBa,
    VerbGodanMa,
    VerbGodanRa,
    VerbGodanWa,
    VerbIchidan,
    AdjectiveI,
    AdjectiveNa,
    Adverb,
    Suppression,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct WireUserLexEntry {
    pub raw_key: String,
    pub reading_hira: String,
    pub surface: String,
    pub pos: WireUserPos,
    pub comment: String,
    pub hits: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WireKey {
    Char(char),
    Backspace,
    Space,
    ShiftSpace,
    Tab,
    Enter,
    Escape,
    F6,
    F7,
    F8,
    F9,
    F10,
    CommitHiragana,
    CommitKatakana,
    CommitHalfKatakana,
    CommitFullAscii,
    CommitAscii,
    TogglePreeditLang,
    ForceJapanese,
    Select(u8),
    Left,
    Right,
    ShiftLeft,
    ShiftRight,
    Home,
    End,
    Delete,
    PageUp,
    PageDown,
    Up,
    Down,
    PartialCommit,
    UndoCommit,
    DeleteHistory,
    KanaChar(char),
}

#[derive(Clone, PartialEq, Debug)]
pub enum IpcRequest {
    Ping,
    Authenticate {
        token: [u8; 32],
    },
    HandleKey {
        client_id: u64,
        key: WireKey,
    },
    ConvertOnce {
        raw_keys: String,
        top_k: u8,
    },
    CommitExplicit {
        raw_keys: String,
        committed_text: String,
    },
    TeachCommit {
        raw_keys: String,
        committed_text: String,
    },
    RestorePreedit {
        client_id: u64,
        raw_keys: String,
    },
    ResetPreedit {
        client_id: u64,
    },
    SetSurroundingText {
        client_id: u64,
        before: String,
        after: String,
    },
    SetClientIncognito {
        client_id: u64,
        incognito: bool,
    },
    Reconvert {
        client_id: u64,
        surface: String,
    },
    DeleteCandidateHistory {
        reading: String,
        surface: String,
    },
    ResetLearning,
    ResetSession,
    GetStats,
    SaveDelta {
        path: String,
    },
    Shutdown,
    GetDaemonInfo,
    ReloadModel {
        model_path: Option<String>,
    },
    GetImeMode,
    SetImeMode {
        live_conversion: bool,
        auto_jpen: bool,
    },
    GetForcedInputMode,
    SetForcedInputMode {
        mode: ForcedInputMode,
    },
    GetConfig,
    SetConfig(WireImeConfig),
    ListUserLexicon,
    AddUserLexiconEntry {
        raw_key: String,
        reading_hira: String,
        surface: String,
        pos: WireUserPos,
        comment: String,
    },
    RemoveUserLexiconEntry {
        reading_or_raw: String,
        surface: String,
    },
    ImportUserLexicon {
        content: String,
    },
    ExportUserLexicon {
        format: String,
    },
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct WireSegment {
    pub display: String,
    pub reading: String,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct WireImeView {
    pub composing: bool,
    pub selecting: bool,
    pub is_prediction: bool,
    pub raw_preedit: String,
    pub display_preedit: String,
    pub caret_pos: u32,
    pub segments: Vec<WireSegment>,
    pub focused_segment: u16,
    pub candidates: Vec<String>,
    pub candidate_annotations: Vec<String>,
    pub selected_idx: u16,
}

#[derive(Clone, PartialEq, Debug)]
pub enum IpcResponse {
    Pong,
    KeyOutcome {
        pass_through: bool,
        committed: Option<String>,
        view: WireImeView,
    },
    Candidates(Vec<String>),
    Stats {
        state_bytes: u64,
        committed_clauses: u64,
        zbt_updates: u64,
        last_latency_us: u64,
    },
    DaemonInfo {
        version: String,
        model_path: String,
        preset: String,
        step: u64,
        state_bytes: u64,
        committed_clauses: u64,
        zbt_updates: u64,
    },
    ImeMode {
        live_conversion: bool,
        auto_jpen: bool,
    },
    ForcedInputMode(ForcedInputMode),
    Config(WireImeConfig),
    UserLexicon(Vec<WireUserLexEntry>),
    ExportedText(String),
    ImportedCount(u32),
    Ack,
    Error(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn roundtrip_all_requests() {
        let all_keys = [
            WireKey::Char('あ'),
            WireKey::Backspace,
            WireKey::Space,
            WireKey::ShiftSpace,
            WireKey::Tab,
            WireKey::Enter,
            WireKey::Escape,
            WireKey::F6,
            WireKey::F7,
            WireKey::F8,
            WireKey::F9,
            WireKey::F10,
            WireKey::CommitHiragana,
            WireKey::CommitKatakana,
            WireKey::CommitHalfKatakana,
            WireKey::CommitFullAscii,
            WireKey::CommitAscii,
            WireKey::TogglePreeditLang,
            WireKey::ForceJapanese,
            WireKey::Select(12),
            WireKey::Left,
            WireKey::Right,
            WireKey::ShiftLeft,
            WireKey::ShiftRight,
            WireKey::Home,
            WireKey::End,
            WireKey::Delete,
            WireKey::PageUp,
            WireKey::PageDown,
            WireKey::Up,
            WireKey::Down,
            WireKey::PartialCommit,
            WireKey::UndoCommit,
            WireKey::DeleteHistory,
            WireKey::KanaChar('ぬ'),
        ];

        let mut requests = vec![
            IpcRequest::Ping,
            IpcRequest::Authenticate { token: [0xAB; 32] },
            IpcRequest::ConvertOnce {
                raw_keys: "shinjuku".to_string(),
                top_k: 5,
            },
            IpcRequest::CommitExplicit {
                raw_keys: "shinjuku".to_string(),
                committed_text: "新宿".to_string(),
            },
            IpcRequest::TeachCommit {
                raw_keys: "garoa".to_string(),
                committed_text: "Galois".to_string(),
            },
            IpcRequest::RestorePreedit {
                client_id: (1u64 << 40) | 7,
                raw_keys: "garoa".to_string(),
            },
            IpcRequest::ResetPreedit {
                client_id: u64::MAX - 42,
            },
            IpcRequest::SetSurroundingText {
                client_id: 999_999_999_999,
                before: "今日は".to_string(),
                after: "です。".to_string(),
            },
            IpcRequest::SetClientIncognito {
                client_id: 1234567890123,
                incognito: true,
            },
            IpcRequest::Reconvert {
                client_id: 42,
                surface: "東京".to_string(),
            },
            IpcRequest::DeleteCandidateHistory {
                reading: "とうきょう".to_string(),
                surface: "東京".to_string(),
            },
            IpcRequest::ResetLearning,
            IpcRequest::ResetSession,
            IpcRequest::GetStats,
            IpcRequest::SaveDelta {
                path: "/tmp/test.hczbt".to_string(),
            },
            IpcRequest::Shutdown,
            IpcRequest::GetDaemonInfo,
            IpcRequest::ReloadModel { model_path: None },
            IpcRequest::ReloadModel {
                model_path: Some("models/galois_03a_mini8m_i8.hcpt".to_string()),
            },
            IpcRequest::GetImeMode,
            IpcRequest::SetImeMode {
                live_conversion: true,
                auto_jpen: false,
            },
            IpcRequest::GetForcedInputMode,
            IpcRequest::SetForcedInputMode {
                mode: ForcedInputMode::Hiragana,
            },
            IpcRequest::GetConfig,
            IpcRequest::SetConfig(WireImeConfig {
                live_conversion: false,
                auto_jpen: true,
                prediction_enabled: false,
                special_convert_enabled: true,
                incognito_mode: true,
                initial_ime_enabled: false,
                ctrl_double_tap_teach: false,
                input_method: WireInputMethod::JisKana,
                keymap_preset: WireKeymapPreset::Atok,
                punctuation_style: WirePunctuationStyle::CommaPeriod,
                space_width: WireSpaceWidth::Full,
                show_annotations: false,
                candidates_per_page: 7,
                excluded_apps: vec!["KeePassXC.exe".to_string(), "1Password".to_string()],
            }),
            IpcRequest::ListUserLexicon,
            IpcRequest::AddUserLexiconEntry {
                raw_key: "halfcut".to_string(),
                reading_hira: "はーふかっと".to_string(),
                surface: "Halfcut".to_string(),
                pos: WireUserPos::ProperNoun,
                comment: "IME name".to_string(),
            },
            IpcRequest::RemoveUserLexiconEntry {
                reading_or_raw: "はーふかっと".to_string(),
                surface: "Halfcut".to_string(),
            },
            IpcRequest::ImportUserLexicon {
                content: "はーふかっと\tHalfcut\t固有名詞".to_string(),
            },
            IpcRequest::ExportUserLexicon {
                format: "tsv".to_string(),
            },
        ];

        for (i, key) in all_keys.into_iter().enumerate() {
            requests.push(IpcRequest::HandleKey {
                client_id: (1u64 << 32) | (i as u64),
                key,
            });
        }

        for req in requests {
            let encoded = encode_request(&req);
            let decoded = decode_request(&encoded).expect("decode_request should succeed");
            assert_eq!(req, decoded);

            let mut wire = Vec::new();
            write_frame(&mut wire, &encoded).expect("write_frame should succeed");
            let framed = read_frame(&mut Cursor::new(&wire)).expect("read_frame should succeed");
            assert_eq!(encoded, framed);
        }
    }

    #[test]
    fn roundtrip_all_config_enums_and_user_pos() {
        for input_method in [WireInputMethod::Romaji, WireInputMethod::JisKana] {
            for keymap_preset in [
                WireKeymapPreset::Halfcut,
                WireKeymapPreset::MsIme,
                WireKeymapPreset::Google,
                WireKeymapPreset::Atok,
            ] {
                for punctuation_style in [
                    WirePunctuationStyle::ToutenKuten,
                    WirePunctuationStyle::CommaPeriod,
                    WirePunctuationStyle::ToutenPeriod,
                    WirePunctuationStyle::CommaKuten,
                ] {
                    for space_width in [
                        WireSpaceWidth::Context,
                        WireSpaceWidth::Half,
                        WireSpaceWidth::Full,
                    ] {
                        let req = IpcRequest::SetConfig(WireImeConfig {
                            input_method,
                            keymap_preset,
                            punctuation_style,
                            space_width,
                            ..WireImeConfig::default()
                        });
                        let decoded = decode_request(&encode_request(&req)).unwrap();
                        assert_eq!(req, decoded);
                    }
                }
            }
        }

        let all_pos = [
            WireUserPos::Noun,
            WireUserPos::ProperNoun,
            WireUserPos::SahenNoun,
            WireUserPos::VerbGodanKa,
            WireUserPos::VerbGodanGa,
            WireUserPos::VerbGodanSa,
            WireUserPos::VerbGodanTa,
            WireUserPos::VerbGodanNa,
            WireUserPos::VerbGodanBa,
            WireUserPos::VerbGodanMa,
            WireUserPos::VerbGodanRa,
            WireUserPos::VerbGodanWa,
            WireUserPos::VerbIchidan,
            WireUserPos::AdjectiveI,
            WireUserPos::AdjectiveNa,
            WireUserPos::Adverb,
            WireUserPos::Suppression,
        ];
        for pos in all_pos {
            let req = IpcRequest::AddUserLexiconEntry {
                raw_key: "k".to_string(),
                reading_hira: "あ".to_string(),
                surface: "亜".to_string(),
                pos,
                comment: String::new(),
            };
            let decoded = decode_request(&encode_request(&req)).unwrap();
            assert_eq!(req, decoded);
        }
    }

    #[test]
    fn roundtrip_all_responses() {
        let responses = vec![
            IpcResponse::Pong,
            IpcResponse::KeyOutcome {
                pass_through: false,
                committed: Some("日本語".to_string()),
                view: WireImeView {
                    composing: true,
                    selecting: true,
                    is_prediction: true,
                    raw_preedit: "nihongowo".to_string(),
                    display_preedit: "日本語を".to_string(),
                    caret_pos: 3,
                    segments: vec![
                        WireSegment {
                            display: "日本語".to_string(),
                            reading: "にほんご".to_string(),
                        },
                        WireSegment {
                            display: "を".to_string(),
                            reading: "を".to_string(),
                        },
                    ],
                    focused_segment: 1,
                    candidates: vec!["日本語".to_string(), "にほんご".to_string()],
                    candidate_annotations: vec!["[名詞]".to_string(), "".to_string()],
                    selected_idx: 300,
                },
            },
            IpcResponse::Candidates(vec!["東京".to_string()]),
            IpcResponse::Stats {
                state_bytes: 123_456,
                committed_clauses: 42,
                zbt_updates: 17,
                last_latency_us: 380,
            },
            IpcResponse::DaemonInfo {
                version: "0.1.20".to_string(),
                model_path: "models/galois_03a_mini8m_i8.hcpt".to_string(),
                preset: "mini-8m".to_string(),
                step: 13_000,
                state_bytes: 2_459_686,
                committed_clauses: 9,
                zbt_updates: 9,
            },
            IpcResponse::ImeMode {
                live_conversion: true,
                auto_jpen: true,
            },
            IpcResponse::ForcedInputMode(ForcedInputMode::Katakana),
            IpcResponse::Config(WireImeConfig::default()),
            IpcResponse::UserLexicon(vec![WireUserLexEntry {
                raw_key: "kyou".to_string(),
                reading_hira: "きょう".to_string(),
                surface: "今日".to_string(),
                pos: WireUserPos::Noun,
                comment: "memo".to_string(),
                hits: 12,
            }]),
            IpcResponse::ExportedText("a\tb\tc\n".to_string()),
            IpcResponse::ImportedCount(42),
            IpcResponse::Ack,
            IpcResponse::Error("something failed".to_string()),
        ];

        for resp in responses {
            let encoded = encode_response(&resp);
            let decoded = decode_response(&encoded).expect("decode_response should succeed");
            assert_eq!(resp, decoded);
        }
    }

    #[test]
    fn rejects_oversized_frame_and_bad_magic() {
        let oversized = vec![0u8; MAX_FRAME_LEN + 1];
        let mut sink = Vec::new();
        assert!(write_frame(&mut sink, &oversized).is_err());

        let mut bad_magic = Vec::new();
        bad_magic.extend_from_slice(b"NOPE");
        bad_magic.extend_from_slice(&0u32.to_le_bytes());
        assert!(read_frame(&mut Cursor::new(&bad_magic)).is_err());
    }

    #[test]
    fn rejects_trailing_bytes_and_truncated_payload() {
        let mut buf = encode_request(&IpcRequest::Ping);
        buf.push(0xff);
        assert!(decode_request(&buf).is_err());

        let auth = encode_request(&IpcRequest::Authenticate { token: [1; 32] });
        assert!(decode_request(&auth[..auth.len() - 1]).is_err());
    }

    #[test]
    fn rejects_malicious_vector_counts_without_oom() {
        // Candidates with huge count on tiny buffer
        let mut bad_cands = vec![0x83u8]; // RESP_CANDIDATES
        bad_cands.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode_response(&bad_cands).is_err());

        let mut bad_cands2 = vec![0x83u8];
        bad_cands2.extend_from_slice(&100_000u32.to_le_bytes());
        assert!(decode_response(&bad_cands2).is_err());

        // UserLexicon with huge count on tiny buffer
        let mut bad_lex = vec![0x8Bu8]; // RESP_USER_LEXICON
        bad_lex.extend_from_slice(&200_000u32.to_le_bytes());
        assert!(decode_response(&bad_lex).is_err());

        // Segments inside KeyOutcome with huge count on tiny buffer
        let mut bad_seg = vec![
            0x82u8, // RESP_KEY_OUTCOME
            0,      // pass_through
            0,      // committed = None
            1,      // composing
            0,      // selecting
            0,      // is_prediction
            0, 0, 0, 0, // raw_preedit = ""
            0, 0, 0, 0, // display_preedit = ""
            0, 0, 0, 0, // caret_pos = 0
        ];
        bad_seg.extend_from_slice(&50_000u32.to_le_bytes()); // segments count
        assert!(decode_response(&bad_seg).is_err());
    }
}
