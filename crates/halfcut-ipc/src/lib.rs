#![forbid(unsafe_code)]

mod codec;
mod transport;

pub use codec::{
    decode_request, decode_response, encode_request, encode_response, read_frame, write_frame,
};
pub use transport::{IpcClient, default_endpoint};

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
}

#[derive(Clone, PartialEq, Debug)]
pub enum IpcRequest {
    Ping,
    HandleKey {
        client_id: u32,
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
        client_id: u32,
        raw_keys: String,
    },
    ResetPreedit {
        client_id: u32,
    },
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
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct WireImeView {
    pub composing: bool,
    pub selecting: bool,
    pub raw_preedit: String,
    pub display_preedit: String,
    pub candidates: Vec<String>,
    pub selected_idx: u8,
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
    Ack,
    Error(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn roundtrip_all_requests() {
        let requests = vec![
            IpcRequest::Ping,
            IpcRequest::HandleKey {
                client_id: 1,
                key: WireKey::Char('あ'),
            },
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
                client_id: 7,
                raw_keys: "garoa".to_string(),
            },
            IpcRequest::ResetPreedit { client_id: 42 },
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
            IpcRequest::HandleKey {
                client_id: 2,
                key: WireKey::ShiftSpace,
            },
            IpcRequest::HandleKey {
                client_id: 2,
                key: WireKey::F10,
            },
            IpcRequest::HandleKey {
                client_id: 2,
                key: WireKey::TogglePreeditLang,
            },
            IpcRequest::HandleKey {
                client_id: 2,
                key: WireKey::ForceJapanese,
            },
            IpcRequest::HandleKey {
                client_id: 2,
                key: WireKey::CommitAscii,
            },
            IpcRequest::HandleKey {
                client_id: 2,
                key: WireKey::CommitHiragana,
            },
            IpcRequest::HandleKey {
                client_id: 2,
                key: WireKey::CommitKatakana,
            },
            IpcRequest::HandleKey {
                client_id: 2,
                key: WireKey::CommitHalfKatakana,
            },
            IpcRequest::HandleKey {
                client_id: 2,
                key: WireKey::CommitFullAscii,
            },
            IpcRequest::GetForcedInputMode,
            IpcRequest::SetForcedInputMode {
                mode: ForcedInputMode::Hiragana,
            },
        ];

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
    fn roundtrip_all_responses() {
        let responses = vec![
            IpcResponse::Pong,
            IpcResponse::KeyOutcome {
                pass_through: false,
                committed: Some("日本語".to_string()),
                view: WireImeView {
                    composing: true,
                    selecting: true,
                    raw_preedit: "nihongo".to_string(),
                    display_preedit: "日本語".to_string(),
                    candidates: vec!["日本語".to_string(), "にほんご".to_string()],
                    selected_idx: 0,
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
                version: "0.1.0".to_string(),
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
    }
}
